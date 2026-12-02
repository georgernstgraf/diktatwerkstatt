//! Der Fast Path: Zustände, Ereignisse, Effekte — und die [`Engine`], die
//! sie mit dem [`Store`] und den Diensten verdrahtet (#8).
//!
//! # Effekte sind Daten, die Zustandsmaschine ist rein (bindend)
//!
//! Die Zustandsmaschine ([`Machine`], bewusst privat) ist **reine Logik**:
//! `handle(event)` und `signal(…)` geben `Vec<Effect>` zurück und führen
//! **kein I/O aus** — kein Store-Zugriff, kein Netz, keine Zwischenablage.
//! Die [`Engine`] führt die kerninternen Effekte aus
//! ([`Effect::TranscribeFragment`] über den [`Transcribe`]-Trait,
//! [`Effect::Polish`] über den [`Polish`]-Trait, die Store-Vorgänge
//! `begin_dictation`/`finish_transcription`/`set_polished`) und gibt der
//! Schale nur die Effekte zurück, die **ihre** Welt betreffen:
//! Zwischenablage, Tastendruck, Tray, Fenster. Damit ist die
//! Fähigkeitsleiter zur Testsuite geworden (E2): ein Fake mit
//! `{foreground_window: nein, insert_keystroke: nein}` ist Wayland, einer
//! mit `{ja, ja}` ist X11 — derselbe Kern, ohne Hardware.
//!
//! # Die Regeln dieses Moduls (alle bindend)
//!
//! - **Umschalter:** die Diktier-Hotkeys sind Umschalter; während einer
//!   Aufnahme beenden **beide**. Das Moduspaar (roh/poliert) wird beim
//!   Start entschieden. „Pausieren/Fortsetzen" (der dritte Hotkey) ist nur
//!   in [`State::Recording`] und [`State::Paused`] wirksam. Space (Pause)
//!   und Enter (Ende) gelten nur im fokussierten eigenen Fenster — im Kern
//!   sind es **dieselben** Ereignisse wie die Hotkeys; die Schale
//!   entscheidet, ob sie sie sendet.
//! - **Ein Fehlerzustand:** [`State::Fehler`], kein zweiter.
//! - **Lieferung:** genau **einmal** pro Diktat, atomar mit dem Abschluss —
//!   vorher bleibt die Zwischenablage unberührt. „Diktieren roh" liefert
//!   den Rohtext, „diktieren poliert" das polierte Transkript; scheitert
//!   die Politur, geht der **Rohtext als Rückfall** hinein — niemals wird
//!   Text weggerufen oder weggeworfen. Nur Stille liefert nichts.
//! - **Einfügen:** höchstens **ein** Einfügen pro Diktat-Abschluss, nie bei
//!   „Prompt anwenden" (das ist der Workbench-Weg: er liefert, er fügt
//!   **nie** ein — diese Konstante gilt ausnahmslos). Nie ins eigene
//!   Fenster, auch bei [`InsertPolicy::Always`]. Kein Fenster wird
//!   reaktiviert, kein Meldungsfenster bei gescheitertem Einfügen — der
//!   Text bleibt in der Zwischenablage.
//! - **Degradation:** was die Plattform nicht kann, fällt auf die sichere
//!   Seite ([`InsertPolicy::effective`]).
//!
//! Der Kern ist synchron (wie die Clients aus #6): die Schale ruft
//! [`Engine::handle`] aus ihrem Arbeiter-Thread und führt die
//! zurückgegebenen Effekte aus, wo ihre Ereignisschleife läuft.

use std::path::PathBuf;

use crate::capabilities::{Capabilities, InsertKeystroke};
use crate::error::{Error, Result};
use crate::fragments::WorkingDir;
use crate::store::{DiktatId, Store};

/// Die acht Zustände des Fast Path — zugleich die Tray-Zustände, genau
/// **ein** Fehlerzustand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nichts läuft; ein Diktier-Hotkey startet.
    Idle,
    /// Aufnahme läuft — das Tray blinkt.
    Recording,
    /// Aufnahme pausiert; Space oder der dritte Hotkey setzt fort.
    Paused,
    /// Aufnahme beendet, der Abschluss wartet auf das letzte Fragment.
    Transcribing,
    /// Rohtext steht, die Politur läuft.
    Polishing,
    /// Rohtext geliefert („diktieren roh").
    Ready,
    /// Poliertes Transkript geliefert („diktieren poliert").
    Polished,
    /// Der eine Fehlerzustand — der Fensterhinweis steht in
    /// [`Engine::last_error`].
    Fehler,
}

/// Das Moduspaar — beim Start des Diktats entschieden, danach unveränderlich.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationMode {
    /// „Diktieren roh": der Rohtext geht in die Zwischenablage.
    Raw,
    /// „Diktieren poliert": das polierte Transkript geht in die
    /// Zwischenablage, die aktuelle Prompt-Auswahl wird automatisch
    /// angewendet.
    Polished,
}

/// Ein opakes Fenster-Token — die Schale vergibt die Zahl, der Kern
/// **vergleicht** sie nur.
///
/// Der Kern kennt keine Fenster-API (Grenze aus #8): `same_window` vergleicht
/// zwei dieser Token auf Gleichheit, und [`EngineConfig::workbench_window`]
/// ist das Token des eigenen Fensters — „nie ins eigene Fenster einfügen"
/// braucht mehr als einen Vergleich nicht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowToken(u64);

impl WindowToken {
    /// Ein Token aus der Zahl, die die Schale für ihr Fenster vergibt.
    pub fn new(id: u64) -> Self {
        Self(id)
    }
}

/// Die Einstellung `insert_after_dictation` (`never` / `same_window` /
/// `always`, Default `same_window`) — eine **Einstellung**, kein Automatismus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InsertPolicy {
    /// Nie einfügen — nur liefern.
    Never,
    /// (Default) Einfügen, wenn das Vordergrundfenster beim Abschluss
    /// dasselbe ist wie beim Start des Diktats.
    #[default]
    SameWindow,
    /// Immer einfügen — außer ins eigene Fenster (das bleibt verboten).
    Always,
}

impl InsertPolicy {
    /// Die **wirksame** Politik nach der Degradationsregel (E2, bindend):
    /// was die Plattform nicht kann, fällt auf die sichere Seite.
    ///
    /// - ohne Fähigkeit `insert_keystroke` ⇒ [`InsertPolicy::Never`]
    /// - [`InsertPolicy::SameWindow`] ohne Fähigkeit `foreground_window` ⇒
    ///   [`InsertPolicy::Never`], **nie** [`InsertPolicy::Always`]
    ///
    /// Es gibt keinen Weg, auf dem eine fehlende Fähigkeit zu einem
    /// großzügigeren Verhalten führt.
    pub fn effective(self, capabilities: &Capabilities) -> Self {
        if capabilities.insert_keystroke == InsertKeystroke::No {
            return Self::Never;
        }
        if self == Self::SameWindow && !capabilities.foreground_window {
            return Self::Never;
        }
        self
    }
}

/// Was hineingeht: Ereignisse der Schale — Hotkeys, Fenster-Tasten und die
/// Audioseite.
///
/// Space (Pause) und Enter (Ende) gibt es nur im fokussierten eigenen
/// Fenster; die Schale entscheidet, ob sie sie sendet — der Kern kennt
/// keinen Unterschied zwischen Tastatur und Hotkey.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// „Diktieren roh" — **Umschalter**: im Leerlauf (und in den
    /// Ruhe- und Fehlerzuständen) startet er ein rohes Diktat, während
    /// einer Aufnahme beendet er sie (wie jeder Diktier-Hotkey).
    /// `foreground` ist das Vordergrundfenster beim Druck als opakes
    /// Token der Schale — [`None`], wenn die Plattform keines lesen kann.
    /// Enter im eigenen Fenster sendet die Schale als dasselbe Ereignis.
    DictateRaw {
        /// Das Vordergrundfenster beim Druck, soweit die Plattform es kennt.
        foreground: Option<WindowToken>,
    },
    /// „Diktieren poliert" — derselbe Umschalter für ein poliertes Diktat;
    /// beim Start wird die aktuelle Prompt-Auswahl
    /// ([`EngineConfig::polish`]) angewendet.
    DictatePolished {
        /// Das Vordergrundfenster beim Druck, soweit die Plattform es kennt.
        foreground: Option<WindowToken>,
    },
    /// „Pausieren/Fortsetzen" — der dritte Hotkey, nur in
    /// [`State::Recording`] und [`State::Paused`] wirksam. Space im
    /// eigenen Fenster sendet die Schale als dasselbe Ereignis.
    TogglePause,
    /// Ein Fragment wurde committet: `NNN.wav` liegt im Arbeitsverzeichnis.
    /// `stitched` sagt, ob seine Naht konditioniert ist (Vorfragment
    /// vorhanden war) — nur dann erwarten Pre-roll, Naht-Prompt und
    /// Echo-Trim etwas.
    FragmentCommitted {
        /// Die Fragmentnummer, `1` bis `999`.
        number: u32,
        /// Wurde die Naht dieses Fragments konditioniert?
        stitched: bool,
    },
    /// Die Audioseite hat **alles** committet: nach dem Stopp wird kein
    /// `NNN.wav` mehr kommen. Erst jetzt läuft der Abschluss
    /// ([`State::Transcribing`] vorausgesetzt): offene Fragmente werden
    /// transkribiert (Fragment-Schleife), verkettet, committet, geliefert.
    ///
    /// Vertrag der Schale: erst senden, wenn jedes zugehörige
    /// [`Event::FragmentCommitted`] geliefert wurde — sonst liefe der
    /// Abschluss einem noch nicht geschriebenen Fragment davon.
    AudioComplete,
}

/// Was herauskommt: Effekte als Daten. Die Schale führt sie aus — außer den
/// beiden, die der Kern selbst ausführt (bei ihnen steht es dabei).
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Die Aufnahme beginnen — die Schale startet Mikrofon und
    /// Audio-Arbeiter. Das Diktat hat der Kern schon angelegt
    /// (`audio_dir` steht, Invariante 1).
    StartRecording {
        /// Das Moduspaar — beim Start entschieden, danach unveränderlich.
        mode: DictationMode,
    },
    /// Das Mikrofon stumm schalten (Pause).
    PauseRecording,
    /// Das Mikrofon wieder öffnen (Fortsetzen).
    ResumeRecording,
    /// Die Aufnahme beenden — die Schale hält den Audio-Arbeiter an und
    /// committet den Rest; danach sendet sie [`Event::AudioComplete`].
    StopRecording,
    /// Ein Fragment transkribieren — **führt der Kern aus** (über den
    /// [`Transcribe`]-Trait); erscheint nie in der Rückgabe der Engine.
    TranscribeFragment {
        /// Die Fragmentnummer.
        number: u32,
        /// Ist die Naht konditioniert?
        stitched: bool,
    },
    /// Die Politur anstoßen — **führt der Kern aus** (über den
    /// [`Polish`]-Trait); erscheint nie in der Rückgabe der Engine.
    Polish {
        /// Der Rohtext als **ein** Aufruf über das ganze Transkript.
        raw_text: String,
    },
    /// Beide Formate in die Systemzwischenablage — die Schale schreibt sie
    /// zusammen mit den Ausschlussformaten aus ihrer Fähigkeit
    /// `clipboard_exclusion`; der Kern liefert nur `{html, text}`.
    WriteClipboard {
        /// Das semantische HTML-Fragment (ohne `CF_HTML`-Umschlag).
        html: String,
        /// Derselbe Inhalt ohne Markdown.
        text: String,
    },
    /// Ein Strg+V (macOS: Cmd+V) — die Schale sendet es, wenn ihr die
    /// Fähigkeit `insert_keystroke` es erlaubt (`ja-mit-freigabe`: erst
    /// nach der Freigabe des Nutzers). Entsteht genau **einmal** pro
    /// Diktat-Abschluss, nie bei „Prompt anwenden".
    InsertKeystroke,
    /// Den Tray-Zustand setzen; `blink` nur während [`State::Recording`].
    SetTray {
        /// Der Zustand fürs Tray.
        state: State,
        /// Blinken während der Aufnahme.
        blink: bool,
    },
    /// Das Workbench-Fenster öffnen bzw. in den Vordergrund holen — der
    /// Fensterhinweis bei Fehlern (die Meldung selbst steht in
    /// [`Engine::last_error`]).
    OpenWindow,
}

/// Rückmeldungen der Engine an die Maschine — nachdem ein kerninterner
/// Effekt ausgeführt (oder verweigert) wurde.
///
/// Alles, was die Maschine dazu entscheidet, ist reine Logik: Tray,
/// Zwischenablage, Rückfall, Einfügen.
#[derive(Debug)]
enum Signal {
    /// Alle Fragmente stehen; der Rohtext ist committet, das
    /// Arbeitsverzeichnis entfernt (Invariante 3 — die Engine hat
    /// `finish_transcription` gerufen).
    AllFragmentsDone {
        /// Der verkettete Rohtext.
        raw_text: String,
    },
    /// Die Politur lieferte ein lieferbares Ergebnis; der Store-Slot
    /// (`polished_text`) ist gesetzt (Invarianten 7 und 8: Slot, Reiter und
    /// Zwischenablage in einem Zug).
    PolishDone {
        /// Das semantische HTML-Fragment des polierten Transkripts.
        html: String,
        /// Derselbe Inhalt ohne Markdown.
        text: String,
    },
    /// Die Politur ist gescheitert — oder das polierte Transkript ist
    /// nicht lieferbar (`DeliveryError`): beides ist derselbe Rückfall.
    PolishFailed,
    /// Ein Fragment wurde nicht angenommen (auch nicht nach allen Runden).
    /// Die `.wav` bleibt liegen, das Diktat bleibt offen für die
    /// Wiederaufnahme.
    TranscribeFailed,
}

/// Die reine Zustandsmaschine — kein I/O, kein Store, nur Entscheidungen.
///
/// Sie hält nur Daten: Zustand, Modus, Einfüge-Einstellungen und
/// Fenster-Token. Alles, was der Nutzer sieht (Tray, Zwischenablage,
/// Einfügen, Fenster), entsteht hier als [`Effect`], nirgends sonst.
struct Machine {
    /// Der aktuelle Zustand.
    state: State,
    /// Das Moduspaar des laufenden (oder letzten) Diktats.
    mode: Option<DictationMode>,
    /// Die Einstellung `insert_after_dictation`.
    insert: InsertPolicy,
    /// Die Fähigkeiten der Plattform (E2).
    capabilities: Capabilities,
    /// Das Fenster-Token der Workbench — „nie ins eigene Fenster".
    workbench: Option<WindowToken>,
    /// Das Vordergrundfenster beim Start des Diktats.
    start_window: Option<WindowToken>,
    /// Das Vordergrundfenster beim Beenden des Diktats — der Abschluss
    /// vergleicht mit ihm (der Nutzer beendet dort, wo er den Text will;
    /// wechselt er danach, wacht die Schale bei der Ausführung).
    stop_window: Option<WindowToken>,
    /// Der Rohtext des laufenden Abschlusses — Rückfall, wenn die Politur
    /// scheitert.
    raw_text: Option<String>,
}

impl Machine {
    /// Aus Fähigkeiten, Einfüge-Einstellung und Workbench-Token.
    fn new(
        capabilities: Capabilities,
        insert: InsertPolicy,
        workbench: Option<WindowToken>,
    ) -> Self {
        Self {
            state: State::Idle,
            mode: None,
            insert,
            capabilities,
            workbench,
            start_window: None,
            stop_window: None,
            raw_text: None,
        }
    }

    /// Ein Ereignis der Schale — reine Übergänge.
    fn handle(&mut self, event: Event) -> Vec<Effect> {
        match (self.state, event) {
            // Start: aus jedem Ruhe- oder Fehlerzustand. Beide Hotkeys
            // entscheiden hier ihren Modus — das Paar wird beim Start
            // entschieden und wechselt nicht mehr.
            (
                State::Idle | State::Ready | State::Polished | State::Fehler,
                Event::DictateRaw { foreground },
            ) => self.start(DictationMode::Raw, foreground),
            (
                State::Idle | State::Ready | State::Polished | State::Fehler,
                Event::DictatePolished { foreground },
            ) => self.start(DictationMode::Polished, foreground),
            // Während einer Aufnahme (auch pausiert) beenden BEIDE
            // Diktier-Hotkeys — der Modus bleibt der vom Start.
            (State::Recording | State::Paused, Event::DictateRaw { foreground }) => {
                self.stop(foreground)
            }
            (State::Recording | State::Paused, Event::DictatePolished { foreground }) => {
                self.stop(foreground)
            }
            // Der dritte Hotkey: nur in RECORDING/PAUSED wirksam.
            (State::Recording, Event::TogglePause) => {
                self.state = State::Paused;
                vec![
                    Effect::PauseRecording,
                    Effect::SetTray {
                        state: State::Paused,
                        blink: false,
                    },
                ]
            }
            (State::Paused, Event::TogglePause) => {
                self.state = State::Recording;
                vec![
                    Effect::ResumeRecording,
                    Effect::SetTray {
                        state: State::Recording,
                        blink: true,
                    },
                ]
            }
            // Fragmente werden sofort transkribiert — auch die, die nach
            // dem Stopp noch committet werden (der Rest).
            (
                State::Recording | State::Paused | State::Transcribing,
                Event::FragmentCommitted { number, stitched },
            ) => vec![Effect::TranscribeFragment { number, stitched }],
            // Stille Nachwehen: alles andere ist folgenlos. Während des
            // Abschlusses (TRANSCRIBING/POLISHING) sind die Hotkeys stumm —
            // er dauert Sekunden, und das Tray zeigt, dass gearbeitet wird.
            _ => Vec::new(),
        }
    }

    /// Eine Rückmeldung der Engine — der Abschluss entscheidet hier.
    fn signal(&mut self, signal: Signal) -> Vec<Effect> {
        match (self.state, signal) {
            (State::Transcribing, Signal::AllFragmentsDone { raw_text }) => self.complete(raw_text),
            // STT versagt mitten in der Aufnahme: anhalten, damit kein
            // weiteres Fragment anfällt — das Verzeichnis bleibt für die
            // Wiederaufnahme, die Zwischenablage bleibt unberührt.
            (State::Recording, Signal::TranscribeFailed) => {
                self.state = State::Fehler;
                vec![
                    Effect::StopRecording,
                    Effect::SetTray {
                        state: State::Fehler,
                        blink: false,
                    },
                    Effect::OpenWindow,
                ]
            }
            // STT versagt beim Abfüllen nach dem Stopp: dasselbe Bild, aber
            // die Aufnahme läuft schon nicht mehr.
            (State::Transcribing, Signal::TranscribeFailed) => {
                self.state = State::Fehler;
                vec![
                    Effect::SetTray {
                        state: State::Fehler,
                        blink: false,
                    },
                    Effect::OpenWindow,
                ]
            }
            (State::Polishing, Signal::PolishDone { html, text }) => {
                self.state = State::Polished;
                let mut effects = vec![Effect::WriteClipboard { html, text }];
                if self.insert_allowed() {
                    effects.push(Effect::InsertKeystroke);
                }
                effects.push(Effect::SetTray {
                    state: State::Polished,
                    blink: false,
                });
                effects
            }
            // Scheitert die Politur, geht der Rohtext als Rückfall in die
            // Zwischenablage — niemals wird Text weggeworfen. Kein Einfügen:
            // der Rückfall ist kein Abschluss, sondern ein Fehler mit
            // Fensterhinweis.
            (State::Polishing, Signal::PolishFailed) => {
                self.state = State::Fehler;
                let raw_text = self.raw_text.clone().unwrap_or_default();
                vec![
                    Effect::WriteClipboard {
                        html: raw_paragraph_html(&raw_text),
                        text: raw_text,
                    },
                    Effect::SetTray {
                        state: State::Fehler,
                        blink: false,
                    },
                    Effect::OpenWindow,
                ]
            }
            // Alles andere ist Folge einer verlorenen Sitzung — folgenlos.
            _ => Vec::new(),
        }
    }

    /// Der Abschluss nach dem letzten Fragment — reine Entscheidung über
    /// Tray, Zwischenablage und Einfügen.
    fn complete(&mut self, raw_text: String) -> Vec<Effect> {
        self.raw_text = Some(raw_text.clone());

        // Nur Stille aufgenommen: leere `.txt` je Fragment, `raw_text`
        // leer — nichts in die Zwischenablage, Meldung im Fenster
        // (`docs/ai/DOMAIN.md`, Fehlerfälle). Auch keine Politur: es gibt
        // nichts zu polieren.
        if raw_text.trim().is_empty() {
            self.state = State::Ready;
            return vec![
                Effect::SetTray {
                    state: State::Ready,
                    blink: false,
                },
                Effect::OpenWindow,
            ];
        }

        match self.mode {
            Some(DictationMode::Raw) => {
                self.state = State::Ready;
                let mut effects = vec![Effect::WriteClipboard {
                    html: raw_paragraph_html(&raw_text),
                    text: raw_text,
                }];
                if self.insert_allowed() {
                    effects.push(Effect::InsertKeystroke);
                }
                effects.push(Effect::SetTray {
                    state: State::Ready,
                    blink: false,
                });
                effects
            }
            Some(DictationMode::Polished) => {
                self.state = State::Polishing;
                vec![
                    Effect::Polish { raw_text },
                    Effect::SetTray {
                        state: State::Polishing,
                        blink: false,
                    },
                ]
            }
            // Ohne Modus kein Abschluss — die Engine ruft das nie.
            None => Vec::new(),
        }
    }

    /// Der Abschluss der Wiederaufnahme — dieselbe Lieferregel wie
    /// [`Machine::complete`] im Roh-Modus, aber **ohne Einfügen** und ohne
    /// Modus: Startfenster und Modus sind mit der alten Sitzung verloren, und
    /// beim Start einzufügen hieße, in ein Fenster zu tippen, das der Nutzer
    /// nie gewählt hat. Der Text liegt in der Zwischenablage.
    fn resume_delivery(&self, raw_text: &str) -> Vec<Effect> {
        if raw_text.trim().is_empty() {
            return vec![
                Effect::SetTray {
                    state: State::Ready,
                    blink: false,
                },
                Effect::OpenWindow,
            ];
        }
        vec![
            Effect::WriteClipboard {
                html: raw_paragraph_html(raw_text),
                text: raw_text.to_owned(),
            },
            Effect::SetTray {
                state: State::Ready,
                blink: false,
            },
        ]
    }

    /// Die Einfüge-Entscheidung des Abschlusses (rein).
    ///
    /// Regeln (alle bindend):
    ///
    /// - die **wirksame** Politik nach der Degradationsregel
    ///   ([`InsertPolicy::effective`]),
    /// - [`InsertPolicy::SameWindow`]: Start- und Abschlussfenster sind
    ///   bekannt und gleich,
    /// - [`InsertPolicy::Always`]: Einfügen immer — außer ins eigene
    ///   Fenster,
    /// - **nie ins eigene Fenster**, auch bei `always`,
    /// - ohne Fenster-Token kein Einfügen — die sichere Seite ist immer
    ///   richtig.
    ///
    /// Dies ist die **einzige** Stelle, an der [`Effect::InsertKeystroke`]
    /// entsteht: höchstens ein Einfügen pro Diktat-Abschluss, und „Prompt
    /// anwenden" (der Workbench-Weg) fügt nie ein — er läuft über die
    /// [`Store`]-Schnittstelle der Engine, nicht durch die Maschine.
    fn insert_allowed(&self) -> bool {
        match self.insert.effective(&self.capabilities) {
            InsertPolicy::Never => false,
            InsertPolicy::Always => self.foreign_window(self.stop_window),
            InsertPolicy::SameWindow => {
                self.start_window.is_some()
                    && self.start_window == self.stop_window
                    && self.foreign_window(self.stop_window)
            }
        }
    }

    /// Ist dieses Fenster bekannt und nicht das eigene?
    fn foreign_window(&self, window: Option<WindowToken>) -> bool {
        match window {
            Some(window) => self.workbench != Some(window),
            None => false,
        }
    }

    /// Ein Diktat starten: Zustand, Modus, Startfenster.
    fn start(&mut self, mode: DictationMode, foreground: Option<WindowToken>) -> Vec<Effect> {
        self.state = State::Recording;
        self.mode = Some(mode);
        self.start_window = foreground;
        self.stop_window = None;
        self.raw_text = None;
        vec![
            Effect::StartRecording { mode },
            Effect::SetTray {
                state: State::Recording,
                blink: true,
            },
        ]
    }

    /// Ein Diktat beenden: der Abschluss wartet auf das letzte Fragment
    /// ([`Event::AudioComplete`]).
    fn stop(&mut self, foreground: Option<WindowToken>) -> Vec<Effect> {
        self.state = State::Transcribing;
        self.stop_window = foreground;
        vec![
            Effect::StopRecording,
            Effect::SetTray {
                state: State::Transcribing,
                blink: false,
            },
        ]
    }
}

/// Der Rohtext als HTML: ein **einziges** `<p>`-Fragment, nur maskiert.
///
/// Der Rohtext geht bewusst **nicht** durch
/// [`deliver`](crate::deliver): er ist reiner Text, kein Markdown — jedes
/// `#` oder `*` darin wäre Fassade, und Invariante 10 verbietet jede
/// Umformatierung. Nur die HTML-Maskierung (`&`, `<`, `>`), damit der Text
/// als das ankommt, was er ist. Zeilenumbrüche bleiben, wie sie sind: auch
/// die sind Inhalt, den der Kern nicht deutet.
fn raw_paragraph_html(raw: &str) -> String {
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

/// Fragment-Transkription — der Kern ruft, die Implementierung liefert.
///
/// Vertrag: das Fragment `number` liegt als `NNN.wav` in `dir`; die
/// Implementierung transkribiert es, schreibt `NNN.txt` **vor** dem
/// Löschen der `.wav` (Invariante 2) und liefert den Text zurück. `stitched`
/// sagt, ob die Naht konditioniert ist — nur dann erwarten Pre-roll,
/// Naht-Prompt und Echo-Trim etwas.
///
/// [`SttTranscriber`] erfüllt den Vertrag über den echten
/// [`SttClient`](crate::SttClient); Tests erfüllen ihn mit einem Fake.
pub trait Transcribe {
    /// `NNN.wav` → `NNN.txt`, Text zurück.
    fn transcribe_fragment(
        &mut self,
        dir: &WorkingDir,
        number: u32,
        stitched: bool,
    ) -> Result<String>;
}

/// Die Politur: **ein** Aufruf über das ganze Rohtranskript, nie kürzen,
/// nie zerlegen.
///
/// Die Prompt-Auswahl übergibt die Engine mit — sie gehört zur Sitzung, nicht
/// zum Dienst. [`LlmPolisher`] erfüllt den Vertrag über den echten
/// [`LlmClient`](crate::LlmClient); Tests erfüllen ihn mit einem Fake.
pub trait Polish {
    /// System-Prompt, User-Prompt und Rohtext — ein Aufruf.
    fn polish(&mut self, system_prompt: &str, user_prompt: &str, raw_text: &str) -> Result<String>;
}

/// [`Transcribe`] über den echten STT-Client — der Stecker, den die Schale
/// (#14) unverändert einstöpselt.
///
/// Die Naht braucht das **Vorfragment im Speicher** (Pre-roll und
/// Echo-Trim); die `.wav` verschwindet nach dem Transkribieren, deshalb
/// wird sie hier vorab gelesen — ein zweites Lesen neben dem im Client,
/// bewusst: das Fragment liegt sowieso im Dateisystem-Cache, Einfachheit
/// vor Mikrooptimierung.
pub struct SttTranscriber {
    client: crate::stt::SttClient,
    secrets: Box<dyn crate::secrets::SecretStore>,
    previous: Option<crate::stt::FragmentContext>,
}

impl SttTranscriber {
    /// Aus Client und Schlüsselspeicher; der Speicher geht mit (der Kern
    /// liest ihn pro Aufruf, speichert nie).
    pub fn new(
        client: crate::stt::SttClient,
        secrets: Box<dyn crate::secrets::SecretStore>,
    ) -> Self {
        Self {
            client,
            secrets,
            previous: None,
        }
    }
}

impl Transcribe for SttTranscriber {
    fn transcribe_fragment(
        &mut self,
        dir: &WorkingDir,
        number: u32,
        stitched: bool,
    ) -> Result<String> {
        // Das Vorfragment für die nächste Naht: die Samples dieses
        // Fragments, im Speicher gehalten.
        let samples = crate::audio::pcm::wav_samples(&std::fs::read(dir.audio_path(number)?)?)?;
        // `Committed` trägt Schnitt-Evidenz, die der Client nicht braucht:
        // er liest über das Arbeitsverzeichnis und entscheidet allein über
        // `number` und `stitched`.
        let committed = crate::audio::fragmenter::Committed {
            number,
            path: PathBuf::new(),
            start_sample: 0,
            end_sample: 0,
            quality: None,
            forced: false,
            stitched,
            cut: None,
        };
        let previous = self.previous.clone();
        let text = self.client.transcribe_fragment(
            self.secrets.as_ref(),
            dir,
            &committed,
            previous.as_ref(),
        )?;
        self.previous = Some(crate::stt::FragmentContext {
            samples,
            text: text.clone(),
        });
        Ok(text)
    }
}

/// [`Polish`] über den echten LLM-Client — der Stecker für die Schale (#14).
pub struct LlmPolisher {
    client: crate::llm::LlmClient,
    secrets: Box<dyn crate::secrets::SecretStore>,
}

impl LlmPolisher {
    /// Aus Client und Schlüsselspeicher; die Prompts kommen je Aufruf von
    /// der Engine.
    pub fn new(
        client: crate::llm::LlmClient,
        secrets: Box<dyn crate::secrets::SecretStore>,
    ) -> Self {
        Self { client, secrets }
    }
}

impl Polish for LlmPolisher {
    fn polish(&mut self, system_prompt: &str, user_prompt: &str, raw_text: &str) -> Result<String> {
        self.client
            .polish(self.secrets.as_ref(), system_prompt, user_prompt, raw_text)
    }
}

/// Die Prompt-Auswahl für „diktieren poliert" — was die Workbench gerade
/// gewählt hat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolishPrompts {
    /// Rolle und Ausgabeformat (`System`).
    pub system: String,
    /// Die Aufgabe (`User`).
    pub user: String,
}

/// Was die Schale der Engine beim Start mitgibt.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineConfig {
    /// Die Fähigkeiten der Plattform (E2) — die Schale meldet sie beim
    /// Start, der Kern leitet daraus sein Verhalten ab.
    pub capabilities: Capabilities,
    /// Die Einstellung `insert_after_dictation` (Default
    /// [`InsertPolicy::SameWindow`]).
    pub insert_after_dictation: InsertPolicy,
    /// Das Fenster-Token der Workbench — „nie ins eigene Fenster einfügen",
    /// auch bei [`InsertPolicy::Always`].
    pub workbench_window: Option<WindowToken>,
    /// Das `audio/`-Wurzelverzeichnis des Datenverzeichnisses; das
    /// Arbeitsverzeichnis eines Diktats ist `<audio_root>/<id>/`.
    pub audio_root: PathBuf,
    /// N des FIFO aus `config.json`.
    pub fifo_limit: usize,
    /// Die aktuelle Prompt-Auswahl. [`None`] heißt: kein User-Prompt
    /// gewählt — dann verweigert die Engine „diktieren poliert" mit
    /// [`Error::PromptChoiceMissing`], statt still roh zu liefern.
    pub polish: Option<PolishPrompts>,
}

/// Der Fast Path: Zustandsmaschine, Store und Dienste in einer Hand.
///
/// Die Engine ist **synchron** (wie die Clients aus #6); die Schale ruft
/// [`Engine::handle`] aus ihrem Arbeiter-Thread und führt die
/// zurückgegebenen Effekte dort aus, wo ihre Ereignisschleife läuft. Kein
/// Hintergrundprozess wohnt im Kern.
pub struct Engine {
    machine: Machine,
    store: Store,
    transcriber: Box<dyn Transcribe>,
    polisher: Box<dyn Polish>,
    config: EngineConfig,
    current: Option<DiktatId>,
    last_error: Option<String>,
}

impl Engine {
    /// Aus Konfiguration, Datenbank und den beiden Diensten. Der Store ist
    /// geöffnet (die Schale kennt den Pfad); Transkription und Politur
    /// steckt die Schale als Trait-Objekte ein — echt ([`SttTranscriber`],
    /// [`LlmPolisher`]) oder Fake (Tests).
    pub fn new(
        config: EngineConfig,
        store: Store,
        transcriber: Box<dyn Transcribe>,
        polisher: Box<dyn Polish>,
    ) -> Self {
        let machine = Machine::new(
            config.capabilities.clone(),
            config.insert_after_dictation,
            config.workbench_window,
        );
        Self {
            machine,
            store,
            transcriber,
            polisher,
            config,
            current: None,
            last_error: None,
        }
    }

    /// Der Store-Zugang der Workbench (#7): FIFO-Liste, Reiter, Edits,
    /// Prompt-Bibliothek, „Prompt anwenden".
    ///
    /// Die Regeln des Stores gelten ungebrochen: ein Edit am Rohtext
    /// verwirft das Polierte (Invariante 6), Append bleibt bei offener
    /// Transkription ein typisierter Fehler (Invariante 5). „Prompt
    /// anwenden" setzt `polished_text` und liefert den sichtbaren Text —
    /// **Einfügen folgt nie**, es ist an den Diktat-Abschluss gebunden.
    pub fn store(&mut self) -> &mut Store {
        &mut self.store
    }

    /// Die aktuelle Prompt-Auswahl — `None` verweigert „diktieren poliert".
    pub fn set_polish(&mut self, polish: Option<PolishPrompts>) {
        self.config.polish = polish;
    }

    /// Der Fehlerhinweis des letzten Fehlschlags, für das Fenster
    /// („plus Handlungsanweisung im Fenster"). Enthält nie Diktattext — die
    /// typisierten Fehler des Kerns nennen Nummern und Ursachen, keine
    /// Inhalte. Wird bei jedem Start geleert.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Ein Ereignis — Hotkey, Fenster-Taste oder Fragment. Die Engine
    /// führt die kerninternen Effekte aus und gibt der Schale die ihren
    /// zurück.
    pub fn handle(&mut self, event: Event) -> Result<Vec<Effect>> {
        if matches!(event, Event::AudioComplete) {
            return self.complete_if_transcribing();
        }

        // Das Diktat entsteht VOR dem Zustandswechsel: scheitert die
        // Datenbank, bleibt die Maschine, wo sie war — kein Zustand ohne
        // Diktat.
        if let Some(mode) = self.starts_dictation(&event) {
            if mode == DictationMode::Polished && self.config.polish.is_none() {
                // Ohne User-Prompt-Auswahl wird der Aufruf verweigert —
                // nie still roh liefern (`docs/ai/DOMAIN.md`, „Ablauf:
                // poliert").
                return Err(Error::PromptChoiceMissing);
            }
            let diktat = self
                .store
                .begin_dictation(&self.config.audio_root, self.config.fifo_limit)?;
            self.current = Some(diktat.id);
            self.last_error = None;
        }

        let effects = self.machine.handle(event);
        self.run(effects)
    }

    /// Beim Start: offene Arbeitsverzeichnisse finden, fertig
    /// transkribieren, abschließen.
    ///
    /// `audio_dir` gesetzt heißt: die Transkription läuft noch — es gibt
    /// kein zweites Statusfeld (Invariante 1). Für jedes offene Diktat
    /// werden die restlichen `.wav` transkribiert, dann läuft derselbe
    /// Abschluss wie nach dem Ende der Aufnahme: verketten, `raw_text`
    /// schreiben, Verzeichnis entfernen, liefern. Die Naht wird **kahl**
    /// transkribiert: die Speicher-Samples des Vorfragments sind mit der
    /// Sitzung verloren, und konditioniert ist nur, was die Audioseite
    /// gemeldet hat. **Eingefügt wird nie** (siehe
    /// [`Machine::resume_delivery`]); ein scheiterndes Diktat bleibt offen
    /// für den nächsten Start.
    pub fn resume_open(&mut self) -> Result<Vec<Effect>> {
        let mut shell = Vec::new();
        for diktat in self.store.open_dictations()? {
            let resume = self.store.resume(diktat.id)?;
            let Some(directory) = resume.diktat.audio_dir.clone() else {
                continue;
            };
            let dir = WorkingDir::new(directory);

            // Abbruch zwischen dem Entfernen und `audio_dir = NULL`: der
            // committete Rohtext gilt als fertig (Invariante 3 hat ihn
            // vorher geschrieben).
            if !dir.exists() {
                let raw_text = resume
                    .assembled_text
                    .unwrap_or_else(|| resume.diktat.raw_text.clone());
                self.store.finish_transcription(diktat.id, &raw_text)?;
                shell.extend(self.machine.resume_delivery(&raw_text));
                continue;
            }

            let mut failed = false;
            for number in resume.pending_fragments {
                if let Err(error) = self.transcriber.transcribe_fragment(&dir, number, false) {
                    self.last_error = Some(error.to_string());
                    shell.extend(Self::failure_notice());
                    failed = true;
                    break;
                }
            }
            if failed {
                continue;
            }

            let raw_text = dir.assemble()?;
            self.store.finish_transcription(diktat.id, &raw_text)?;
            shell.extend(self.machine.resume_delivery(&raw_text));
        }
        Ok(shell)
    }

    /// Startet dieses Ereignis ein Diktat — und wenn ja, in welchem Modus?
    ///
    /// Muss mit [`Machine::handle`] übereinstimmen: die Zustände hier sind
    /// die Startzustände der Maschine.
    fn starts_dictation(&self, event: &Event) -> Option<DictationMode> {
        let mode = match event {
            Event::DictateRaw { .. } => DictationMode::Raw,
            Event::DictatePolished { .. } => DictationMode::Polished,
            _ => return None,
        };
        match self.machine.state {
            State::Idle | State::Ready | State::Polished | State::Fehler => Some(mode),
            _ => None,
        }
    }

    /// [`Event::AudioComplete`]: offene Fragmente abfüllen (Fragment-Schleife),
    /// dann verketten, committen, abschließen.
    fn complete_if_transcribing(&mut self) -> Result<Vec<Effect>> {
        if self.machine.state != State::Transcribing {
            return Ok(Vec::new());
        }
        let Some(id) = self.current else {
            return Ok(Vec::new());
        };
        let dir = self.working_dir(id)?;

        // Was jetzt noch offen ist, hat kein Ereignis mehr: die Naht wird
        // kahl transkribiert (kein False Conditioning ohne Evidenz).
        for number in dir.pending()? {
            if let Err(error) = self.transcriber.transcribe_fragment(&dir, number, false) {
                self.last_error = Some(error.to_string());
                return Ok(self.machine.signal(Signal::TranscribeFailed));
            }
        }

        let raw_text = dir.assemble()?;
        // Invarianten 3 und 6: erst der Text, dann das Audio — und jede
        // Änderung am Rohtext verwirft das Polierte.
        self.store.finish_transcription(id, &raw_text)?;
        let effects = self.machine.signal(Signal::AllFragmentsDone { raw_text });
        self.run(effects)
    }

    /// Die Effekte der Maschine ausführen: die kerninternen hier, die der
    /// Schale zurückgeben. Rückmeldungen (Signale) erzeugen neue Effekte —
    /// die Schleife fährt sie ab, bis nichts mehr offen ist.
    fn run(&mut self, effects: Vec<Effect>) -> Result<Vec<Effect>> {
        let mut shell = Vec::new();
        let mut queue = effects;
        while !queue.is_empty() {
            let batch = std::mem::take(&mut queue);
            for effect in batch {
                match effect {
                    Effect::TranscribeFragment { number, stitched } => {
                        if let Some(id) = self.current {
                            let dir = self.working_dir(id)?;
                            if let Err(error) =
                                self.transcriber.transcribe_fragment(&dir, number, stitched)
                            {
                                self.last_error = Some(error.to_string());
                                queue.extend(self.machine.signal(Signal::TranscribeFailed));
                            }
                        }
                    }
                    Effect::Polish { raw_text } => {
                        queue.extend(self.polish_now(&raw_text)?);
                    }
                    other => shell.push(other),
                }
            }
        }
        Ok(shell)
    }

    /// Die Politur ausführen — ein Aufruf, dann validieren, dann den Slot
    /// setzen (Invarianten 7 und 8), dann der Maschine melden.
    ///
    /// Ist das polierte Transkript **nicht lieferbar** (etwa eine Tabelle —
    /// [`DeliveryError`](crate::DeliveryError)), ist das derselbe Rückfall
    /// wie eine gescheiterte Politur: der Text belegt den Slot nicht, der
    /// Rohtext geht in die Zwischenablage, nichts wird weggeschmissen.
    fn polish_now(&mut self, raw_text: &str) -> Result<Vec<Effect>> {
        let Some(polish) = self.config.polish.clone() else {
            return Ok(self.machine.signal(Signal::PolishFailed));
        };
        match self.polisher.polish(&polish.system, &polish.user, raw_text) {
            Ok(polished) => {
                if polished.trim().is_empty() {
                    // Eine leere Politur wäre eine Kürzung des Transkripts
                    // — dieselbe Regel wie `LlmEmpty`: Rückfall.
                    return Ok(self.machine.signal(Signal::PolishFailed));
                }
                match crate::delivery::deliver(&polished) {
                    Ok(delivery) => {
                        if let Some(id) = self.current {
                            self.store.set_polished(id, &polished)?;
                        }
                        Ok(self.machine.signal(Signal::PolishDone {
                            html: delivery.html,
                            text: delivery.text,
                        }))
                    }
                    Err(error) => {
                        self.last_error = Some(error.to_string());
                        Ok(self.machine.signal(Signal::PolishFailed))
                    }
                }
            }
            Err(error) => {
                self.last_error = Some(error.to_string());
                Ok(self.machine.signal(Signal::PolishFailed))
            }
        }
    }

    /// Das Arbeitsverzeichnis des laufenden Diktats.
    fn working_dir(&self, id: DiktatId) -> Result<WorkingDir> {
        let diktat = self.store.get(id)?;
        diktat
            .audio_dir
            .map(WorkingDir::new)
            .ok_or(Error::TranscriptionClosed { id })
    }

    /// Der Fehlerhinweis bei gescheiterter Wiederaufnahme: Tray `FEHLER`
    /// und Fenster — das Diktat bleibt offen für den nächsten Start.
    fn failure_notice() -> Vec<Effect> {
        vec![
            Effect::SetTray {
                state: State::Fehler,
                blink: false,
            },
            Effect::OpenWindow,
        ]
    }
}
