//! Das Tray (StatusNotifierItem über Tauri/`tray-icon`; die Host-Bibliothek
//! `libayatana-appindicator3` kommt vom System und wird **nicht gebündelt**
//! — E7). Menü: „Workbench öffnen", „Beenden".
//!
//! `SetTray{state, blink}` wird hier ausgeführt: ein Icon je Zustand
//! (kleine RGBA-Bilder, im Code gezeichnet — keine Datei nötig), Blinken bei
//! `RECORDING` über einen GTK-Timer. GNOME 50 zeigt SNI-Symbole nur mit
//! AppIndicator-Erweiterung: Beim Start wird der SNI-Host abgefragt und
//! geloggt (siehe `environment.rs`); ohne Host ist das Fenster die
//! Zustandsanzeige — behauptet wird nichts.
//!
//! Alle Mutationen laufen auf dem Haupt-Thread (`run_on_main_thread`), das
//! Icon selbst liegt in verwaltetem Zustand.

use std::sync::Mutex;

use diktatwerkstatt_core::State;
use tauri::{AppHandle, Manager};

use crate::app_id::APP_NAME;

/// Größe des Tray-Icons in Pixeln (SNI skaliert selbst).
const SIZE: u32 = 22;

/// Der verwaltete Tray-Zustand: Icon-Handle, laufender Blink-Timer, Phase.
pub struct TrayState {
    inner: Mutex<TrayInner>,
}

struct TrayInner {
    icon: Option<tauri::tray::TrayIcon>,
    blink: Option<glib::source::SourceId>,
    /// Zeigt die Blink-Phase: hell (an) oder dunkel (aus).
    phase_on: bool,
}

impl TrayState {
    /// Der leere Zustand vor dem Aufbau.
    pub fn empty() -> Self {
        Self {
            inner: Mutex::new(TrayInner {
                icon: None,
                blink: None,
                phase_on: true,
            }),
        }
    }
}

/// Baut das Tray mit Menü — auf dem Haupt-Thread aufrufen (Setup).
pub fn build(handle: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;

    let open = MenuItem::with_id(handle, "oeffnen", "Workbench öffnen", true, None::<&str>)?;
    let quit = MenuItem::with_id(handle, "beenden", "Beenden", true, None::<&str>)?;
    let menu = Menu::with_items(handle, &[&open, &quit])?;

    let tray = TrayIconBuilder::with_id("diktatwerkstatt")
        .title(APP_NAME)
        .tooltip(APP_NAME)
        .icon(icon_rgba(State::Idle, true))
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "oeffnen" => show_workbench(app),
            "beenden" => {
                log::info!("Beenden ueber das Tray-Menue");
                app.exit(0);
            }
            _ => {}
        })
        .build(handle)?;
    handle.state::<TrayState>().inner.lock().expect("Tray").icon = Some(tray);
    Ok(())
}

/// Zeigt das Workbench-Fenster (Menüpunkt, Single-Instance, `OpenWindow`) —
/// und zieht unter X11 die eigene Fenster-ID nach (Sentinel: „nie ins eigene
/// Fenster einfügen", E3). Unter Wayland gibt es kein Vordergrundfenster,
/// die ID bleibt 0 (E4).
pub fn show_workbench(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("workbench") {
        let _ = window.show();
        let _ = window.set_focus();
    }
    // Window-Handles sind Sache des Haupt-Threads.
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || capture_own_xid(&handle)) {
        log::error!("Fenster-Identitaet nicht lesbar: {error}");
    }
}

/// Liest die X11-Fenster-ID des eigenen Fensters über raw-window-handle und
/// schreibt sie in den verwalteten Zustand — der Hotkey-Faden vergleicht
/// sie gegen `_NET_ACTIVE_WINDOW`.
fn capture_own_xid(app: &AppHandle) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Some(window) = app.get_webview_window("workbench") else {
        return;
    };
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let id = match handle.as_raw() {
        RawWindowHandle::Xlib(x11) => Some(x11.window),
        RawWindowHandle::Xcb(x11) => Some(u64::from(x11.window.get())),
        // Wayland: kein Sentinel noetig — die Engine bekommt dort nie ein
        // Vordergrundfenster.
        _ => None,
    };
    if let Some(id) = id {
        app.state::<crate::OwnXid>()
            .0
            .store(id, std::sync::atomic::Ordering::Relaxed);
        log::debug!("Eigene X11-Fenster-ID: {id:#x}");
    }
}

/// Führt `SetTray{state, blink}` aus — vom Arbeiter-Thread aufgerufen,
/// marshallt auf den Haupt-Thread.
pub fn set_state(handle: &AppHandle, state: State, blink: bool) {
    let caller = handle.clone();
    let worker = handle.clone();
    let result = caller.run_on_main_thread(move || set_state_on_main(&worker, state, blink));
    if let Err(error) = result {
        log::error!("Tray: Haupt-Thread nicht erreichbar: {error}");
    }
}

fn set_state_on_main(handle: &AppHandle, state: State, blink: bool) {
    // Glib-Quellen duerfen nur von ihrem eigenen Kontext entfernt werden —
    // wir sind auf dem Haupt-Thread.
    let tray_state = handle.state::<TrayState>();
    let mut inner = tray_state.inner.lock().expect("Tray");
    if let Some(source) = inner.blink.take() {
        source.remove();
    }
    inner.phase_on = true;
    apply_icon(&inner, state, true);
    if blink {
        let handle = handle.clone();
        inner.blink = Some(glib::timeout_add_local(
            std::time::Duration::from_millis(600),
            move || {
                let tray_state = handle.state::<TrayState>();
                let mut inner = tray_state.inner.lock().expect("Tray");
                inner.phase_on = !inner.phase_on;
                apply_icon(&inner, state, inner.phase_on);
                glib::ControlFlow::Continue
            },
        ));
    }
}

fn apply_icon(inner: &TrayInner, state: State, bright: bool) {
    let image = icon_rgba(state, bright);
    if let Some(tray) = &inner.icon
        && let Err(error) = tray.set_icon(Some(image))
    {
        log::error!("Tray-Icon nicht setzbar: {error}");
    }
}

/// Ein Icon je Zustand — RGBA, ohne Datei, ohne Fremd-Assets.
fn icon_rgba(state: State, bright: bool) -> tauri::image::Image<'static> {
    let (red, green, blue) = match state {
        State::Idle => (110, 110, 110),
        State::Recording => {
            if bright {
                (230, 40, 40)
            } else {
                (120, 20, 20)
            }
        }
        State::Paused => (230, 180, 40),
        State::Transcribing => (70, 130, 230),
        State::Polishing => (150, 90, 220),
        State::Ready => (60, 180, 80),
        State::Polished => (30, 160, 130),
        State::Fehler => (180, 0, 0),
    };
    let mut pixels = vec![0u8; (SIZE as usize) * (SIZE as usize) * 4];
    let center = (SIZE as f32 - 1.0) / 2.0;
    let radius = SIZE as f32 * 0.38;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let index = ((y * SIZE + x) * 4) as usize;
            if dx * dx + dy * dy <= radius * radius {
                pixels[index] = red;
                pixels[index + 1] = green;
                pixels[index + 2] = blue;
                pixels[index + 3] = 255;
            }
        }
    }
    // Der Fehlerzustand bekommt einen weissen Punkt in der Mitte — ein
    // Kreis allein waere nur "irgendein Rot".
    if state == State::Fehler {
        let dot = (SIZE / 2) as usize;
        let base = (dot * SIZE as usize + dot) * 4;
        pixels[base..base + 3].fill(255);
        pixels[base + 3] = 255;
    }
    tauri::image::Image::new_owned(pixels, SIZE, SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Jede Zustandsschale liefert ein Icon mit vollstaendiger Alphakante:
    /// Randpixel transparent, Mittelpixel voll — die Form des Fehlers hier
    /// ist die Form des Trays, nicht seine Schoenheit.
    #[test]
    fn icon_hat_transparenten_rand_und_volle_mitte() {
        for state in [
            State::Idle,
            State::Recording,
            State::Paused,
            State::Transcribing,
            State::Polishing,
            State::Ready,
            State::Polished,
            State::Fehler,
        ] {
            for bright in [true, false] {
                let image = icon_rgba(state, bright);
                assert_eq!(image.width(), SIZE);
                assert_eq!(image.height(), SIZE);
                let bytes = image.rgba();
                let corner = &bytes[0..4];
                assert_eq!(corner[3], 0, "Ecke muss transparent sein ({state:?})");
                let mid = (SIZE / 2) as usize;
                let base = (mid * SIZE as usize + mid) * 4;
                assert_eq!(bytes[base + 3], 255, "Mitte muss voll sein ({state:?})");
            }
        }
    }

    /// Der Fehlerzustand traegt den weissen Punkt (Mitte), die anderen nicht.
    #[test]
    fn fehler_hat_den_weissen_punkt_und_idle_nicht() {
        let fehler = icon_rgba(State::Fehler, true);
        let mid = (SIZE / 2) as usize;
        let base = (mid * SIZE as usize + mid) * 4;
        assert_eq!(fehler.rgba()[base], 255);
        let idle = icon_rgba(State::Idle, true);
        assert!(idle.rgba()[base] < 255);
    }

    /// Blinken ist Helligkeit: Recording hell/dunkel unterscheiden sich.
    #[test]
    fn aufnahme_blinkt_als_helligkeit() {
        let hell = icon_rgba(State::Recording, true);
        let dunkel = icon_rgba(State::Recording, false);
        assert_ne!(hell.rgba(), dunkel.rgba());
    }
}
