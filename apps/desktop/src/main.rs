//! Die Linux-Plattformschale (#14): GNOME/Wayland zuerst, X11 als
//! Rückfallkanal — die erste Zeile echten Plattformcodes in diesem Repo.
//!
//! Die Schale ist **Effekt-Ausführer und Event-Quelle**; alle Entscheidungen
//! trifft die `Engine` im Kern (`crates/core/src/engine.rs`). Hier steht der
//! Lebenslauf: Argumente, Fähigkeitserkennung, Konfiguration,
//! Selbstregistrierung (E7), dann die Tauri-App mit verstecktem Fenster,
//! Single-Instance, Tray — und die Hotkey-Quellen je Session-Art, die ihre
//! Ereignisse an den Arbeiter-Thread ([`runtime`]) melden.
//!
//! `--dry-run` erkennt die Umgebung, meldet den Fähigkeitssatz auf stdout und
//! beendet sich — ohne Portal-Bindung, ohne Tray, ohne Fenster.

mod app_id;
mod audio;
mod clipboard;
mod config;
mod environment;
mod hotkeys;
mod ipc;
mod register;
mod runtime;
mod secrets;
mod tray;
mod workbench;

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, mpsc};

use diktatwerkstatt_core::{Capabilities, SecretStore};
use tauri::WebviewUrl;

use crate::app_id::TECH_NAME;
use crate::secrets::KeyringSecretStore;

use crate::hotkeys::portal::{self, ID_PAUSE, ID_POLIERT, ID_ROH, ShortcutSpec};
use crate::hotkeys::x11::X11Hotkeys;
use crate::hotkeys::{ShellEvent, workbench_token};
use crate::runtime::Startup;

/// Die eigene Fenster-ID (X11) — der Faden liest sie beim Hotkey-Druck,
/// das Fenster schreibt sie beim Zeigen (Sentinel: „nie ins eigene Fenster",
/// E3). Unter Wayland bleibt sie 0 (kein Vordergrundfenster, E4).
pub struct OwnXid(pub Arc<AtomicU64>);

/// Das Basisverzeichnis des Nutzers (`$HOME`); ohne `HOME` läuft die App
/// nicht — es gibt nichts, was sie sinnvoll täte.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Das Datenverzeichnis nach DOMAIN-Konvention:
/// `~/.local/share/diktatwerkstatt/` — DB und Arbeitsverzeichnisse.
fn data_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".local/share/diktatwerkstatt"))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--dry-run") {
        let probes = environment::probe();
        let audio_host = environment::default_input_device_name();
        let capabilities = environment::capabilities(&probes, &audio_host);
        println!("{}", environment::dry_run_report(&probes, &capabilities));
        return;
    }

    // Der API-Schluessel gehoert in den Secret Service — nie in eine Datei,
    // nie als Argument (die Shell-History gehoert niemandem). Aufruf:
    // `printf '%s' 'sk-…' | diktatwerkstatt --set-key`.
    if args.iter().any(|arg| arg == "--set-key") {
        let mut value = String::new();
        if let Err(error) = std::io::stdin().read_line(&mut value) {
            eprintln!("FEHLER: Standardeingabe nicht lesbar: {error}");
            std::process::exit(1);
        }
        match set_api_key(&KeyringSecretStore, &value) {
            Ok(meldung) => println!("{meldung}"),
            Err(meldung) => {
                eprintln!("FEHLER: {meldung}");
                std::process::exit(1);
            }
        }
        return;
    }

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let Some(home) = home_dir() else {
        eprintln!("Ohne $HOME laeuft die Diktatwerkstatt nicht.");
        std::process::exit(1);
    };

    // Faehigkeitserkennung beim Start — loggen ohne Textinhalte (E2).
    let probes = environment::probe();
    let audio_host = environment::default_input_device_name();
    let session = probes.session;
    let capabilities = environment::capabilities(&probes, &audio_host);
    log::info!("Faehigkeitssatz der Sitzung: {}", summarize(&capabilities));
    match probes.sni_host {
        Some(true) => log::info!("SNI-Host vorhanden — das Tray-Symbol duerfte sichtbar sein"),
        Some(false) => log::warn!(
            "Kein SNI-Host registriert — GNOME 50 zeigt SNI-Symbole nur mit \
             AppIndicator-Erweiterung; das Fenster ist die Zustandsanzeige"
        ),
        None => log::warn!("Kein Session-Bus — Tray-Zustand unklar"),
    }

    // Konfiguration: anlegen mit Defaults, wenn sie fehlt (Fehler: Defaults,
    // Datei unangetastet).
    let config = match config::load_or_create(&home) {
        Ok(config) => {
            log::info!(
                "Konfiguration geladen (FIFO {}, Einfuegen {:?}, STT {}, LLM {})",
                config.fifo_limit,
                config.insert_after_dictation,
                config.stt.base_url,
                config.llm.base_url
            );
            config
        }
        Err(error) => {
            log::warn!("{error}");
            config::Config::default()
        }
    };

    // Selbstregistrierung (E7): Desktop-Datei + Icon beim Start, Autostart
    // bei JEDEM Start mit aktuellem Pfad. Vorher die App-ID pruefen (E8) —
    // Dateiname und Portal-Name haengen zeichengenau an ihr.
    if !app_id::app_id_is_valid(app_id::APP_ID) {
        log::error!(
            "App-ID {} verletzt die E8-Regeln — kein Start",
            app_id::APP_ID
        );
        std::process::exit(1);
    }
    match register::executable_path().and_then(|exec| register::self_register(&home, &exec)) {
        Ok(()) => log::info!("Selbstregistrierung: .desktop, Icon und Autostart geschrieben"),
        Err(error) => log::warn!("Selbstregistrierung fehlgeschlagen: {error}"),
    }

    // Datenverzeichnis nach DOMAIN-Konvention.
    let Some(data) = data_dir() else {
        eprintln!("Ohne $HOME kein Datenverzeichnis.");
        std::process::exit(1);
    };
    if let Err(error) = std::fs::create_dir_all(&data) {
        log::warn!("Datenverzeichnis {data:?} nicht anlegbar: {error}");
    }

    if capabilities.secret_storage {
        log::info!("Secret Service vorhanden — API-Schluessel liegen dort (nie in Dateien)");
    } else {
        log::warn!(
            "Kein Secret Service gefunden — ohne abgelegten API-Schluessel keine Transkription"
        );
    }

    // Der Ereignis-Kanal: Hotkey-Quellen und Aufnahme senden, der
    // Arbeiter-Thread empfaengt.
    let (events, inbox) = mpsc::channel::<ShellEvent>();
    let own_xid = Arc::new(AtomicU64::new(0));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // Zweiter Start: die laufende Instanz hervorholen (Single-Instance
            // ist der Weg — der zweite Prozess beendet sich selbst).
            tray::show_workbench(app);
        }))
        .invoke_handler(tauri::generate_handler![
            ipc::start_daten,
            ipc::lese_diktat,
            ipc::korrigiere_rohtext,
            ipc::setze_poliert,
            ipc::verlasse_ansicht,
            ipc::kopiere_ansicht,
            ipc::neues_diktat,
            ipc::anhaengen,
            ipc::prompt_anwenden,
            ipc::prompt_anlegen,
            ipc::prompt_aendern,
            ipc::prompt_loeschen,
            ipc::auswahl_setzen,
        ])
        .manage(tray::TrayState::empty())
        .manage(OwnXid(own_xid.clone()))
        .manage(ipc::UiKanal(events.clone()))
        .setup(move |app| {
            let handle = app.handle().clone();

            // Das Fenster existiert, startet versteckt — kein
            // Taskleisten-Eintrag; Effekt OpenWindow zeigt es. Das Frontend
            // lädt seinen Stand beim App-Start und hält ihn über Ereignisse
            // aktuell (das Fenster ist dann beim Öffnen sofort fertig).
            let window = tauri::WebviewWindowBuilder::new(
                app,
                "workbench",
                WebviewUrl::App("index.html".into()),
            )
            .title(app_id::APP_NAME)
            .visible(false)
            .build()?;

            // Fensterschließen ist ein **Liefer-Auslöser** („wer bearbeitet,
            // liefert", DECISIONS 2026-12-02) — und die Workbench versteckt
            // sich, statt zu sterben: die App ist eine Tray-App, „Beenden"
            // wohnt im Tray-Menü. Das Frontend entscheidet über die
            // Lieferung (nur es kennt den Bearbeitungsstand) und versteckt
            // sich dann selbst.
            {
                let handle_fuer_schliessen = handle.clone();
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        use tauri::Emitter;
                        if let Err(error) =
                            handle_fuer_schliessen.emit_to("workbench", "workbench:schliessen", ())
                        {
                            log::error!("Schliessen-Ereignis nicht sendbar: {error}");
                        }
                    }
                });
            }

            tray::build(&handle)?;
            log::info!(
                "Fenster bereit (versteckt), Tray steht, App-ID {}",
                app_id::APP_ID
            );

            // Die Hotkey-Quellen je Session-Art. Bindungsfehler werden
            // GEMELDET (typisierter Fehler mit Handlungsanweisung) und
            // laufen als HotkeysFailed in den Arbeiter-Thread — kein
            // Stillsagen, Work-Order.
            match session {
                environment::SessionKind::Wayland => {
                    portal::start(portal_specs(&config), events.clone());
                }
                environment::SessionKind::X11 => {
                    let combinations = [
                        (
                            hotkeys::Hotkey::DictateRaw,
                            config.hotkeys.diktieren_roh.as_str(),
                        ),
                        (
                            hotkeys::Hotkey::DictatePolished,
                            config.hotkeys.diktieren_poliert.as_str(),
                        ),
                        (
                            hotkeys::Hotkey::TogglePause,
                            config.hotkeys.pausieren_fortsetzen.as_str(),
                        ),
                    ];
                    match X11Hotkeys::bind(&combinations, own_xid.clone()) {
                        Ok(hotkeys) => hotkeys.spawn(events.clone()),
                        Err(error) => {
                            log::error!("X11-Hotkeys: {error}");
                            let _ = events.send(ShellEvent::HotkeysFailed(error.to_string()));
                        }
                    }
                }
                environment::SessionKind::Tty => {
                    log::warn!(
                        "Keine grafische Sitzung — keine Hotkeys; die App bleibt ohne Diktatweg"
                    );
                }
            }

            // Der Arbeiter-Thread: Kern, Effekte, Audio, Wiederaufnahme.
            let startup = Startup {
                capabilities: capabilities.clone(),
                session,
                config,
                data_dir: data,
                events: events.clone(),
            };
            runtime::spawn(handle.clone(), startup, inbox);

            // Unter X11 duerfte der Sentinel der Engine known sein, bevor je
            // ein Hotkey drueckt: das Fenster existiert (versteckt); das
            // eigene Fenster kann aber erst Vordergrund sein, nachdem es
            // gezeigt wurde — dann schreibt show_workbench die ID.
            log::debug!(
                "Workbench-Sentinel unter X11: {:?}",
                (session == environment::SessionKind::X11).then(workbench_token)
            );
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("die Tauri-Schale laesst sich nicht starten");
}

/// Die drei Portal-Shortcuts aus den Vorschlaegen der Konfiguration —
/// akzeptiert wird, was der Nutzer im Dialog waehlt (gemeldet wird die
/// tatsaechliche Bindung, siehe `hotkeys/portal.rs`). Die Portal-ID alone
/// traegt die Aktion (`run` mappt ID → Hotkey).
fn portal_specs(config: &config::Config) -> Vec<ShortcutSpec> {
    vec![
        ShortcutSpec {
            id: ID_ROH,
            description: "Diktieren roh",
            trigger: config.hotkeys.diktieren_roh.clone(),
        },
        ShortcutSpec {
            id: ID_POLIERT,
            description: "Diktieren poliert",
            trigger: config.hotkeys.diktieren_poliert.clone(),
        },
        ShortcutSpec {
            id: ID_PAUSE,
            description: "Pausieren/Fortsetzen",
            trigger: config.hotkeys.pausieren_fortsetzen.clone(),
        },
    ]
}

/// Der Fähigkeitssatz in einer Zeile — fürs Log, ohne Textinhalte.
fn summarize(capabilities: &Capabilities) -> String {
    use diktatwerkstatt_core::{InsertKeystroke, TraySupport};
    format!(
        "global_hotkey {}, foreground_window {}, insert_keystroke {}, tray {}, \
         secret_storage {}, audio_host {}",
        capabilities.global_hotkey,
        capabilities.foreground_window,
        matches!(capabilities.insert_keystroke, InsertKeystroke::Yes),
        matches!(capabilities.tray, TraySupport::Basic),
        capabilities.secret_storage,
        capabilities.audio_host
    )
}

/// Legt den API-Schluessel aus einer stdin-Zeile im Secret Service ab.
///
/// Der Wert wird getrimmt (stdin- Umbruch weg); ein leerer Schluessel ist ein
/// Fehler mit Handlungsanweisung — kein Panic, kein leeres Geheimnis im
/// Speicher. Der Name ist der technische Name (`TECH_NAME`), Dienst und
/// Konto setzt [`KeyringSecretStore`].
fn set_api_key(store: &dyn SecretStore, value: &str) -> std::result::Result<String, String> {
    let key = value.trim();
    if key.is_empty() {
        return Err(
            "Der Schluessel ist leer. Aufruf: printf '%s' 'sk-…' | diktatwerkstatt --set-key"
                .to_owned(),
        );
    }
    store
        .set(TECH_NAME, key)
        .map_err(|error| error.to_string())?;
    Ok(
        "API-Schluessel liegt im Secret Service (Dienst diktatwerkstatt, \
        Konto: dein Nutzername). Weitere Schluessel sind nicht noetig — \
        STT und LLM lesen denselben."
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ein Fake-Speicher — der echte Secret Service gehoert nicht in
    /// `cargo test`.
    struct FakeStore(std::cell::RefCell<Option<String>>);

    impl SecretStore for FakeStore {
        fn get(&self, name: &str) -> diktatwerkstatt_core::Result<String> {
            self.0
                .borrow()
                .clone()
                .filter(|_| name == TECH_NAME)
                .ok_or_else(|| diktatwerkstatt_core::Error::secret_missing(name))
        }
        fn set(&self, name: &str, value: &str) -> diktatwerkstatt_core::Result<()> {
            *self.0.borrow_mut() = Some(value.to_owned());
            assert_eq!(name, TECH_NAME);
            Ok(())
        }
    }

    #[test]
    fn leerer_schluessel_ist_fehler_mit_handlungsanweisung() {
        let store = FakeStore(std::cell::RefCell::new(None));
        let meldung = set_api_key(&store, "  \n").unwrap_err();
        assert!(meldung.contains("--set-key"), "Anleitung fehlt: {meldung}");
        assert!(store.0.borrow().is_none(), "leerer Schluessel gespeichert");
    }

    #[test]
    fn schluessel_wird_getrimmt_gespeichert() {
        let store = FakeStore(std::cell::RefCell::new(None));
        set_api_key(&store, "sk-beispiel-123\n").expect("gueltiger Schluessel");
        assert_eq!(store.0.borrow().as_deref(), Some("sk-beispiel-123"));
    }
}
