//! Fähigkeitserkennung beim Start (E2): Session-Art, Portal, SNI-Host,
//! Secret Service, Audiogerät — die Schale **füllt** `Capabilities`, sie
//! **deutet** nichts (Degradation macht der Kern).
//!
//! `--dry-run` gibt den erkannten Fähigkeitssatz auf stdout aus und beendet
//! sich — **ohne** Portal-Bindung, ohne Tray. Damit ist die Erkennung auch
//! aus einer SSH-Shell prüfbar; die Portal-**Bindung** selbst passiert aus
//! SSH nie (gemessen: SSH-Prozesse landen ohne cgroup-App-Scope am Gate,
//! PITFALLS) — das sagt der Bericht ausdrücklich dazu.
//!
//! Keine Zeile hier loggt Textinhalte oder Geheimnisse.

use diktatwerkstatt_core::{
    Capabilities, ClipboardEnvelope, ClipboardExclusion, InsertKeystroke, TraySupport,
};

/// Die Art der Sitzung — Wayland zuerst, X11 als Rückfallkanal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// Wayland-Sitzung (`WAYLAND_DISPLAY` oder `XDG_SESSION_TYPE=wayland`):
    /// Hotkeys über das GlobalShortcuts-Portal, kein Vordergrundfenster,
    /// kein Einfügen.
    Wayland,
    /// X11-Sitzung (`DISPLAY`, kein Wayland): `XGrabKey`, `_NET_ACTIVE_WINDOW`,
    /// XTEST. Ein XWayland-`DISPLAY` unter einer Wayland-Sitzung macht die
    /// Sitzung **nicht** zu X11 — Wayland gewinnt.
    X11,
    /// Weder noch (SSH ohne Sitzungsvariablen, tty): alle Fähigkeiten nein.
    Tty,
}

/// Die Session-Art aus den Umgebungsvariablen — Wayland schlägt X11.
pub fn session_kind() -> SessionKind {
    session_kind_of(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var_os("WAYLAND_DISPLAY")
            .as_deref()
            .and_then(|s| s.to_str()),
        std::env::var_os("DISPLAY")
            .as_deref()
            .and_then(|s| s.to_str()),
    )
}

/// Eine D-Bus-Sonde — `None` heißt „kein Session-Bus erreichbar", nicht
/// „die Schnittstelle fehlt" (Ehrlichkeit auch hier).
#[derive(Debug, Clone)]
pub struct BusProbes {
    /// Sitzungsart.
    pub session: SessionKind,
    /// Hat der Session-Bus die Schnittstelle
    /// `org.freedesktop.portal.GlobalShortcuts`? `None`: kein Bus.
    pub portal_global_shortcuts: Option<bool>,
    /// Hat der Sitzungs-Bus einen StatusNotifierItem-Host (Tray)?
    /// `None`: kein Bus.
    pub sni_host: Option<bool>,
    /// Hat der Sitzungs-Bus einen Secret Service (`org.freedesktop.secrets`)?
    pub secret_service: Option<bool>,
}

/// Führt alle Sonden aus. Die D-Bus-Anfragen sind async (zbus 6 kennt keine
/// Blocking-API mehr) und werden über die Tauri-Laufzeit geblockt — auch im
/// `--dry-run`, der jede Bindung meidet.
pub fn probe() -> BusProbes {
    tauri::async_runtime::block_on(probe_async())
}

async fn probe_async() -> BusProbes {
    let Some(bus) = session_bus().await else {
        return BusProbes {
            session: session_kind(),
            portal_global_shortcuts: None,
            sni_host: None,
            secret_service: None,
        };
    };
    BusProbes {
        session: session_kind(),
        portal_global_shortcuts: portal_has_global_shortcuts(&bus).await,
        sni_host: sni_host_registered(&bus).await,
        secret_service: secret_service_present(&bus).await,
    }
}

/// Verbindet sich mit dem Session-Bus — `None`, wenn er nicht erreichbar ist
/// (keine Adresse, kein Socket). Kein Panic, keine Panne: aus SSH ohne
/// Sitzungsbus ist das der ehrliche Befund.
async fn session_bus() -> Option<zbus::Connection> {
    zbus::Connection::session().await.ok()
}

/// Hat `org.freedesktop.portal.Desktop` die Schnittstelle
/// `org.freedesktop.portal.GlobalShortcuts`? Unter X11 mit Backend `-gtk`
/// ist das **nein** (gemessen auf elite, PITFALLS); unter GNOME 45–47 ohne
/// Backend ebenso — das ist die Plattform, nicht unser Fehler.
async fn portal_has_global_shortcuts(bus: &zbus::Connection) -> Option<bool> {
    let probe = async {
        let proxy = zbus::Proxy::new(
            bus,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.GlobalShortcuts",
        )
        .await?;
        proxy.get_property::<u32>("version").await?;
        zbus::Result::Ok(())
    };
    Some(probe.await.is_ok())
}

/// Hat der Session-Bus einen StatusNotifierItem-Host? GNOME zeigt
/// SNI-Symbole nur mit AppIndicator-Erweiterung — der Wert wird geloggt,
/// ohne Host ist das Fenster die Zustandsanzeige.
async fn sni_host_registered(bus: &zbus::Connection) -> Option<bool> {
    let probe = async {
        let proxy = zbus::Proxy::new(
            bus,
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        )
        .await?;
        let registered: bool = proxy.get_property("IsStatusNotifierHostRegistered").await?;
        zbus::Result::Ok(registered)
    };
    Some(probe.await.unwrap_or(false))
}

/// Hat der Session-Bus einen Secret Service (gnome-keyring/KWallet)? Fehlt
/// er, ist `secret_storage` nein — dann funktioniert keine Transkription
/// mit Schlüssel, und der Fehler im Nutzertest ist der Handlungshinweis.
async fn secret_service_present(bus: &zbus::Connection) -> Option<bool> {
    let proxy = zbus::fdo::DBusProxy::new(bus).await.ok()?;
    let name = zbus::names::WellKnownName::try_from("org.freedesktop.secrets").ok()?;
    proxy.name_has_owner(name.into()).await.ok()
}

/// Der Name des Standard-Eingabegeräts — ohne Gerät: `"unbekannt"`.
/// Wird pro Aufnahme ohnehin neu geöffnet; hier geht es nur um die ehrliche
/// Meldung beim Start.
pub fn default_input_device_name() -> String {
    use cpal::traits::HostTrait;
    cpal::default_host()
        .default_input_device()
        .map(|device| device.to_string())
        .unwrap_or_else(|| "unbekannt".to_owned())
}

/// Füllt den Fähigkeitssatz aus den Sonden. Die Zeile je Compositor steht in
/// `docs/ai/DOMAIN.md`, „Gemessen je Kompositor" — hier wird sie angewandt.
pub fn capabilities(probes: &BusProbes, audio_host: &str) -> Capabilities {
    let wayland_ok =
        probes.session == SessionKind::Wayland && probes.portal_global_shortcuts.unwrap_or(false);
    let x11_ok = probes.session == SessionKind::X11;
    match probes.session {
        SessionKind::Wayland => Capabilities {
            // Ohne GlobalShortcuts-Backend (GNOME 45–47) gibt es keine
            // globalen Hotkeys — Tray/Fenster bleiben.
            global_hotkey: wayland_ok,
            // Keine API für das Vordergrundfenster (gemessen, E4).
            foreground_window: false,
            // enigo/xdotool melden Erfolg und tippen nichts — nein, nicht
            // „hat geklappt" (PITFALLS).
            insert_keystroke: InsertKeystroke::No,
            clipboard_envelope: ClipboardEnvelope::HtmlFragment,
            // Praktisch kein wirksamer Ausschluss: KDE ignoriert den eigenen
            // Hinweis sogar (gemessen auf elite).
            clipboard_exclusion: ClipboardExclusion::None,
            tray: TraySupport::Basic,
            autostart: true,
            secret_storage: probes.secret_service.unwrap_or(false),
            audio_host: audio_host.to_owned(),
        },
        SessionKind::X11 => Capabilities {
            global_hotkey: x11_ok,
            foreground_window: x11_ok,
            insert_keystroke: if x11_ok {
                InsertKeystroke::Yes
            } else {
                InsertKeystroke::No
            },
            clipboard_envelope: ClipboardEnvelope::HtmlFragment,
            clipboard_exclusion: ClipboardExclusion::None,
            tray: TraySupport::Basic,
            autostart: true,
            secret_storage: probes.secret_service.unwrap_or(false),
            audio_host: audio_host.to_owned(),
        },
        SessionKind::Tty => Capabilities {
            global_hotkey: false,
            foreground_window: false,
            insert_keystroke: InsertKeystroke::No,
            clipboard_envelope: ClipboardEnvelope::HtmlFragment,
            clipboard_exclusion: ClipboardExclusion::None,
            tray: TraySupport::Basic,
            autostart: false,
            secret_storage: probes.secret_service.unwrap_or(false),
            audio_host: audio_host.to_owned(),
        },
    }
}

/// Der `--dry-run`-Bericht: Fähigkeitssatz plus ehrliche Vorbehalte, ohne
/// jede Bindung. Zeilenweise lesbar, keine Textinhalte.
pub fn dry_run_report(probes: &BusProbes, capabilities: &Capabilities) -> String {
    let mut lines = Vec::new();
    lines.push("Diktatwerkstatt --dry-run: Faehigkeitserkennung ohne Bindung".to_owned());
    match probes.session {
        SessionKind::Wayland => lines.push(
            "Sitzung: Wayland (WAYLAND_DISPLAY / XDG_SESSION_TYPE=wayland) — Portal ist der Hotkey-Weg."
                .to_owned(),
        ),
        SessionKind::X11 => lines.push(
            "Sitzung: X11 (DISPLAY gesetzt, kein Wayland) — XGrabKey ist der Hotkey-Weg."
                .to_owned(),
        ),
        SessionKind::Tty => lines.push(
            "Sitzung: keine grafische Sitzung erkannt (weder Wayland- noch X11-Anzeigename)."
                .to_owned(),
        ),
    }
    let portal = match probes.portal_global_shortcuts {
        Some(true) => {
            "vorhanden (Schnittstelle org.freedesktop.portal.GlobalShortcuts meldet eine Version)"
        }
        Some(false) => {
            "nicht vorhanden — GNOME 45-47 ohne Backend und X11 mit Backend -gtk haben kein GlobalShortcuts (gemessen, PITFALLS)"
        }
        None => "kein Session-Bus erreichbar — die Sonde schweigt ehrenhalber",
    };
    lines.push(format!("GlobalShortcuts-Portal: {portal}"));
    let sni = match probes.sni_host {
        Some(true) => "registriert — das Tray-Symbol duerfte sichtbar sein",
        Some(false) => {
            "nicht registriert — ohne Host ist das Fenster die Zustandsanzeige (GNOME 50 zeigt SNI-Symbole nur mit AppIndicator-Erweiterung)"
        }
        None => "kein Session-Bus erreichbar",
    };
    lines.push(format!("SNI-Host (org.kde.StatusNotifierWatcher): {sni}"));
    let secrets = match probes.secret_service {
        Some(true) => "vorhanden (org.freedesktop.secrets hat einen Besitzer)",
        Some(false) => "kein Secret Service — API-Schluessel sind dann nicht ablegbar",
        None => "kein Session-Bus erreichbar",
    };
    lines.push(format!("Secret Service: {secrets}"));
    lines.push(String::new());
    lines.push("Faehigkeitssatz (an den Kern gemeldet, Degradation macht der Kern):".to_owned());
    lines.push(format!(
        "  global_hotkey:        {}",
        ja_nein(capabilities.global_hotkey)
    ));
    lines.push(format!(
        "  foreground_window:    {}",
        ja_nein(capabilities.foreground_window)
    ));
    lines.push(format!(
        "  insert_keystroke:     {}",
        match capabilities.insert_keystroke {
            InsertKeystroke::No => "nein",
            InsertKeystroke::Yes => "ja",
            InsertKeystroke::YesWithRelease => "ja-mit-freigabe",
        }
    ));
    lines.push(format!(
        "  clipboard_envelope:   {}",
        match capabilities.clipboard_envelope {
            ClipboardEnvelope::CfHtml => "cf_html",
            ClipboardEnvelope::HtmlFragment => "html_fragment",
        }
    ));
    lines.push(format!(
        "  clipboard_exclusion:  {} — der Marker ist eine Hoffnung, keine Zusage (E5)",
        match capabilities.clipboard_exclusion {
            ClipboardExclusion::Api => "api",
            ClipboardExclusion::Convention => "convention",
            ClipboardExclusion::None => "keine",
        }
    ));
    lines.push(format!(
        "  tray:                 {}",
        match capabilities.tray {
            TraySupport::Basic => "ja (SNI)",
            TraySupport::WithOverlay => "mit-erweiterung",
        }
    ));
    lines.push(format!(
        "  autostart:            {}",
        ja_nein(capabilities.autostart)
    ));
    lines.push(format!(
        "  secret_storage:       {}",
        ja_nein(capabilities.secret_storage)
    ));
    lines.push(format!(
        "  audio_host:           {}",
        capabilities.audio_host
    ));
    lines.push(String::new());
    lines.push(
        "Vorbehalt: Die Portal-BINDUNG ist aus einer SSH-Sitzung nie pruefbar — SSH-Prozesse landen ohne cgroup-App-Scope am Gate (gemessen, PITFALLS). Der Live-Test gehoert in die echte Sitzung.".to_owned(),
    );
    lines.join("\n")
}

fn ja_nein(yes: bool) -> &'static str {
    if yes { "ja" } else { "nein" }
}

/// Die eigentliche Sitzungserkennung, parameterisiert — die Laufzeit fuettert
/// sie mit den echten Umgebungsvariablen, die Tests mit simulierten.
fn session_kind_of(
    session_type: Option<&str>,
    wayland_display: Option<&str>,
    display: Option<&str>,
) -> SessionKind {
    if session_type.is_some_and(|s| s.eq_ignore_ascii_case("wayland")) || wayland_display.is_some()
    {
        return SessionKind::Wayland;
    }
    if session_type.is_some_and(|s| s.eq_ignore_ascii_case("x11")) || display.is_some() {
        return SessionKind::X11;
    }
    SessionKind::Tty
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Testfenster für `session_kind` ohne die echten Umgebungsvariablen.
    fn session_kind_from(
        session_type: Option<&str>,
        wayland_display: Option<&str>,
        display: Option<&str>,
    ) -> SessionKind {
        session_kind_of(session_type, wayland_display, display)
    }

    #[test]
    fn wayland_schlaegt_x11_auch_mit_xwayland_display() {
        // XDG_SESSION_TYPE=wayland und DISPLAY=:0 (XWayland): Wayland.
        // Die echten Umgebungsvariablen duerfen den Test nicht steuern —
        // deshalb pruefen wir nur die Funktion mit simulierten Werten.
        let kind = session_kind_from(Some("wayland"), Some("wayland-0"), Some(":0"));
        assert_eq!(kind, SessionKind::Wayland);
    }

    #[test]
    fn x11_ohne_wayland() {
        let kind = session_kind_from(Some("x11"), None, Some(":0"));
        assert_eq!(kind, SessionKind::X11);
        let kind = session_kind_from(None, None, Some(":0"));
        assert_eq!(kind, SessionKind::X11);
    }

    #[test]
    fn ohne_alles_ist_tty() {
        let kind = session_kind_from(None, None, None);
        assert_eq!(kind, SessionKind::Tty);
    }

    /// Der Bericht ohne grafische Sitzung meldet ehrlich, was fehlt.
    #[test]
    fn tty_bericht_meldet_alle_faehigkeiten_als_nein() {
        let probes = BusProbes {
            session: SessionKind::Tty,
            portal_global_shortcuts: None,
            sni_host: None,
            secret_service: None,
        };
        let capabilities = capabilities(&probes, "unbekannt");
        assert!(!capabilities.global_hotkey);
        assert!(!capabilities.foreground_window);
        assert_eq!(capabilities.insert_keystroke, InsertKeystroke::No);
        let report = dry_run_report(&probes, &capabilities);
        assert!(report.contains("keine grafische Sitzung"));
        assert!(report.contains("global_hotkey:        nein"));
        assert!(report.contains("Vorbehalt"));
    }

    /// Wayland-Satz ohne Portal-Backend: global_hotkey nein, Rest wie gemessen.
    #[test]
    fn wayland_ohne_portal_backend_hat_keinen_hotkey_weg() {
        let probes = BusProbes {
            session: SessionKind::Wayland,
            portal_global_shortcuts: Some(false),
            sni_host: Some(false),
            secret_service: Some(true),
        };
        let capabilities = capabilities(&probes, "Testgerät");
        assert!(!capabilities.global_hotkey);
        assert!(!capabilities.foreground_window);
        assert_eq!(capabilities.insert_keystroke, InsertKeystroke::No);
        assert_eq!(capabilities.clipboard_exclusion, ClipboardExclusion::None);
    }

    /// X11-Satz: wie in DOMAIN.md „Gemessen je Kompositor".
    #[test]
    fn x11_satz_entspricht_der_messung() {
        let probes = BusProbes {
            session: SessionKind::X11,
            portal_global_shortcuts: Some(false),
            sni_host: Some(true),
            secret_service: Some(true),
        };
        let capabilities = capabilities(&probes, "Testgerät");
        assert!(capabilities.global_hotkey);
        assert!(capabilities.foreground_window);
        assert_eq!(capabilities.insert_keystroke, InsertKeystroke::Yes);
        assert_eq!(
            capabilities.clipboard_envelope,
            ClipboardEnvelope::HtmlFragment
        );
    }

    /// Degradation im Zusammenspiel mit Schalen-Token: `same_window` unter
    /// Wayland (kein Vordergrundfenster) wird `never` — die Regel des Kerns,
    /// angewandt mit dem Satz, den diese Schale meldet (E2/E4).
    #[test]
    fn same_window_degradiert_unter_wayland_zu_never() {
        let probes = BusProbes {
            session: SessionKind::Wayland,
            portal_global_shortcuts: Some(true),
            sni_host: None,
            secret_service: Some(true),
        };
        let faehigkeiten = capabilities(&probes, "Testgerät");
        assert_eq!(
            diktatwerkstatt_core::InsertPolicy::SameWindow.effective(&faehigkeiten),
            diktatwerkstatt_core::InsertPolicy::Never
        );
        let probes_x11 = BusProbes {
            session: SessionKind::X11,
            portal_global_shortcuts: None,
            sni_host: None,
            secret_service: Some(true),
        };
        let faehigkeiten_x11 = capabilities(&probes_x11, "Testgerät");
        assert_eq!(
            diktatwerkstatt_core::InsertPolicy::SameWindow.effective(&faehigkeiten_x11),
            diktatwerkstatt_core::InsertPolicy::SameWindow
        );
    }
}
