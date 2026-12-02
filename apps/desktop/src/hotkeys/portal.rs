//! Die Wayland-Hotkeys über `org.freedesktop.portal.GlobalShortcuts`
//! (GNOME ≥ 48, KDE) — mit allen gemessenen Pflichten (PITFALLS):
//!
//! - **vor** `CreateSession` `org.freedesktop.host.portal.Registry.Register`
//!   (Nicht-Flatpak-Pflicht, E7) — und zwar auf **derselben** Verbindung:
//!   Register auf einer anderen Verbindung ersetzt den App-Scope nicht
//!   (gemessen: „Connection already associated with an application ID").
//! - Das Portal leitet die App-ID **aus dem Prozess** ab, nicht aus den
//!   Optionen: nötig sind eine installierte `.desktop`-Datei (schreibt
//!   `register.rs` beim Start) und ein cgroup-Scope `app-<id>@…`. Ein aus
//!   SSH gestarteter Prozess passiert das Gate **nie** — der Fehler nennt
//!   den Ausweg.
//! - Die Tastenkombinationen wählt der Nutzer im Erst-Einwilligungs-Dialog;
//!   wir liefern nur **Vorschläge** und akzeptieren die Bindung, die
//!   tatsächlich zurückkommt (die echten Trigger werden geloggt).
//!
//! Unter Wayland gibt es kein Vordergrundfenster: jedes Hotkey-Ereignis
//! trägt `foreground: None` (E4), die Degradation macht der Kern.
//!
//! Ein Live-Test aus der Agent-Shell ist unmöglich und gehört in die
//! Nutzertest-Anleitung.

use std::sync::mpsc;

use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
use ashpd::{AppID, register_host_app_with_connection};

use crate::app_id::APP_ID;
use crate::hotkeys::{Hotkey, ShellEvent};

/// Die drei Portal-IDs (Work-Order #14, zeichengenau).
pub const ID_ROH: &str = "diktieren-roh";
pub const ID_POLIERT: &str = "diktieren-poliert";
pub const ID_PAUSE: &str = "pausieren-fortsetzen";

/// Ein Shortcut-Vorschlag: Portal-ID, Beschreibung, bevorzugter Trigger.
/// Die Aktion traegt die Portal-ID allein — `run` mappt ID → Hotkey.
#[derive(Debug, Clone)]
pub struct ShortcutSpec {
    /// Die Portal-ID des Shortcuts.
    pub id: &'static str,
    /// Menschenlesbare Beschreibung für den Einwilligungs-Dialog.
    pub description: &'static str,
    /// Vorschlag (GTK-Syntax, z. B. `"<Ctrl><Alt>D"`); der Nutzer entscheidet.
    pub trigger: String,
}

/// Die Fehler des Portal-Wegs — typisiert, mit Handlungsanweisung, kein
/// Stillsagen.
#[derive(Debug, thiserror::Error)]
pub enum PortalError {
    /// Kein Session-Bus bzw. kein Portal.
    #[error(
        "kein D-Bus/Portal erreichbar ({message}). Handlungsanweisung: Die App \
         muss in der echten grafischen Sitzung laufen — aus einer SSH-Sitzung \
         passiert der Prozess das Portal-Gate nie (gemessen, PITFALLS)."
    )]
    Bus { message: String },
    /// `Registry.Register` abgelehnt.
    #[error(
        "Registry.Register fuer {app_id} abgelehnt ({message}). Handlungsanweisung: \
         Die App-ID muss durch eine installierte .desktop-Datei gedeckt sein \
         (~/.local/share/applications/{app_id}.desktop — die App schreibt sie \
         bei jedem Start) und der Prozess im App-Scope laufen: aus der Sitzung \
         starten oder per `systemd-run --user --unit=app-{app_id}@test`."
    )]
    Register { app_id: String, message: String },
    /// `CreateSession` abgelehnt — das Gate (App-ID nicht gedeckt).
    #[error(
        "GlobalShortcuts-CreateSession abgelehnt ({message}). Handlungsanweisung: \
         Das Portal verlangt eine gedeckte App-ID — .desktop-Datei und App-Scope \
         wie in der Meldung zu Registry.Register. GNOME 45-47 liefern ueberhaupt \
         kein GlobalShortcuts-Backend; dann bleibt Tray und Fenster."
    )]
    Session { message: String },
    /// `BindShortcuts` abgelehnt oder der Nutzer hat abgebrochen.
    #[error(
        "BindShortcuts gescheitert ({message}). Handlungsanweisung: Im \
         Einwilligungs-Dialog drei Kombinationen waehlen und bestaeftigen — \
         ohne Bindung bleiben Tray-Menue und Fenster."
    )]
    Bind { message: String },
}

/// Startet den Portal-Weg als Aufgabe auf der Tauri-Laufzeit. Scheitert die
/// Bindung, geht eine [`ShellEvent::HotkeysFailed`] mit Handlungsanweisung
/// an den Arbeiter-Thread — kein Stillsagen.
pub fn start(specs: Vec<ShortcutSpec>, events: mpsc::Sender<ShellEvent>) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = run(&specs, &events).await {
            log::error!("GlobalShortcuts-Portal: {error}");
            let _ = events.send(ShellEvent::HotkeysFailed(error.to_string()));
        }
    });
}

async fn run(specs: &[ShortcutSpec], events: &mpsc::Sender<ShellEvent>) -> Result<(), PortalError> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|error| PortalError::Bus {
            message: error.to_string(),
        })?;

    // E7 (b): Registry.Register VOR CreateSession, auf derselben Verbindung.
    // (ashpd uebernimmt das Nicht-Flatpak-Nein selbst: in einer Sandbox ist
    // Register kein No-op mehr noetig.)
    let app_id: AppID = APP_ID.parse().map_err(|error| PortalError::Register {
        app_id: APP_ID.to_owned(),
        message: format!("App-ID ungueltig: {error}"),
    })?;
    register_host_app_with_connection(connection.clone(), app_id)
        .await
        .map_err(|error| PortalError::Register {
            app_id: APP_ID.to_owned(),
            message: error.to_string(),
        })?;

    let portal = GlobalShortcuts::with_connection(connection)
        .await
        .map_err(|error| PortalError::Bus {
            message: error.to_string(),
        })?;
    let session = portal
        .create_session(Default::default())
        .await
        .map_err(|error| PortalError::Session {
            message: error.to_string(),
        })?;

    // Drei Shortcuts mit Vorschlaegen — akzeptiert wird die Bindung, die
    // tatsaechlich zurueckkommt.
    let shortcuts: Vec<NewShortcut> = specs
        .iter()
        .map(|spec| {
            NewShortcut::new(spec.id, spec.description)
                .preferred_trigger(Some(spec.trigger.as_str()))
        })
        .collect();
    let request = portal
        .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
        .await
        .map_err(|error| PortalError::Bind {
            message: error.to_string(),
        })?;
    let bound = request.response().map_err(|error| PortalError::Bind {
        message: error.to_string(),
    })?;
    for shortcut in bound.shortcuts() {
        // Die tatsaechliche Bindung loggen — Trigger sind keine
        // Mandantendaten.
        log::info!(
            "Hotkey gebunden: {} = {}",
            shortcut.id(),
            shortcut.trigger_description()
        );
    }

    let mut activated = portal
        .receive_activated()
        .await
        .map_err(|error| PortalError::Bus {
            message: error.to_string(),
        })?;
    use futures_util::StreamExt;
    while let Some(activation) = activated.next().await {
        let action = match activation.shortcut_id() {
            ID_ROH => Hotkey::DictateRaw,
            ID_POLIERT => Hotkey::DictatePolished,
            ID_PAUSE => Hotkey::TogglePause,
            other => {
                log::warn!("Unbekannte Shortcut-ID {other:?} — ignoriert");
                continue;
            }
        };
        // Wayland: kein Vordergrundfenster, immer None (E4).
        let _ = events.send(ShellEvent::Hotkey(action, None));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs() -> Vec<ShortcutSpec> {
        vec![
            ShortcutSpec {
                id: ID_ROH,
                description: "Diktieren roh",
                trigger: "<Ctrl><Alt>D".to_owned(),
            },
            ShortcutSpec {
                id: ID_POLIERT,
                description: "Diktieren poliert",
                trigger: "<Ctrl><Alt>P".to_owned(),
            },
            ShortcutSpec {
                id: ID_PAUSE,
                description: "Pausieren/Fortsetzen",
                trigger: "<Ctrl><Alt>K".to_owned(),
            },
        ]
    }

    /// Die drei Portal-IDs stehen zeichengenau fest (Work-Order) — wer sie
    /// umbenennt, wird hier rot.
    #[test]
    fn die_drei_portal_ids_stehen_fest() {
        assert_eq!(ID_ROH, "diktieren-roh");
        assert_eq!(ID_POLIERT, "diktieren-poliert");
        assert_eq!(ID_PAUSE, "pausieren-fortsetzen");
        let ids: Vec<&str> = specs().iter().map(|spec| spec.id).collect();
        assert_eq!(ids, vec![ID_ROH, ID_POLIERT, ID_PAUSE]);
    }

    /// Jede Vorschlags-Bindung ist keine VT-Kombination: der X11-Tabu-Griff
    /// gilt auch fuer Vorschlaege, die ans Portal gehen.
    #[test]
    fn vorschlaege_sind_keine_vt_kombinationen() {
        for spec in specs() {
            let combination =
                crate::hotkeys::x11::parse_combination(&spec.trigger).expect("gueltige Form");
            assert!(
                !crate::hotkeys::x11::is_vt_switch(combination),
                "{} ist tabu",
                spec.trigger
            );
        }
    }
}
