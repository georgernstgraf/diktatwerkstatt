//! Die Systemzwischenablage über GTK — beide Formate plus Ausschluss-Marker,
//! mit der App als dauerhafter Eigentümerin.
//!
//! Drei Ziele werden bedient (gemessen auf elite, PITFALLS: sechs Ziele
//! gleichzeitig möglich, HTML-Fragment und Reintext kamen byte-gleich
//! zurück):
//!
//! - `text/plain;charset=utf-8` — der Reintext,
//! - `text/html` — das semantische Fragment (E10: **kein** `CF_HTML`-Umschlag,
//!   das nackte Fragment; der Umschlag ist Sache des Windows-Schreibers),
//! - `x-kde-passwordManagerHint=secret` — der Ausschluss-Hinweis.
//!
//! **Der Marker ist eine Hoffnung, keine Zusage** (E5): unter Linux gibt es
//! keinen wirksamen Ausschluss; gemessen auf elite legte `xfce4-clipman` den
//! markierten Inhalt trotzdem in seine History. Diese Schale meldet
//! `clipboard_exclusion: keine` und behauptet nichts anderes — der Hinweis
//! fürs Fenster steht in `ui/index.html`.
//!
//! GTK verlangt den **Haupt-Thread** (Tauris Ereignisschleife ist die GTK-
//! Hauptschleife): jede Methode hier wird über `AppHandle::run_on_main_thread`
//! aufgerufen, nie direkt aus dem Arbeiter-Thread.

use tauri::AppHandle;

/// Die Ziel-Nummern für `set_with_data` — Reihenfolge wie in `TARGETS`.
mod info {
    /// Reintext, `text/plain;charset=utf-8`.
    pub const TEXT: u32 = 0;
    /// Semantisches HTML-Fragment, `text/html`.
    pub const HTML: u32 = 1;
    /// Ausschluss-Hinweis, `x-kde-passwordManagerHint=secret`.
    pub const MARKER: u32 = 2;
}

/// Die Ziele der Selection — die App bleibt Eigentümerin, solange sie läuft
/// (Tray-App, dauerhaft), deshalb `set_with_data` und kein einmaliges
/// `set_text` (das verlöre die HTML-Form und den Marker).
const TARGETS: &[(&str, u32)] = &[
    ("text/plain;charset=utf-8", info::TEXT),
    ("text/html", info::HTML),
    ("x-kde-passwordManagerHint=secret", info::MARKER),
];

/// Schreibt beide Formate plus Marker in die Zwischenablage. Muss auf dem
/// Haupt-Thread laufen — der Aufrufer marshallt (`run_on_main_thread`).
///
/// Scheitert das Setzen, wird nur geloggt: der Text bleibt im Fenster, der
/// Nutzer hat den Knopf — ein Absturz der Schale wäre der teurere Fehler.
pub fn write_on_main_thread(html: &str, text: &str) {
    let Some(clipboard) =
        gtk::gdk::Display::default().and_then(|display| gtk::Clipboard::default(&display))
    else {
        log::error!("Keine Default-Display — Zwischenablage nicht erreichbar");
        return;
    };

    let entries: Vec<gtk::TargetEntry> = TARGETS
        .iter()
        .map(|(target, info)| gtk::TargetEntry::new(target, gtk::TargetFlags::empty(), *info))
        .collect();

    // HTML-Fragment und Reintext wandern in den Closure-Kontext; der Marker
    // ist eine konstante Byte-Folge.
    let html = html.to_owned();
    let text = text.to_owned();
    let ok = clipboard.set_with_data(&entries, move |_clipboard, selection, info| match info {
        info::TEXT => {
            selection.set_text(&text);
        }
        info::HTML => {
            selection.set(&gtk::gdk::Atom::intern("text/html"), 8, html.as_bytes());
        }
        info::MARKER => {
            selection.set(
                &gtk::gdk::Atom::intern("x-kde-passwordManagerHint"),
                8,
                b"secret",
            );
        }
        _ => {}
    });

    if !ok {
        log::error!("Zwischenablage: set_with_data abgelehnt — der Text bleibt im Fenster");
    }
}

/// Marshallt einen `WriteClipboard`-Effekt auf den Haupt-Thread und führt
/// ihn dort aus. Effektinhalt (Mandantendaten) wird nie geloggt.
pub fn write(handle: &AppHandle, html: String, text: String) {
    let result = handle.run_on_main_thread(move || write_on_main_thread(&html, &text));
    if let Err(error) = result {
        log::error!("Zwischenablage: Haupt-Thread nicht erreichbar: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Die drei Ziele stehen fest — Reihenfolge, Namen und Info-Nummern sind
    /// der Vertrag mit `write_on_main_thread`. Ohne Display prüfbar, denn
    /// hier wird nur die Tabelle geprüft, nicht GTK.
    #[test]
    fn die_drei_ziele_stehen_fest() {
        assert_eq!(TARGETS.len(), 3);
        assert_eq!(TARGETS[0].0, "text/plain;charset=utf-8");
        assert_eq!(TARGETS[0].1, info::TEXT);
        assert_eq!(TARGETS[1].0, "text/html");
        assert_eq!(TARGETS[1].1, info::HTML);
        assert_eq!(TARGETS[2].0, "x-kde-passwordManagerHint=secret");
        assert_eq!(TARGETS[2].1, info::MARKER);
    }
}
