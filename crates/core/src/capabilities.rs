//! Die Fähigkeitsleiter (E2, `docs/ai/DOMAIN.md`): was die Plattformschale
//! beim Start meldet — und die Regel, wie der Kern sein Verhalten daraus
//! ableitet.
//!
//! Der Kern kennt **keine** Plattform: kein `cfg(target_os)`, kein
//! `enum Platform`, keine Fenster-API. Er kennt nur diese Menge von
//! Fähigkeiten, und was fehlt, **degradiert zur sicheren Seite** — nie
//! einzufügen ist immer richtig, der Text liegt in der Zwischenablage
//! ([`InsertPolicy::effective`](crate::engine::InsertPolicy::effective)).
//! Es gibt keinen Weg, auf dem eine fehlende Fähigkeit zu einem
//! großzügigeren Verhalten führt.
//!
//! Die Fähigkeitsleiter ist die Testsuite statt zur Behauptung (E2): ein
//! Fake mit `{ foreground_window: nein, insert_keystroke: nein }` ist
//! Wayland, einer mit `{ ja, ja }` ist X11 oder Windows — derselbe Kern,
//! zwei Sätze, zwei erwartete Verhalten, ohne Hardware. Die gemessenen
//! Werte je Kompositor stehen in `docs/ai/DOMAIN.md`, „Gemessen je
//! Kompositor"; die Schalen #14/#15/#16 füllen diese Struktur beim Start.

/// Ob überhaupt eingefügt werden kann — Fähigkeit `insert_keystroke`.
///
/// Fehlt sie, fügt der Kern nie ein und meldet **keinen** Fehler: der Text
/// bleibt in der Zwischenablage (`docs/ai/DOMAIN.md`, Fehlerfälle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InsertKeystroke {
    /// **nein** — die Plattform kann keine Tastaturereignisse in fremde
    /// Fenster senden (Wayland: `enigo`/`xdotool` melden Erfolg und tippen
    /// nichts). Der sichere Wert, deshalb der [`Default`].
    #[default]
    No,
    /// **ja** — ein Strg+V erreicht das fremde Fenster (X11 über XTEST,
    /// Windows über `SendInput`).
    Yes,
    /// **ja-mit-freigabe** — die Plattform kann einfügen, verlangt aber
    /// eine Freigabe des Nutzers (etwa einen Accessibility-Prompt). Der
    /// Kern behandelt das wie [`Yes`] und sendet das Einfügen; **die
    /// Schale** erzwingt die Freigabe, bevor sie es ausführt.
    YesWithRelease,
}

/// Der Umschlag, den die Schale um das HTML-Fragment baut — Fähigkeit
/// `clipboard_envelope`.
///
/// Der Kern liefert immer das nackte semantische Fragment; ob daraus
/// `CF_HTML` wird, entscheidet allein die Schale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipboardEnvelope {
    /// `cf_html` — Windows: die Schale baut den `CF_HTML`-Umschlag
    /// (ASCII-Kopfzeile, Byte-Offsets, Zehnstellig-Nullfüllung).
    CfHtml,
    /// `html_fragment` — Linux (`text/html`) und macOS (`public.html`):
    /// das nackte Fragment.
    #[default]
    HtmlFragment,
}

/// Was als History-/Cloud-Ausschluss **zugesagt** werden darf — Fähigkeit
/// `clipboard_exclusion`.
///
/// Unter Linux gibt es praktisch keinen wirksamen Ausschluss: dort wird
/// **nicht** behauptet, dass nichts in einer History landet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipboardExclusion {
    /// `api` — Windows: harte API (`CanIncludeInClipboardHistory=0`,
    /// `CanUploadToCloudClipboard=0`,
    /// `ExcludeClipboardContentFromMonitorProcessing`), erzwungen.
    Api,
    /// `convention` — macOS: `org.nspasteboard.ConcealedType`
    /// (De-facto-Konvention, vom OS nicht erzwungen).
    Convention,
    /// `keine` — Linux: kein wirksamer Ausschluss bekannt. Der sichere
    /// Wert, deshalb der [`Default`].
    #[default]
    None,
}

/// Tray-Fähigkeit — Fähigkeit `tray`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TraySupport {
    /// `ja` — ein Tray-Icon genügt (Linux, macOS).
    #[default]
    Basic,
    /// `mit-erweiterung` — Tray-Icon **plus** Overlay-Pille, weil Windows 11
    /// neue Tray-Symbole im Überlauf versteckt.
    WithOverlay,
}

/// Was die Plattformschale beim Start meldet — der Fähigkeitssatz, aus dem
/// der Kern sein Verhalten ableitet (E2).
///
/// Die Werte je Ziel stehen in `docs/ai/DOMAIN.md`; die Schale füllt den
/// Satz beim Start, der Kern befragt ihn (und nur ihn — niemals eine
/// Plattform).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Capabilities {
    /// Können die drei Hotkeys („diktieren roh", „diktieren poliert",
    /// „pausieren/fortsetzen") registriert werden? Fehlt die Fähigkeit,
    /// steuert die Schale über Tray-Menü oder Fenster.
    pub global_hotkey: bool,
    /// Kann das **Vordergrundfenster** gelesen werden? Entscheidet über
    /// `same_window`: ohne sie wird der Modus `never`, nie `always`
    /// (Degradationsregel, bindend).
    pub foreground_window: bool,
    /// Kann eingefügt werden? Siehe [`InsertKeystroke`].
    pub insert_keystroke: InsertKeystroke,
    /// Welchen Umschlag baut die Schale? Siehe [`ClipboardEnvelope`].
    pub clipboard_envelope: ClipboardEnvelope,
    /// Was darf als Ausschluss zugesagt werden? Siehe
    /// [`ClipboardExclusion`].
    pub clipboard_exclusion: ClipboardExclusion,
    /// Tray-Form. Siehe [`TraySupport`].
    pub tray: TraySupport,
    /// Gibt es einen Autostart-Weg für diese Plattform?
    pub autostart: bool,
    /// Gibt es einen Schlüsselspeicher (Secret Service, Credential Manager,
    /// Schlüsselbund)?
    pub secret_storage: bool,
    /// Das Audiogerät als Name — was die Schale geöffnet hat.
    pub audio_host: String,
}
