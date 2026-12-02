//! Die Workbench-Logik (#7): die Befehle des Fensters als reine Funktionen
//! gegen `Engine`/`Store` — Tauri-frei, ohne GTK, ohne Fenster und damit
//! hardwarefrei testbar (temp-Store + Fake-Politur, Muster der Kern-Tests).
//!
//! Die IPC-Schicht ([`crate::ipc`]) marshalled nur; jede Entscheidung steht
//! hier oder im Kern. Die Regeln kommen aus `docs/ai/DECISIONS.md`
//! (2026-11-19) und `docs/ai/DOMAIN.md`, „Ablauf: Bearbeiten und Liefern":
//!
//! - **Wer bearbeitet, liefert:** [`UiCommand::VerlasseAnsicht`] speichert
//!   die bearbeitete Ansicht und schreibt sie bedingungslos in beide
//!   Formate — **kein Einfügen**, das bleibt an den Diktat-Abschluss
//!   gebunden. Auslöser sind Reiterwechsel, Diktatwechsel in der FIFO-Liste
//!   und Fensterschließen (DECISIONS, 2026-12-02).
//! - **Knopf „In die Zwischenablage":** [`UiCommand::KopiereAnsicht`]
//!   liefert den **sichtbaren** Reiter jederzeit — ohne Bearbeitung, ohne
//!   Verlassen, ohne Einfügen. Roh als maskiertes `<p>`-Fragment
//!   (**nicht** durch `deliver`, Invariante 10), Poliert über `deliver`
//!   mit typisiertem Fehler statt Reparatur.
//! - **„Prompt anwenden":** [`UiCommand::PromptAnwenden`] — ein Aufruf über
//!   das ganze rohe Transkript, nie kürzen; scheitert die Politur oder ist
//!   das Ergebnis nicht lieferbar, bleiben Rohtext **und** Slot unberührt
//!   (kein halbes Polieren); **fügt nie ein** (DECISIONS 2026-11-15).
//! - **Prompt-Auswahl:** [`Workbench`] hält die Auswahl als IDs und holt
//!   die Texte frisch aus dem Store; ohne User-Prompt verweigert der Kern
//!   „diktieren poliert" (`Error::PromptChoiceMissing`), „Prompt anwenden"
//!   verweigert hier.

use diktatwerkstatt_core::{
    Diktat, DiktatId, Effect, Engine, Polish, PolishPrompts, PromptId, PromptKind, State, Store,
    View, deliver,
};
use serde::Serialize;

/// Kern-Fehler werden an jeder `?`-Stelle zur Fenster-Meldung — das ist die
/// Übersetzung, nie eine Reparatur.
impl From<diktatwerkstatt_core::Error> for Meldung {
    fn from(fehler: diktatwerkstatt_core::Error) -> Self {
        uebersetze(fehler)
    }
}

/// Fehler- und Hinweiscodes fürs Fenster — die IPC lehnt damit ab, das
/// Frontend zeigt `text` und darf nach `code` unterscheiden.
pub mod code {
    /// Diktat ist offen: Transkription läuft, Edit/Append/Politur verweigert.
    pub const DIKTAT_OFFEN: &str = "diktat_offen";
    /// Kein User-Prompt gewählt — „diktieren poliert"/„Prompt anwenden"
    /// verweigern, statt still roh zu liefern.
    pub const PROMPT_AUSWAHL: &str = "prompt_choice_missing";
    /// `deliver` lehnt das polierte Transkript ab (typisiert, Zeile und
    /// Konstrukt) — geliefert wird nichts, repariert wird nichts.
    pub const LIEFERUNG: &str = "lieferung";
    /// Die Politur selbst ist gescheitert oder leer.
    pub const POLITUR: &str = "politur";
    /// Diktat oder Prompt steht nicht in der Datenbank.
    pub const NICHT_GEFUNDEN: &str = "nicht_gefunden";
    /// Prompt-Alias schon vergeben.
    pub const ALIAS_VERGEBEN: &str = "alias_vergeben";
    /// Prompt-Art passt nicht zur Auswahl (System-Feld hält einen User-Prompt).
    pub const FALSCHE_ART: &str = "falsche_art";
    /// Die Zwischenablage enthält keinen Text.
    pub const ZWISCHENABLAGE_LEER: &str = "zwischenablage_leer";
    /// Ein Argument des Befehls war unverständlich (Ansicht, Kennung).
    pub const ARGUMENT: &str = "argument";
    /// Alles andere (Datenbank, Dateisystem, Arbeiter-Thread).
    pub const APP: &str = "app";
}

/// Eine Meldung ans Fenster: Code fürs Verhalten, Text für die Zustandsleiste
/// — nie Diktattext.
#[derive(Debug, Clone, Serialize)]
pub struct Meldung {
    /// Siehe [`code`].
    pub code: String,
    /// Der Hinweis für die Zustandsleiste, deutsch.
    pub text: String,
}

impl Meldung {
    fn neu(code: &str, text: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            text: text.into(),
        }
    }
}

/// Das Ergebnis eines Befehls über den Faden — die IPC wartet darauf.
pub type UiErgebnis = Result<Antwort, Meldung>;

/// Ein FIFO-Eintrag für die Liste — Kennung, Zeit, Zustand, eine kurze
/// Vorschau zum Wiedererkennen. Kein ganzer Text.
#[derive(Debug, Serialize)]
pub struct FifoEintrag {
    pub id: DiktatId,
    pub created_at: String,
    pub offen: bool,
    pub hat_poliert: bool,
    pub vorschau: String,
}

/// Der Stand eines Diktats für beide Reiter (Invariante 8: genau der Text,
/// der im Fenster steht — `poliert: null` heißt leerer Reiter, keine Altlast).
#[derive(Debug, Clone, Serialize)]
pub struct DiktatDaten {
    pub id: DiktatId,
    pub rohtext: String,
    pub poliert: Option<String>,
    pub offen: bool,
}

impl DiktatDaten {
    /// Der Stand eines Diktats für die Fenster und Ereignisse.
    pub fn of(diktat: &Diktat) -> Self {
        Self {
            id: diktat.id,
            rohtext: diktat.raw_text.clone(),
            poliert: diktat.polished_text.clone(),
            offen: diktat.is_open(),
        }
    }
}

/// Ein Prompt der Bibliothek.
#[derive(Debug, Serialize)]
pub struct PromptDaten {
    pub id: PromptId,
    pub alias: String,
    pub ist_system: bool,
    pub text: String,
}

/// Die Prompt-Auswahl, wie das Fenster sie zeigt.
#[derive(Debug, Serialize)]
pub struct AuswahlDaten {
    pub system: Option<PromptId>,
    pub user: Option<PromptId>,
    /// Ist die Auswahl gültig (User-Prompt gewählt)?
    pub gueltig: bool,
}

/// Die Antwort auf jeden Befehl — die Felder, die der Befehl füllt; `fifo`
/// steht immer frisch dabei, weil fast jeder Befehl die Liste berühren kann.
#[derive(Debug, Serialize)]
pub struct Antwort {
    /// Der letzte Tray-Zustand für die Zustandsleiste.
    pub zustand: &'static str,
    /// Der frische Stand des betroffenen Diktats, wenn einer betroffen ist.
    pub diktat: Option<DiktatDaten>,
    /// Die letzten Diktate, neueste zuerst.
    pub fifo: Vec<FifoEintrag>,
    /// Die ganze Prompt-Bibliothek, wenn sie sich geändert hat (oder Start).
    pub prompts: Option<Vec<PromptDaten>>,
    /// Die Prompt-Auswahl, wenn sie geändert wurde (oder Start).
    pub auswahl: Option<AuswahlDaten>,
    /// Ein weicher Hinweis: der Befehl ging durch, aber etwas ist zu melden
    /// (etwa: die Lieferung des polierten Reiters wurde abgelehnt).
    pub meldung: Option<Meldung>,
}

/// Die Befehle des Fensters — reine Daten; die IPC-Schicht füllt sie aus
/// den Argumenten des Frontends.
#[derive(Debug)]
pub enum UiCommand {
    /// Anfangsbestand: FIFO, Prompt-Bibliothek, Auswahl, Zustand.
    Start,
    /// Ein Diktat in beide Reiter laden.
    Diktat { id: DiktatId },
    /// Korrektur im rohen Reiter speichern (`correct_raw`, verwirft das
    /// Polierte, Invariante 6).
    KorrigiereRohtext { id: DiktatId, text: String },
    /// Edit im polierten Reiter speichern (`set_polished`, ein Slot,
    /// Invariante 7).
    SetzePoliert { id: DiktatId, text: String },
    /// Eine bearbeitete Ansicht **verlassen** (Reiterwechsel, Diktatwechsel,
    /// Fensterschließen): speichern und bedingungslos liefern — beide
    /// Formate, kein Einfügen (DECISIONS 2026-11-19 und 2026-12-02).
    VerlasseAnsicht {
        id: DiktatId,
        ansicht: View,
        text: String,
    },
    /// Knopf „In die Zwischenablage": den **sichtbaren** Reiter jederzeit
    /// liefern — ohne Speichern, ohne Einfügen.
    KopiereAnsicht {
        id: DiktatId,
        ansicht: View,
        text: String,
    },
    /// „Neues Diktat aus der Zwischenablage" — der Reintext kommt von der
    /// IPC-Schicht (GTK-Clipboard).
    NeuesDiktat { text: String },
    /// „Anhängen": Text aus der Zwischenablage an ein Diktat hängen
    /// (Invariante 5: offene Transkription ist ein typisierter Fehler).
    Anhaengen { id: DiktatId, text: String },
    /// „Prompt anwenden": politieren, Slot setzen, liefern — fügt nie ein.
    PromptAnwenden { id: DiktatId },
    /// Prompt anlegen.
    PromptAnlegen {
        alias: String,
        ist_system: bool,
        text: String,
    },
    /// Prompt ändern (Alias, Art, Text).
    PromptAendern {
        id: PromptId,
        alias: String,
        ist_system: bool,
        text: String,
    },
    /// Prompt löschen — eine Auswahl, die ihn noch hält, wird aufgeräumt.
    PromptLoeschen { id: PromptId },
    /// Prompt-Auswahl setzen; ohne User-Prompt verweigert der Kern
    /// „diktieren poliert".
    AuswahlSetzen {
        system: Option<PromptId>,
        user: Option<PromptId>,
    },
}

/// Der UI-Zustand der Schale: Prompt-Auswahl (als IDs), FIFO-Größe aus
/// `config.json` und der letzte Tray-Zustand für die Zustandsleiste.
/// Verwaltet vom Arbeiter-Thread, nie vom Frontend.
#[derive(Debug)]
pub struct Workbench {
    auswahl: Auswahl,
    fifo_limit: usize,
    zustand: State,
}

/// Die Prompt-Auswahl: zwei IDs aus der Bibliothek — der Text wird bei
/// jeder Verwendung frisch aus dem Store geholt, damit ein geänderter
/// Prompt nie als Geist weiterlebt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Auswahl {
    pub system: Option<PromptId>,
    pub user: Option<PromptId>,
}

impl Workbench {
    /// Mit der FIFO-Größe aus `config.json`; die Auswahl startet leer
    /// („diktieren poliert" verweigert dann ehrlich).
    pub fn new(fifo_limit: usize) -> Self {
        Self {
            auswahl: Auswahl::default(),
            fifo_limit,
            zustand: State::Idle,
        }
    }

    /// Der Tray-Zustand, den die Schale zuletzt gesetzt hat — die
    /// Zustandsleiste des Fensters zeigt ihn mit.
    pub fn beobachte_zustand(&mut self, zustand: State) {
        self.zustand = zustand;
    }
}

/// Führt einen Befehl des Fensters aus. Gibt die Antwort **und** die
/// Effekte zurück, die die Schale ausführen muss (Zwischenablage — der
/// Arbeiter-Thread führt sie wie die Effekte des Kerns aus; Einfügen
/// entsteht hier **nie**).
pub fn fuehre_aus(
    workbench: &mut Workbench,
    engine: &mut Engine,
    polisher: &mut dyn Polish,
    command: UiCommand,
) -> (Result<Antwort, Meldung>, Vec<Effect>) {
    let mut effects = Vec::new();
    let ergebnis = command_ausfuehren(workbench, engine, polisher, command, &mut effects);
    let antwort = match ergebnis {
        Ok(mut antwort) => {
            antwort.zustand = zustand_text(workbench.zustand);
            antwort.fifo = match fifo_eintraege(engine.store(), workbench.fifo_limit) {
                Ok(fifo) => fifo,
                Err(fehler) => return (Err(uebersetze(fehler)), effects),
            };
            Ok(antwort)
        }
        Err(meldung) => Err(meldung),
    };
    (antwort, effects)
}

fn command_ausfuehren(
    workbench: &mut Workbench,
    engine: &mut Engine,
    polisher: &mut dyn Polish,
    command: UiCommand,
    effects: &mut Vec<Effect>,
) -> Result<Antwort, Meldung> {
    match command {
        UiCommand::Start => {
            let mut antwort = leere_antwort();
            antwort.prompts = Some(prompt_daten(engine.store())?);
            antwort.auswahl = Some(auswahl_daten(workbench.auswahl));
            Ok(antwort)
        }
        UiCommand::Diktat { id } => {
            let mut antwort = leere_antwort();
            antwort.diktat = Some(diktat_daten(&engine.store().get(id)?));
            Ok(antwort)
        }
        UiCommand::KorrigiereRohtext { id, text } => {
            verweigere_wenn_offen(engine, id)?;
            let diktat = engine.store().correct_raw(id, &text)?;
            let mut antwort = leere_antwort();
            antwort.diktat = Some(diktat_daten(&diktat));
            Ok(antwort)
        }
        UiCommand::SetzePoliert { id, text } => {
            verweigere_wenn_offen(engine, id)?;
            let diktat = engine.store().set_polished(id, &text)?;
            let mut antwort = leere_antwort();
            antwort.diktat = Some(diktat_daten(&diktat));
            Ok(antwort)
        }
        UiCommand::VerlasseAnsicht { id, ansicht, text } => {
            // Speichern und liefern — bedingungslos, beide Formate, kein
            // Einfügen (DECISIONS 2026-11-19; Auslöser 2026-12-02).
            verweigere_wenn_offen(engine, id)?;
            match ansicht {
                View::Raw => {
                    let diktat = engine.store().correct_raw(id, &text)?;
                    effects.push(Effect::WriteClipboard {
                        html: raw_fragment_html(&text),
                        text,
                    });
                    let mut antwort = leere_antwort();
                    antwort.diktat = Some(diktat_daten(&diktat));
                    Ok(antwort)
                }
                View::Polished => {
                    let diktat = engine.store().set_polished(id, &text)?;
                    let mut antwort = leere_antwort();
                    antwort.diktat = Some(diktat_daten(&diktat));
                    match deliver(&text) {
                        Ok(delivery) => effects.push(Effect::WriteClipboard {
                            html: delivery.html,
                            text: delivery.text,
                        }),
                        // Speichern ja, Liefern nein: der Text steht im
                        // Fenster, die Zwischenablage behält, was sie hat —
                        // der Fehler wird gemeldet, nicht repariert.
                        Err(fehler) => {
                            antwort.meldung =
                                Some(Meldung::neu(code::LIEFERUNG, fehler.to_string()))
                        }
                    }
                    Ok(antwort)
                }
            }
        }
        UiCommand::KopiereAnsicht { id, ansicht, text } => {
            // Der sichtbare Reiter, jederzeit: ohne Speichern (der Text ist
            // ja sichtbar, nicht Wahrheit der Datenbank), ohne Einfügen.
            // Das Diktat muss existieren — die kennung gehört zur Antwort.
            let _stand = engine.store().get(id)?;
            match ansicht {
                View::Raw => {
                    effects.push(Effect::WriteClipboard {
                        html: raw_fragment_html(&text),
                        text,
                    });
                    Ok(leere_antwort())
                }
                View::Polished => match deliver(&text) {
                    Ok(delivery) => {
                        effects.push(Effect::WriteClipboard {
                            html: delivery.html,
                            text: delivery.text,
                        });
                        Ok(leere_antwort())
                    }
                    Err(fehler) => Err(Meldung::neu(code::LIEFERUNG, fehler.to_string())),
                },
            }
        }
        UiCommand::NeuesDiktat { text } => {
            let diktat = engine
                .store()
                .begin_dictation_from_text(&text, workbench.fifo_limit)?;
            let mut antwort = leere_antwort();
            antwort.diktat = Some(diktat_daten(&diktat));
            Ok(antwort)
        }
        UiCommand::Anhaengen { id, text } => {
            // Invariante 5: offene Transkription ⇒ typisierter Fehler,
            // kein Panic, der Hinweis geht ins Fenster.
            let diktat = engine.store().append_raw(id, &text)?;
            let mut antwort = leere_antwort();
            antwort.diktat = Some(diktat_daten(&diktat));
            Ok(antwort)
        }
        UiCommand::PromptAnwenden { id } => {
            let prompts = politur_prompts(engine, workbench.auswahl).ok_or_else(|| {
                Meldung::neu(
                    code::PROMPT_AUSWAHL,
                    "Kein User-Prompt gewählt: „Prompt anwenden“ braucht eine Prompt-Auswahl \
                     — bitte unten eine treffen. Still roh geliefert wird nie.",
                )
            })?;
            verweigere_wenn_offen(engine, id)?;
            let diktat = engine.store().get(id)?;
            let polished = match polisher.polish(&prompts.system, &prompts.user, &diktat.raw_text) {
                Ok(polished) => polished,
                Err(fehler) => return Err(Meldung::neu(code::POLITUR, fehler.to_string())),
            };
            if polished.trim().is_empty() {
                return Err(Meldung::neu(
                    code::POLITUR,
                    "Die Politur lieferte einen leeren Text — geliefert wird nichts Halbes.",
                ));
            }
            // Erst validieren, dann den Slot setzen: ein unlieferbares
            // Ergebnis belegt den Slot nicht (kein halbes Polieren).
            let delivery = match deliver(&polished) {
                Ok(delivery) => delivery,
                Err(fehler) => return Err(Meldung::neu(code::LIEFERUNG, fehler.to_string())),
            };
            let diktat = engine.store().set_polished(id, &polished)?;
            // Liefern ja, einfügen nie — „Prompt anwenden" ist der
            // Workbench-Weg (DECISIONS 2026-11-15, ausnahmslos).
            effects.push(Effect::WriteClipboard {
                html: delivery.html,
                text: delivery.text,
            });
            let mut antwort = leere_antwort();
            antwort.diktat = Some(diktat_daten(&diktat));
            Ok(antwort)
        }
        UiCommand::PromptAnlegen {
            alias,
            ist_system,
            text,
        } => {
            let art = art(ist_system);
            engine.store().add_prompt(&alias, art, &text)?;
            bibliothek(workbench, engine, leere_antwort())
        }
        UiCommand::PromptAendern {
            id,
            alias,
            ist_system,
            text,
        } => {
            let art = art(ist_system);
            engine.store().update_prompt(id, &alias, art, &text)?;
            // Hat die Änderung einen gewählten Prompt getroffen (Text oder
            // Art), frisch betanken — sonst politierte die Engine weiter
            // mit dem Geistertext.
            if workbench.auswahl.system == Some(id) || workbench.auswahl.user == Some(id) {
                sync_auswahl(workbench, engine);
            }
            bibliothek(workbench, engine, leere_antwort())
        }
        UiCommand::PromptLoeschen { id } => {
            engine.store().delete_prompt(id)?;
            // Eine Auswahl, die den Gelöschten hält, wird still aufgeräumt:
            // sonst „diktieren poliert" mit einem Prompt, den es nicht mehr
            // gibt — die Engine bekäme den Geistertext für immer.
            if workbench.auswahl.system == Some(id) {
                workbench.auswahl.system = None;
            }
            if workbench.auswahl.user == Some(id) {
                workbench.auswahl.user = None;
            }
            sync_auswahl(workbench, engine);
            bibliothek(workbench, engine, leere_antwort())
        }
        UiCommand::AuswahlSetzen { system, user } => {
            if let Some(id) = system {
                let prompt = engine.store().prompt(id)?;
                if prompt.kind != PromptKind::System {
                    return Err(Meldung::neu(
                        code::FALSCHE_ART,
                        format!("Prompt {id:?} ist kein System-Prompt."),
                    ));
                }
            }
            if let Some(id) = user {
                let prompt = engine.store().prompt(id)?;
                if prompt.kind != PromptKind::User {
                    return Err(Meldung::neu(
                        code::FALSCHE_ART,
                        format!("Prompt {id:?} ist kein User-Prompt."),
                    ));
                }
            }
            workbench.auswahl = Auswahl { system, user };
            sync_auswahl(workbench, engine);
            bibliothek(workbench, engine, leere_antwort())
        }
    }
}

/// Der Rohtext als HTML: **ein** `<p>`, nur maskiert — dieselbe Regel wie der
/// Kern (`engine::raw_paragraph_html`, dort privat), bewusst **nicht** durch
/// [`deliver`]: der Rohtext ist reiner Text, jedes `#` oder `*` darin wäre
/// Fassade, und Invariante 10 verbietet jede Umformatierung. Der Test prüft
/// die Nutzlast.
fn raw_fragment_html(raw: &str) -> String {
    let mut html = String::with_capacity(raw.len() + 8);
    html.push_str("<p>");
    for ch in raw.chars() {
        match ch {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            _ => html.push(ch),
        }
    }
    html.push_str("</p>");
    html
}

/// Die Zustandsleiste: die Zustandsworte des Tray als Frontend-Worte.
pub fn zustand_text(state: State) -> &'static str {
    match state {
        State::Idle => "idle",
        State::Recording => "recording",
        State::Paused => "paused",
        State::Transcribing => "transcribing",
        State::Polishing => "polishing",
        State::Ready => "ready",
        State::Polished => "polished",
        State::Fehler => "fehler",
    }
}

// --- Hilfen ------------------------------------------------------------

fn leere_antwort() -> Antwort {
    Antwort {
        zustand: "",
        diktat: None,
        fifo: Vec::new(),
        prompts: None,
        auswahl: None,
        meldung: None,
    }
}

/// Prompt-Operationen antworten mit der frischen Bibliothek und Auswahl.
fn bibliothek(
    workbench: &Workbench,
    engine: &mut Engine,
    mut antwort: Antwort,
) -> Result<Antwort, Meldung> {
    antwort.prompts = Some(prompt_daten(engine.store())?);
    antwort.auswahl = Some(auswahl_daten(workbench.auswahl));
    Ok(antwort)
}

fn art(ist_system: bool) -> PromptKind {
    if ist_system {
        PromptKind::System
    } else {
        PromptKind::User
    }
}

/// Ein offenes Diktat nimmt keine Edits aus dem Fenster an: der Rohtext
/// wächst mit der laufenden Transkription, und der Abschluss würde jede
/// Korrektur still überschreiben. Der Store prüft das nur beim Append
/// (Invariante 5) — hier gilt es für jeden Edit.
fn verweigere_wenn_offen(engine: &mut Engine, id: DiktatId) -> Result<(), Meldung> {
    let diktat = engine.store().get(id)?;
    if diktat.is_open() {
        return Err(Meldung::neu(
            code::DIKTAT_OFFEN,
            format!(
                "Diktat {id} ist noch offen: die Transkription läuft — korrigieren und \
                 polieren erst nach dem Abschluss."
            ),
        ));
    }
    Ok(())
}

/// Holt die Auswahl frisch aus dem Store und betankt die Engine. Was
/// ungültig geworden ist (gelöscht oder in der Art geändert), fällt still
/// auf `None` der betroffenen Seite; ohne User-Prompt bekommt die Engine
/// `None` — „diktieren poliert" verweigert dann ehrlich.
fn sync_auswahl(workbench: &mut Workbench, engine: &mut Engine) {
    let mut auswahl = Auswahl::default();
    if let Some(id) = workbench.auswahl.system
        && matches!(engine.store().prompt(id), Ok(prompt) if prompt.kind == PromptKind::System)
    {
        auswahl.system = Some(id);
    }
    if let Some(id) = workbench.auswahl.user
        && matches!(engine.store().prompt(id), Ok(prompt) if prompt.kind == PromptKind::User)
    {
        auswahl.user = Some(id);
    }
    workbench.auswahl = auswahl;
    let prompts = politur_prompts(engine, auswahl);
    engine.set_polish(prompts);
}

/// Die Prompt-Texte zur Auswahl — ohne User-Prompt keine Auswahl.
fn politur_prompts(engine: &mut Engine, auswahl: Auswahl) -> Option<PolishPrompts> {
    let user = auswahl.user?;
    let user_text = engine.store().prompt(user).ok()?.prompt_text;
    let system_text = match auswahl.system {
        Some(id) => engine.store().prompt(id).ok()?.prompt_text,
        None => String::new(),
    };
    Some(PolishPrompts {
        system: system_text,
        user: user_text,
    })
}

fn auswahl_daten(auswahl: Auswahl) -> AuswahlDaten {
    AuswahlDaten {
        system: auswahl.system,
        user: auswahl.user,
        gueltig: auswahl.user.is_some(),
    }
}

fn diktat_daten(diktat: &Diktat) -> DiktatDaten {
    DiktatDaten::of(diktat)
}

fn prompt_daten(store: &Store) -> Result<Vec<PromptDaten>, Meldung> {
    Ok(store
        .prompts()?
        .into_iter()
        .map(|prompt| PromptDaten {
            id: prompt.id,
            alias: prompt.alias,
            ist_system: prompt.kind == PromptKind::System,
            text: prompt.prompt_text,
        })
        .collect())
}

fn fifo_eintraege(
    store: &Store,
    limit: usize,
) -> Result<Vec<FifoEintrag>, diktatwerkstatt_core::Error> {
    Ok(store
        .list(limit)?
        .into_iter()
        .map(|diktat| {
            let offen = diktat.is_open();
            let hat_poliert = diktat.polished_text.is_some();
            let vorschau = vorschau(&diktat.raw_text);
            FifoEintrag {
                id: diktat.id,
                created_at: diktat.created_at,
                offen,
                hat_poliert,
                vorschau,
            }
        })
        .collect())
}

/// Erste Zeile, höchstens 48 Zeichen — zum Wiedererkennen in der Liste,
/// nie der ganze Text.
fn vorschau(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(48).collect()
}

/// Kern-Fehler → Fenster-Meldung. Die Kern-Fehler tragen Nummern und
/// Ursachen, keine Textinhalte.
fn uebersetze(fehler: diktatwerkstatt_core::Error) -> Meldung {
    use diktatwerkstatt_core::Error as Kern;
    let code = match &fehler {
        Kern::TranscriptionOpen { .. } => code::DIKTAT_OFFEN,
        Kern::DiktatNotFound { .. } | Kern::PromptNotFound { .. } => code::NICHT_GEFUNDEN,
        Kern::AliasTaken { .. } => code::ALIAS_VERGEBEN,
        Kern::Delivery(_) => code::LIEFERUNG,
        _ => code::APP,
    };
    Meldung::neu(code, fehler.to_string())
}

#[cfg(test)]
mod tests {
    use diktatwerkstatt_core::{
        Capabilities, EngineConfig, Error, InsertPolicy, Polish, PromptKind, Store, Transcribe,
        WorkingDir,
    };

    use super::*;

    /// Politur-Fake: liefert, was man ihm sagt — oder scheitert absichtlich.
    struct FakePolitur {
        ausgabe: Ausgabe,
    }

    enum Ausgabe {
        Text(String),
        Leer,
        Gescheitert,
    }

    impl Polish for FakePolitur {
        fn polish(
            &mut self,
            _system: &str,
            _user: &str,
            _roh: &str,
        ) -> diktatwerkstatt_core::Result<String> {
            match &self.ausgabe {
                Ausgabe::Text(text) => Ok(text.clone()),
                Ausgabe::Leer => Ok(String::new()),
                // `#[non_exhaustive]` verbietet die Variantenkonstruktion —
                // der konstruierbare Schlüsselspeicher-Fehler tut denselben
                // Dienst.
                Ausgabe::Gescheitert => Err(Error::secret_store("Fake-Politur scheitert")),
            }
        }
    }

    /// Transkriptions-Fake: die Workbench-Tests transkribieren nichts.
    struct KeineTranskription;

    impl Transcribe for KeineTranskription {
        fn transcribe_fragment(
            &mut self,
            _dir: &WorkingDir,
            _nummer: u32,
            _genaeht: bool,
        ) -> diktatwerkstatt_core::Result<String> {
            Ok(String::new())
        }
    }

    /// Engine mit Fake-Diensten und einem echten Store im Tempverzeichnis —
    /// das tempfile-Muster der Kern-Tests, ohne App, ohne Netz, ohne GTK.
    struct Pruefstand {
        _tmp: tempfile::TempDir,
        workbench: Workbench,
        engine: Engine,
        polisher: FakePolitur,
    }

    fn pruefstand() -> Pruefstand {
        let tmp = tempfile::tempdir().expect("TempDir");
        // Echtes Audio-Wurzelverzeichnis im Tempverzeichnis: „diktieren
        // poliert" legt hier sein Diktat an, bevor die Maschine startet.
        let audio_root = tmp.path().join("audio");
        let store = Store::open(tmp.path().join("diktate.sqlite")).expect("Store");
        let engine = Engine::new(
            EngineConfig {
                capabilities: Capabilities::default(),
                insert_after_dictation: InsertPolicy::Never,
                workbench_window: None,
                audio_root: audio_root.clone(),
                fifo_limit: 7,
                polish: None,
            },
            store,
            Box::new(KeineTranskription),
            Box::new(FakePolitur {
                ausgabe: Ausgabe::Text(String::new()),
            }),
        );
        Pruefstand {
            _tmp: tmp,
            workbench: Workbench::new(7),
            engine,
            polisher: FakePolitur {
                ausgabe: Ausgabe::Text(String::new()),
            },
        }
    }

    fn fuehre(
        pruefstand: &mut Pruefstand,
        command: UiCommand,
    ) -> (Result<Antwort, Meldung>, Vec<Effect>) {
        fuehre_aus(
            &mut pruefstand.workbench,
            &mut pruefstand.engine,
            &mut pruefstand.polisher,
            command,
        )
    }

    /// Ein abgeschlossenes Diktat mit rohem Text und Politur im Slot.
    fn diktat_mit_inhalt(pruefstand: &mut Pruefstand) -> DiktatId {
        let id = pruefstand
            .engine
            .store()
            .begin_dictation_from_text("Satz eins. Satz zwei.", 7)
            .expect("Diktat")
            .id;
        pruefstand
            .engine
            .store()
            .set_polished(id, "Satz eins. Satz zwei.")
            .expect("Politur");
        id
    }

    fn auswahl_einrichten(pruefstand: &mut Pruefstand) -> PromptId {
        let (antwort, _) = fuehre(
            pruefstand,
            UiCommand::PromptAnlegen {
                alias: "DE-sachlich".to_owned(),
                ist_system: false,
                text: "Politiere sachlich: {{text}}".to_owned(),
            },
        );
        let id = antwort.expect("angelegt").prompts.expect("Bibliothek")[0].id;
        let (antwort, _) = fuehre(
            pruefstand,
            UiCommand::AuswahlSetzen {
                system: None,
                user: Some(id),
            },
        );
        antwort.expect("Auswahl").auswahl.expect("Auswahl");
        id
    }

    // --- „Prompt anwenden" ------------------------------------------------

    /// Schreibt `polished_text` UND liefert (Fake-Clipboard-Protokoll:
    /// der `WriteClipboard`-Effekt) UND fügt nicht ein.
    #[test]
    fn prompt_anwenden_schreibt_und_liefert_ohne_einfuegen() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);
        auswahl_einrichten(&mut stand);
        stand.polisher.ausgabe = Ausgabe::Text("Satz eins. **Zwei.**".to_owned());

        let (antwort, effects) = fuehre(&mut stand, UiCommand::PromptAnwenden { id });
        let antwort = antwort.expect("angewendet");

        // Der Slot steht — die Politur über das ganze rohe Transkript.
        assert_eq!(
            stand
                .engine
                .store()
                .get(id)
                .unwrap()
                .polished_text
                .as_deref(),
            Some("Satz eins. **Zwei.**")
        );
        // Geliefert wird über `deliver`: Fett wird <strong>, der Reintext
        // verliert die Sternchen.
        assert_eq!(
            effects,
            vec![Effect::WriteClipboard {
                html: "<p>Satz eins. <strong>Zwei.</strong></p>".to_owned(),
                text: "Satz eins. Zwei.".to_owned(),
            }]
        );
        // Kein Einfügen — der konstante Weg der Workbench.
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::InsertKeystroke))
        );
        assert_eq!(
            antwort.diktat.expect("Diktat").poliert.as_deref(),
            Some("Satz eins. **Zwei.**")
        );
    }

    /// Ohne User-Prompt wird verweigert — still roh geliefert wird nie.
    #[test]
    fn prompt_anwenden_verweigert_ohne_user_prompt() {
        let mut stand = pruefstand();
        // Ohne Politur im Slot — hier soll wirklich nichts passieren.
        let id = stand
            .engine
            .store()
            .begin_dictation_from_text("Satz eins. Satz zwei.", 7)
            .expect("Diktat")
            .id;

        let (antwort, effects) = fuehre(&mut stand, UiCommand::PromptAnwenden { id });
        let meldung = antwort.expect_err("verweigert");
        assert_eq!(meldung.code, code::PROMPT_AUSWAHL);
        // Nichts passiert: kein Effekt, kein Slot, Rohtext unberührt.
        assert!(effects.is_empty());
        assert!(
            stand
                .engine
                .store()
                .get(id)
                .unwrap()
                .polished_text
                .is_none()
        );
    }

    /// Gegenprobe 2: Ohne die `deliver`-Validierung wäre die Tabelle im
    /// Slot gelandet — der Test verlangt den typisierten Fehler, Slot und
    /// Effekte bleiben unberührt (kein halbes Polieren).
    #[test]
    fn prompt_anwenden_liefert_nicht_bei_unlieferbarer_politur() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);
        auswahl_einrichten(&mut stand);
        stand.polisher.ausgabe = Ausgabe::Text("| a | b |\n|---|---|\n| 1 | 2 |".to_owned());

        let (antwort, effects) = fuehre(&mut stand, UiCommand::PromptAnwenden { id });
        let meldung = antwort.expect_err("typisierter Fehler");
        assert_eq!(meldung.code, code::LIEFERUNG);
        assert!(
            meldung.text.contains("Tabelle"),
            "Fehler nennt das Konstrukt: {}",
            meldung.text
        );
        assert!(
            effects.is_empty(),
            "kein halbes Polieren: nichts geht in die Zwischenablage"
        );
        assert!(
            stand
                .engine
                .store()
                .get(id)
                .unwrap()
                .polished_text
                .as_deref()
                == Some("Satz eins. Satz zwei."),
            "der alte Slot bleibt stehen — nichts wird weggeschmissen"
        );
        assert_eq!(
            stand.engine.store().get(id).unwrap().raw_text,
            "Satz eins. Satz zwei.",
            "der Rohtext bleibt unberührt"
        );
    }

    /// Scheitert die Politur, bleibt alles, wie es war — inklusive des
    /// bereits vorhandenen polierten Transkripts.
    #[test]
    fn prompt_anwenden_laesst_alles_unberuehrt_bei_politurfehler() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);
        auswahl_einrichten(&mut stand);
        stand.polisher.ausgabe = Ausgabe::Gescheitert;

        let (antwort, effects) = fuehre(&mut stand, UiCommand::PromptAnwenden { id });
        let meldung = antwort.expect_err("Politurfehler");
        assert_eq!(meldung.code, code::POLITUR);
        assert!(effects.is_empty());
        let diktat = stand.engine.store().get(id).unwrap();
        assert_eq!(
            diktat.polished_text.as_deref(),
            Some("Satz eins. Satz zwei.")
        );
        assert_eq!(diktat.raw_text, "Satz eins. Satz zwei.");
    }

    /// Eine leere Politur wäre eine Kürzung des Transkripts — dieselbe
    /// Regel wie `LlmEmpty`.
    #[test]
    fn prompt_anwenden_verweigert_leere_politur() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);
        auswahl_einrichten(&mut stand);
        stand.polisher.ausgabe = Ausgabe::Leer;

        let (antwort, effects) = fuehre(&mut stand, UiCommand::PromptAnwenden { id });
        let meldung = antwort.expect_err("leere Politur");
        assert_eq!(meldung.code, code::POLITUR);
        assert!(effects.is_empty());
    }

    /// Ein offenes Diktat wird nicht politiert: der Rohtext in der Datenbank
    /// ist während der Aufnahme nicht die Wahrheit.
    #[test]
    fn prompt_anwenden_verweigert_bei_offenem_diktat() {
        let mut stand = pruefstand();
        let audio_root = stand._tmp.path().to_path_buf();
        let id = stand
            .engine
            .store()
            .begin_dictation(&audio_root, 7)
            .expect("offenes Diktat")
            .id;
        auswahl_einrichten(&mut stand);

        let (antwort, effects) = fuehre(&mut stand, UiCommand::PromptAnwenden { id });
        let meldung = antwort.expect_err("offen");
        assert_eq!(meldung.code, code::DIKTAT_OFFEN);
        assert!(effects.is_empty());
    }

    // --- Bearbeiten und Liefern -------------------------------------------

    /// Gegenprobe 1: Ohne die Lieferung im Verlassen wäre kein
    /// `WriteClipboard` im Effekt-Vektor — der Test verlangt sie, ohne
    /// Einfügen, beide Formate (HTML maskiert, Reintext unverändert).
    #[test]
    fn verlassen_liefert_bedingungslos_ohne_einfuegen() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);

        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::VerlasseAnsicht {
                id,
                ansicht: View::Raw,
                text: "Satz eins. Korrigiert.".to_owned(),
            },
        );
        antwort.expect("verlassen");
        assert_eq!(
            effects,
            vec![Effect::WriteClipboard {
                html: "<p>Satz eins. Korrigiert.</p>".to_owned(),
                text: "Satz eins. Korrigiert.".to_owned(),
            }],
            "beide Formate, bedingungslos"
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::InsertKeystroke))
        );
        // Gespeichert ist auch: der Rohtext steht korrigiert, das Polierte
        // ist verworfen (Invariante 6).
        let diktat = stand.engine.store().get(id).unwrap();
        assert_eq!(diktat.raw_text, "Satz eins. Korrigiert.");
        assert!(diktat.polished_text.is_none(), "Invariante 6: verworfen");
    }

    /// Dasselbe für den polierten Reiter: speichern, liefern, kein Einfügen
    /// — und der Rohtext bleibt, wie er ist.
    #[test]
    fn verlassen_poliert_liefert_ueber_deliver() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);

        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::VerlasseAnsicht {
                id,
                ansicht: View::Polished,
                text: "Satz eins. **Zwei.**".to_owned(),
            },
        );
        let antwort = antwort.expect("verlassen");
        assert_eq!(
            effects,
            vec![Effect::WriteClipboard {
                html: "<p>Satz eins. <strong>Zwei.</strong></p>".to_owned(),
                text: "Satz eins. Zwei.".to_owned(),
            }]
        );
        assert_eq!(
            stand.engine.store().get(id).unwrap().raw_text,
            "Satz eins. Satz zwei.",
            "der Rohtext bleibt unberührt"
        );
        // Kein Altlast-Hinweis: die Lieferung ging durch.
        assert!(antwort.meldung.is_none());
    }

    /// Ist das polierte Transkript nicht lieferbar, wird gespeichert (es
    /// steht im Fenster), gemeldet (typisierter Fehler) — aber nichts in
    /// die Zwischenablage gelegt.
    #[test]
    fn verlassen_poliert_meldet_unlieferbares() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);

        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::VerlasseAnsicht {
                id,
                ansicht: View::Polished,
                text: "| a | b |".to_owned(),
            },
        );
        let antwort = antwort.expect("verlassen geht durch");
        assert!(effects.is_empty(), "keine Lieferung");
        let meldung = antwort.meldung.expect("Hinweis statt Reparatur");
        assert_eq!(meldung.code, code::LIEFERUNG);
        assert_eq!(
            stand
                .engine
                .store()
                .get(id)
                .unwrap()
                .polished_text
                .as_deref(),
            Some("| a | b |"),
            "der Edit bleibt gespeichert — er steht im Fenster"
        );
    }

    /// Rohtext-Korrektur verwirft das Polierte — im Store und in der
    /// Antwort (so zeigt es das Fenster).
    #[test]
    fn rohtext_korrektur_verwirft_poliert_sichtbar() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);

        let (antwort, _) = fuehre(
            &mut stand,
            UiCommand::KorrigiereRohtext {
                id,
                text: "Satz eins. Satz drei.".to_owned(),
            },
        );
        let diktat = antwort.expect("korrigiert").diktat.expect("frischer Stand");
        assert_eq!(diktat.rohtext, "Satz eins. Satz drei.");
        assert!(diktat.poliert.is_none(), "verworfen — die Antwort zeigt es");
        assert!(
            stand
                .engine
                .store()
                .get(id)
                .unwrap()
                .polished_text
                .is_none()
        );
    }

    /// Ein Edit im offenen Diktat wird verweigert: der Abschluss würde ihn
    /// still überschreiben.
    #[test]
    fn korrektur_verweigert_bei_offener_transkription() {
        let mut stand = pruefstand();
        let audio_root = stand._tmp.path().to_path_buf();
        let id = stand
            .engine
            .store()
            .begin_dictation(&audio_root, 7)
            .expect("offenes Diktat")
            .id;

        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::KorrigiereRohtext {
                id,
                text: "wird nicht gespeichert".to_owned(),
            },
        );
        let meldung = antwort.expect_err("verweigert");
        assert_eq!(meldung.code, code::DIKTAT_OFFEN);
        assert!(effects.is_empty());
        assert_eq!(stand.engine.store().get(id).unwrap().raw_text, "");
    }

    /// Gegenprobe-Anker Append: offene Transkription ⇒ `TranscriptionOpen`
    /// als typisierter Fehler (Invariante 5), kein Panic, kein Effekt.
    #[test]
    fn anhaengen_verweigert_bei_offener_transkription() {
        let mut stand = pruefstand();
        let audio_root = stand._tmp.path().to_path_buf();
        let id = stand
            .engine
            .store()
            .begin_dictation(&audio_root, 7)
            .expect("offenes Diktat")
            .id;

        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::Anhaengen {
                id,
                text: "Nachtrag".to_owned(),
            },
        );
        let meldung = antwort.expect_err("typisierter Fehler");
        assert_eq!(meldung.code, code::DIKTAT_OFFEN);
        assert!(
            meldung.text.contains("noch offen"),
            "Kern-Meldung durchgereicht: {}",
            meldung.text
        );
        assert!(effects.is_empty());
    }

    /// Anhängen verwirft das Polierte (Invariante 6, sichtbar in der Antwort).
    #[test]
    fn anhaengen_verwirft_poliert() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);

        let (antwort, _) = fuehre(
            &mut stand,
            UiCommand::Anhaengen {
                id,
                text: " Nachtrag.".to_owned(),
            },
        );
        let diktat = antwort.expect("angehängt").diktat.expect("frischer Stand");
        assert_eq!(diktat.rohtext, "Satz eins. Satz zwei. Nachtrag.");
        assert!(diktat.poliert.is_none());
    }

    // --- Knopf „In die Zwischenablage" -------------------------------------

    /// Roh: maskiertes `<p>`, **nicht** durch `deliver` — Markdown-Zeichen
    /// bleiben, wie sie sind (Invariante 10).
    #[test]
    fn kopierknopf_roh_maskiert_ohne_deliver() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);

        let roh = "# Kein Markdown *bleibt* & <wird> maskiert";
        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::KopiereAnsicht {
                id,
                ansicht: View::Raw,
                text: roh.to_owned(),
            },
        );
        antwort.expect("geliefert");
        assert_eq!(
            effects,
            vec![Effect::WriteClipboard {
                html: "<p># Kein Markdown *bleibt* &amp; &lt;wird&gt; maskiert</p>".to_owned(),
                text: roh.to_owned(),
            }],
            "keine Überschrift, kein Fett, kein Kursiv — nur maskiert"
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::InsertKeystroke))
        );
    }

    /// Poliert: über `deliver`, mit typisiertem Fehler statt Reparatur.
    #[test]
    fn kopierknopf_poliert_liefert_ueber_deliver() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);

        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::KopiereAnsicht {
                id,
                ansicht: View::Polished,
                text: "**Fett.**".to_owned(),
            },
        );
        antwort.expect("geliefert");
        assert_eq!(
            effects,
            vec![Effect::WriteClipboard {
                html: "<p><strong>Fett.</strong></p>".to_owned(),
                text: "Fett.".to_owned(),
            }]
        );

        // Unlieferbares: typisierter Fehler, keine Zwischenablage.
        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::KopiereAnsicht {
                id,
                ansicht: View::Polished,
                text: "| a | b |".to_owned(),
            },
        );
        let meldung = antwort.expect_err("typisierter Fehler");
        assert_eq!(meldung.code, code::LIEFERUNG);
        assert!(effects.is_empty());
    }

    // --- Neues Diktat aus der Zwischenablage -------------------------------

    /// Endet als abgeschlossenes Diktat mit leerem/keinem `audio_dir`
    /// (Invariante 1) und ist sofort append- und polierfähig.
    #[test]
    fn neues_diktat_aus_zwischenablage_ist_abgeschlossen() {
        let mut stand = pruefstand();
        let (antwort, effects) = fuehre(
            &mut stand,
            UiCommand::NeuesDiktat {
                text: "Langes Protokoll aus der Zwischenablage.".to_owned(),
            },
        );
        let ergebnis = antwort.expect("angelegt");
        let diktat = ergebnis.diktat.expect("frischer Stand");
        assert!(!diktat.offen, "kein audio_dir — abgeschlossen geboren");
        assert_eq!(diktat.rohtext, "Langes Protokoll aus der Zwischenablage.");
        assert!(diktat.poliert.is_none());
        assert!(
            effects.is_empty(),
            "Anlegen liefert nichts in die Zwischenablage"
        );
        // Der FIFO in der Antwort führt es an der Spitze.
        assert_eq!(ergebnis.fifo[0].id, diktat.id, "neueste zuerst");
        assert!(!ergebnis.fifo[0].offen);
    }

    // --- Prompt-Bibliothek und Auswahl --------------------------------------

    /// Gegenprobe 3: Löschen ohne Auswahl-Aufräum hielte den Geist — der
    /// Test verlangt, dass der Kern danach „diktieren poliert" verweigert.
    #[test]
    fn prompt_loeschen_raeumt_die_auswahl_auf() {
        let mut stand = pruefstand();
        let id = diktat_mit_inhalt(&mut stand);
        let prompt_id = auswahl_einrichten(&mut stand);

        // Noch gültig: der Kern nimmt „diktieren poliert" an — das ist der
        // Zeuge, dass die Auswahl wirklich in der Engine steht.
        assert!(stand.engine.handle(diktier_poliert()).is_ok());
        // Umschalter zurückstellen (Stille: kein Fragment, kein Effekt auf
        // die Zwischenablage), sonst BEENDETE der nächste Druck nur die
        // laufende Aufnahme, statt sich zu verweigern.
        stand.engine.handle(diktier_poliert()).expect("beendet");
        stand
            .engine
            .handle(diktatwerkstatt_core::Event::AudioComplete)
            .expect("Stille ist kein Fehler");

        let (antwort, _) = fuehre(&mut stand, UiCommand::PromptLoeschen { id: prompt_id });
        let auswahl = antwort.expect("gelöscht").auswahl.expect("Auswahl");
        assert_eq!(auswahl.user, None);
        assert!(!auswahl.gueltig);

        // Jetzt verweigert der Kern ehrlich statt mit dem Geistertext zu
        // politieren.
        assert!(matches!(
            stand.engine.handle(diktier_poliert()),
            Err(Error::PromptChoiceMissing)
        ));
        // Nebenbei: das Diktat blieb unberührt.
        assert_eq!(
            stand.engine.store().get(id).unwrap().raw_text,
            "Satz eins. Satz zwei."
        );
    }

    /// Die Auswahl betankt die Engine — „diktieren poliert" geht ohne
    /// `PromptChoiceMissing` durch (und legt dann ein Diktat an, das der
    /// Test gleich wieder fallen lässt: der Store räumt beim FIFO).
    #[test]
    fn auswahl_setzen_betankt_die_engine() {
        let mut stand = pruefstand();
        auswahl_einrichten(&mut stand);
        assert!(stand.engine.handle(diktier_poliert()).is_ok());
    }

    /// Ändert die Art eines gewählten Prompts, verliert die Auswahl ihn:
    /// ein User-Prompt, der System wird, ist keiner mehr.
    #[test]
    fn prompt_aendern_mit_neuer_art_verliert_die_auswahl() {
        let mut stand = pruefstand();
        let prompt_id = auswahl_einrichten(&mut stand);

        let (antwort, _) = fuehre(
            &mut stand,
            UiCommand::PromptAendern {
                id: prompt_id,
                alias: "Rolle".to_owned(),
                ist_system: true,
                text: "Du bist ein Protokollant.".to_owned(),
            },
        );
        let auswahl = antwort.expect("geändert").auswahl.expect("Auswahl");
        assert_eq!(auswahl.user, None, "User-Auswahl entfällt mit der Art");
        assert!(matches!(
            stand.engine.handle(diktier_poliert()),
            Err(Error::PromptChoiceMissing)
        ));
        // Die Bibliothek zeigt die neue Art.
        let prompts = stand.engine.store().prompts().unwrap();
        assert_eq!(prompts[0].kind, PromptKind::System);
    }

    /// Der Start liefert FIFO, Bibliothek und Auswahl — alles, was das
    /// Fenster beim Öffnen zeigt (die 600 ms leben davon).
    #[test]
    fn start_liefert_fifo_bibliothek_und_auswahl() {
        let mut stand = pruefstand();
        diktat_mit_inhalt(&mut stand);
        auswahl_einrichten(&mut stand);

        let (antwort, _) = fuehre(&mut stand, UiCommand::Start);
        let antwort = antwort.expect("Start");
        assert_eq!(antwort.fifo.len(), 1);
        assert_eq!(antwort.fifo[0].vorschau, "Satz eins. Satz zwei.");
        assert!(!antwort.fifo[0].offen);
        assert!(antwort.fifo[0].hat_poliert);
        assert_eq!(antwort.prompts.as_ref().expect("Bibliothek").len(), 1);
        assert!(antwort.auswahl.expect("Auswahl").gueltig);
        assert_eq!(antwort.zustand, "idle");
    }

    /// Ein Diktat ohne Politur zeigt einen leeren zweiten Reiter — keine
    /// Altlast (das Polierte des Vorgängers wandert nicht hinein).
    #[test]
    fn neues_diktat_ohne_politur_zeigt_leeren_reiter() {
        let mut stand = pruefstand();
        diktat_mit_inhalt(&mut stand);

        let (antwort, _) = fuehre(
            &mut stand,
            UiCommand::NeuesDiktat {
                text: "Zweites Diktat.".to_owned(),
            },
        );
        let diktat = antwort.expect("angelegt").diktat.expect("frischer Stand");
        assert!(diktat.poliert.is_none(), "leerer Reiter, keine Altlast");
        assert_eq!(diktat.rohtext, "Zweites Diktat.");
    }

    fn diktier_poliert() -> diktatwerkstatt_core::Event {
        diktatwerkstatt_core::Event::DictatePolished { foreground: None }
    }
}
