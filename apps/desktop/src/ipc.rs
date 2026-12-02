//! Die IPC-Schicht (#7): Tauri-Commands, die **nichts** entscheiden — sie
//! marshallen Argumente, lesen höchstens die Zwischenablage (GTK, auf dem
//! Haupt-Thread) und tragen den Befehl zum Arbeiter-Thread. Jede Antwort
//! kommt von dort (`workbench::fuehre_aus`); die Logik bleibt hardwarefrei
//! testbar, weil hier nichts von ihr wohnt.
//!
//! Das Frontend ruft die Namen dieses Moduls über `window.__TAURI__.core`
//! auf (`withGlobalTauri`); die Commands stehen in der Capability-Datei
//! und im `AppManifest` von `build.rs` — Tauris ACL verlangt beides.

use diktatwerkstatt_core::View;
use tauri::{AppHandle, Manager};

use crate::hotkeys::ShellEvent;
use crate::workbench::{Antwort, Meldung, UiCommand, UiErgebnis, code};

/// Der Kanal zum Arbeiter-Thread — in `main` verwaltet; jede Command klont
/// sich ihren Sender (std-mpsc-Sender sind Multi-Producer).
pub struct UiKanal(pub std::sync::mpsc::Sender<ShellEvent>);

/// Trägt einen Befehl zum Arbeiter-Thread und wartet auf die Antwort —
/// wartend außerhalb der GTK-Hauptschleife (`spawn_blocking`), damit
/// „Prompt anwenden" (Sekunden, Netz) niemanden blockiert.
async fn frage(app: &AppHandle, command: UiCommand) -> Result<Antwort, Meldung> {
    let (tx, rx) = std::sync::mpsc::channel::<UiErgebnis>();
    let kanal = app.state::<UiKanal>().0.clone();
    kanal
        .send(ShellEvent::Ui(command, tx))
        .map_err(|_| arbeiter_weg())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(|_| arbeiter_weg())?
        .map_err(|_| arbeiter_weg())?
}

fn arbeiter_weg() -> Meldung {
    Meldung {
        code: code::APP.to_owned(),
        text: "Der Arbeiter-Thread ist nicht erreichbar — bitte die App neu \
               starten."
            .to_owned(),
    }
}

/// `roh`/`poliert` (das Wort des Frontends) → [`View`].
fn ansicht_aus(wort: &str) -> Result<View, Meldung> {
    match wort {
        "roh" => Ok(View::Raw),
        "poliert" => Ok(View::Polished),
        anderes => Err(Meldung {
            code: code::ARGUMENT.to_owned(),
            text: format!("Unbekannte Ansicht {anderes:?} — roh oder poliert."),
        }),
    }
}

/// Liest den Reintext aus dem GTK-Clipboard — Callback-basiert auf dem
/// Haupt-Thread (kein verschachteltes Warten in der GTK-Schleife), die
/// Command wartet außerhalb.
async fn lies_zwischenablage(app: &AppHandle) -> Result<String, Meldung> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
        let marschall = handle.run_on_main_thread(move || {
            let clipboard =
                gtk::gdk::Display::default().and_then(|display| gtk::Clipboard::default(&display));
            match clipboard {
                Some(clipboard) => {
                    clipboard.request_text(move |_clipboard, text| {
                        let _ = tx.send(text.map(|text| text.to_owned()));
                    });
                }
                None => {
                    let _ = tx.send(None);
                }
            }
        });
        if marschall.is_err() {
            return Err(arbeiter_weg());
        }
        match rx.recv() {
            Ok(Some(text)) if !text.trim().is_empty() => Ok(text),
            Ok(_) => Err(Meldung {
                code: code::ZWISCHENABLAGE_LEER.to_owned(),
                text: "Die Zwischenablage enthält keinen Text.".to_owned(),
            }),
            Err(_) => Err(arbeiter_weg()),
        }
    })
    .await
    .map_err(|_| arbeiter_weg())?
}

/// Anfangsbestand: FIFO, Prompt-Bibliothek, Auswahl, Zustand — das Fenster
/// lädt ihn beim App-Start (es ist ja immer da, nur verborgen) und zeigt
/// ihn beim Öffnen unverzüglich.
#[tauri::command]
pub async fn start_daten(app: AppHandle) -> Result<Antwort, Meldung> {
    frage(&app, UiCommand::Start).await
}

/// Ein Diktat in beide Reiter laden (Klick in der FIFO-Liste).
#[tauri::command]
pub async fn lese_diktat(app: AppHandle, id: i64) -> Result<Antwort, Meldung> {
    frage(&app, UiCommand::Diktat { id }).await
}

/// Korrektur im rohen Reiter speichern (`correct_raw`).
#[tauri::command]
pub async fn korrigiere_rohtext(app: AppHandle, id: i64, text: String) -> Result<Antwort, Meldung> {
    frage(&app, UiCommand::KorrigiereRohtext { id, text }).await
}

/// Edit im polierten Reiter speichern (`set_polished`).
#[tauri::command]
pub async fn setze_poliert(app: AppHandle, id: i64, text: String) -> Result<Antwort, Meldung> {
    frage(&app, UiCommand::SetzePoliert { id, text }).await
}

/// Eine bearbeitete Ansicht verlassen (Reiterwechsel, Diktatwechsel,
/// Fensterschließen): speichern und bedingungslos liefern — kein Einfügen.
#[tauri::command]
pub async fn verlasse_ansicht(
    app: AppHandle,
    id: i64,
    ansicht: String,
    text: String,
) -> Result<Antwort, Meldung> {
    frage(
        &app,
        UiCommand::VerlasseAnsicht {
            id,
            ansicht: ansicht_aus(&ansicht)?,
            text,
        },
    )
    .await
}

/// Knopf „In die Zwischenablage": den sichtbaren Reiter jederzeit liefern.
#[tauri::command]
pub async fn kopiere_ansicht(
    app: AppHandle,
    id: i64,
    ansicht: String,
    text: String,
) -> Result<Antwort, Meldung> {
    frage(
        &app,
        UiCommand::KopiereAnsicht {
            id,
            ansicht: ansicht_aus(&ansicht)?,
            text,
        },
    )
    .await
}

/// „Neues Diktat aus der Zwischenablage" — der Reintext kommt aus dem
/// GTK-Clipboard, der Weg für lange Protokolle (DECISIONS 2026-11-16).
#[tauri::command]
pub async fn neues_diktat(app: AppHandle) -> Result<Antwort, Meldung> {
    let text = lies_zwischenablage(&app).await?;
    frage(&app, UiCommand::NeuesDiktat { text }).await
}

/// „Anhängen": Text aus der Zwischenablage an ein Diktat hängen.
#[tauri::command]
pub async fn anhaengen(app: AppHandle, id: i64) -> Result<Antwort, Meldung> {
    let text = lies_zwischenablage(&app).await?;
    frage(&app, UiCommand::Anhaengen { id, text }).await
}

/// „Prompt anwenden": politieren, Slot setzen, liefern — fügt nie ein.
#[tauri::command]
pub async fn prompt_anwenden(app: AppHandle, id: i64) -> Result<Antwort, Meldung> {
    frage(&app, UiCommand::PromptAnwenden { id }).await
}

/// Prompt anlegen.
#[tauri::command]
pub async fn prompt_anlegen(
    app: AppHandle,
    alias: String,
    ist_system: bool,
    text: String,
) -> Result<Antwort, Meldung> {
    frage(
        &app,
        UiCommand::PromptAnlegen {
            alias,
            ist_system,
            text,
        },
    )
    .await
}

/// Prompt ändern (Alias, Art, Text).
#[tauri::command]
pub async fn prompt_aendern(
    app: AppHandle,
    id: i64,
    alias: String,
    ist_system: bool,
    text: String,
) -> Result<Antwort, Meldung> {
    frage(
        &app,
        UiCommand::PromptAendern {
            id,
            alias,
            ist_system,
            text,
        },
    )
    .await
}

/// Prompt löschen — eine Auswahl, die ihn hält, wird aufgeräumt.
#[tauri::command]
pub async fn prompt_loeschen(app: AppHandle, id: i64) -> Result<Antwort, Meldung> {
    frage(&app, UiCommand::PromptLoeschen { id }).await
}

/// Prompt-Auswahl setzen — geht per `Engine::set_polish` an die Engine;
/// ohne User-Prompt verweigert „diktieren poliert" ehrlich.
#[tauri::command]
pub async fn auswahl_setzen(
    app: AppHandle,
    system: Option<i64>,
    user: Option<i64>,
) -> Result<Antwort, Meldung> {
    frage(&app, UiCommand::AuswahlSetzen { system, user }).await
}
