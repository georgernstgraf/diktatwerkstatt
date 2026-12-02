//! Die Hotkeys der Schale: Wayland über das GlobalShortcuts-Portal
//! ([`portal`]), X11 über `XGrabKey` ([`x11`]) — beides ergänzt sich nie,
//! die Session-Art entscheidet (`environment::SessionKind`).
//!
//! Drei Aktionen, alle **Umschalter** ohne Key-up (E3): „diktieren roh",
//! „diktieren poliert", „pausieren/fortsetzen". Während einer Aufnahme
//! beenden beide Diktier-Hotkeys — die Regel lebt im Kern, nicht hier.

pub mod portal;
pub mod x11;

use diktatwerkstatt_core::WindowToken;

/// Die drei Hotkey-Aktionen (E3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hotkey {
    /// „Diktieren roh" — startet im Leerlauf, beendet während der Aufnahme.
    DictateRaw,
    /// „Diktieren poliert" — derselbe Umschalter mit Politur am Ende.
    DictatePolished,
    /// „Pausieren/Fortsetzen" — nur in RECORDING/PAUSED wirksam (Kern).
    TogglePause,
}

/// Die Ereignisse, die die Schale ihrem Arbeiter-Thread meldet. Der Kern
/// kennt nur seine [`Event`](diktatwerkstatt_core::Event)s — hier steht,
/// **woher** sie kommen (Hotkeys) und was sonst noch vorkommt (Audio).
#[derive(Debug)]
pub enum ShellEvent {
    /// Ein Hotkey wurde gedrückt; `foreground` ist das Vordergrundfenster
    /// als opakes Token — unter Wayland **immer** `None` (keine API, E4),
    /// unter X11 das validierte erste Item von `_NET_ACTIVE_WINDOW`.
    Hotkey(Hotkey, Option<WindowToken>),
    /// Die Hotkey-Bindung ist gescheitert — typisierter Fehler mit
    /// Handlungsanweisung, kein Stillsagen (SSH, fehlende `.desktop`,
    /// GNOME ohne Backend).
    HotkeysFailed(String),
    /// Neue Mono-Frames vom Mikrofon (Eingangsrate; der Arbeiter-Thread
    /// mischt und resampelt).
    Audio(Vec<f32>),
    /// Das Aufnahmegerät ist weggebrochen (Gerätewechsel/-verlust, gemessen
    /// an der Windows-Falle: der Stream überlebt nicht).
    AudioFailed,
    /// Ein Befehl des Fensters (#7) plus der Kanal für die Antwort — der
    /// Arbeiter-Thread führt ihn gegen die Engine aus, die IPC-Schicht
    /// wartet (async, blockiert nie die GTK-Schleife).
    Ui(
        crate::workbench::UiCommand,
        std::sync::mpsc::Sender<crate::workbench::UiErgebnis>,
    ),
}

/// Das Fenster-Token der Workbench — ein Sentinel, den **nur die Schale**
/// vergibt. Der Kern vergleicht ihn nur („nie ins eigene Fenster einfügen",
/// E3): das X11-Modul meldet ihn als `foreground`, wenn das aktive Fenster
/// die Workbench ist.
pub fn workbench_token() -> WindowToken {
    // u64::MAX kommt auf keinem echten X11-Fenster vor (XIDs sind 32 Bit).
    WindowToken::new(u64::MAX)
}
