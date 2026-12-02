//! Die Linux-Plattformschale (#14): GNOME/Wayland zuerst, X11 als
//! Rückfallkanal — die erste Zeile echten Plattformcodes in diesem Repo.
//!
//! Die Schale ist **Effekt-Ausführer und Event-Quelle**; alle Entscheidungen
//! trifft die `Engine` im Kern (`crates/core/src/engine.rs`). Hier steht der
//! Lebenslauf: Argumente, Fähigkeitserkennung, Konfiguration,
//! Selbstregistrierung (E7), dann die Tauri-App mit verstecktem Fenster und
//! Single-Instance. Die Plattformbausteine (Zwischenablage, Tray, Hotkeys,
//! Audio) und der Engine-Arbeiter kommen in den Folgeschritten derselben
//! Welle.
//!
//! `--dry-run` erkennt die Umgebung, meldet den Fähigkeitssatz auf stdout und
//! beendet sich — ohne Portal-Bindung, ohne Tray, ohne Fenster.

mod app_id;
mod config;
mod environment;
mod register;

use std::path::PathBuf;

use diktatwerkstatt_core::Capabilities;
use tauri::{Manager, WebviewUrl};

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

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let Some(home) = home_dir() else {
        eprintln!("Ohne $HOME laeuft die Diktatwerkstatt nicht.");
        std::process::exit(1);
    };

    // Faehigkeitserkennung beim Start — loggen ohne Textinhalte (E2).
    let probes = environment::probe();
    let audio_host = environment::default_input_device_name();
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
    match config::load_or_create(&home) {
        Ok(config) => log::info!(
            "Konfiguration geladen (FIFO {}, Einfuegen {:?}, STT {}, LLM {})",
            config.fifo_limit,
            config.insert_after_dictation,
            config.stt.base_url,
            config.llm.base_url
        ),
        Err(error) => log::warn!("{error}"),
    }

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

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // Zweiter Start: die laufende Instanz hervorholen (Single-Instance
            // ist der Weg — der zweite Prozess beendet sich selbst).
            if let Some(window) = app.get_webview_window("workbench") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            // Das Fenster existiert, startet versteckt — kein
            // Taskleisten-Eintrag; der Effekt OpenWindow zeigt es, sobald
            // der Engine-Arbeiter der Folgeschritte ihn emittiert.
            tauri::WebviewWindowBuilder::new(
                app,
                "workbench",
                WebviewUrl::App("index.html".into()),
            )
            .title(app_id::APP_NAME)
            .visible(false)
            .build()?;
            log::info!("Fenster bereit (versteckt), App-ID {}", app_id::APP_ID);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("die Tauri-Schale laesst sich nicht starten");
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
