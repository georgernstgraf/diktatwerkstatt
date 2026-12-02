//! Selbstregistrierung (E7, alle drei Pflichten) — Desktop-Datei, Icon,
//! Autostart. Ohne root, alles unter `$HOME`.
//!
//! 1. beim Start `~/.local/share/applications/<app-id>.desktop` + Icon
//!    schreiben — sonst lehnt GNOME Portal-Bindungen stumm ab, weil keine
//!    installierte `.desktop`-Datei die App-ID deckt (gemessen, PITFALLS).
//! 2. `Registry.Register` vor `CreateSession` — das macht das Portal-Modul
//!    (`hotkeys/portal.rs`).
//! 3. Autostart bei **jedem** Start neu schreiben, mit dem aktuellen
//!    `$APPIMAGE`-Pfad (AppImage) bzw. Binary-Pfad — sonst bricht der Eintrag
//!    beim Umbenennen oder Verschieben.
//!
//! Alle Schreibfunktionen nehmen das Basisverzeichnis als Parameter — die
//! Tests arbeiten gegen ein TempDir, nie gegen das echte `$HOME`.

use std::fs;
use std::path::Path;

use crate::app_id::{APP_ID, APP_NAME, desktop_file_name};

/// Der Pfad der Desktop-Datei in den Anwendungen des Nutzers.
pub fn applications_dir(home: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = home.join(".local/share/applications");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Der Pfad des Icons in `hicolor/scalable` — SVG, deshalb skalierbar.
pub fn icon_path(home: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = home.join(".local/share/icons/hicolor/scalable/apps");
    fs::create_dir_all(&dir)?;
    Ok(dir.join(format!("{APP_ID}.svg")))
}

/// Der Pfad der Autostart-Datei.
pub fn autostart_dir(home: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = home.join(".config/autostart");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Maskiert einen Pfad für `Exec=` nach Desktop-Spezifikation: Leerzeichen
/// und Anführungszeichen werden mit Backslash maskiert, der Pfad selbst
/// nicht angefasst.
fn escape_exec(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len() + 8);
    for ch in path.chars() {
        if matches!(ch, ' ' | '"' | '\'' | '\\' | '`' | '$') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Der ausführbare Pfad: `$APPIMAGE`, wenn die App aus einem AppImage läuft
/// (E7 — der Pfad wandert beim Umbenennen), sonst das aktuelle Binary.
pub fn executable_path() -> std::io::Result<String> {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        return Ok(appimage.to_string_lossy().into_owned());
    }
    let exe = std::env::current_exe()?;
    Ok(exe.to_string_lossy().into_owned())
}

/// Der Inhalt der Desktop-Datei — App-ID und Dateiname zeichengenau gleich
/// (E8), Icon-Namen ohne Endung.
pub fn desktop_file_content(exec: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={APP_NAME}\n\
         Comment=Diktierwerkstatt — professionelle Texte ohne Tippen\n\
         Exec={}\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=Utility;Office;\n",
        escape_exec(exec)
    )
}

/// Der Inhalt der Autostart-Datei — jeder Start neu geschrieben, mit dem
/// jeweils aktuellen Pfad (E7, Pflicht 3).
pub fn autostart_file_content(exec: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={APP_NAME}\n\
         Comment=Diktierwerkstatt — Autostart\n\
         Exec={}\n\
         Icon={APP_ID}\n\
         X-GNOME-Autostart-enabled=true\n",
        escape_exec(exec)
    )
}

/// Das Tray-/Anwendungs-Icon als kleines SVG: ein Diktierpunkt mit Bogen.
pub const ICON_SVG: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48">
  <circle cx="24" cy="24" r="21" fill="#3584e4"/>
  <path d="M16 20a9 9 0 0 1 9-9" stroke="#ffffff" stroke-width="3.5" fill="none" stroke-linecap="round"/>
  <circle cx="24" cy="30" r="6.5" fill="#ffffff"/>
</svg>
"##;

/// Alle drei Schreibpflichten in einem Aufruf: Desktop-Datei + Icon (Pflicht a)
/// und Autostart (Pflicht c). `home` ist das Basisverzeichnis (Tests:
/// TempDir; Laufzeit: `$HOME`).
pub fn self_register(home: &Path, exec: &str) -> std::io::Result<()> {
    let desktop = applications_dir(home)?.join(desktop_file_name());
    fs::write(&desktop, desktop_file_content(exec))?;
    fs::write(icon_path(home)?, ICON_SVG)?;
    let autostart = autostart_dir(home)?.join(desktop_file_name());
    fs::write(&autostart, autostart_file_content(exec))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_home() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("TempDir");
        let home = dir.path().to_path_buf();
        (dir, home)
    }

    #[test]
    fn desktop_datei_hat_die_pflichtfelder_und_die_genaue_app_id() {
        let content = desktop_file_content("/opt/Diktatwerkstatt.AppImage");
        assert!(content.contains("[Desktop Entry]"));
        assert!(content.contains("Type=Application"));
        assert!(content.contains("Name=Diktatwerkstatt"));
        assert!(content.contains("Exec=/opt/Diktatwerkstatt.AppImage"));
        assert!(content.contains("Icon=at.priv.graf.Diktatwerkstatt"));
        assert!(content.contains("Terminal=false"));
    }

    #[test]
    fn exec_mit_leerzeichen_wird_maskiert() {
        let content = desktop_file_content("/opt/Mein Ordner/Dw.AppImage");
        assert!(content.contains("Exec=/opt/Mein\\ Ordner/Dw.AppImage"));
    }

    #[test]
    fn autostart_nennt_den_aktuellen_pfad() {
        let content = autostart_file_content("/neu/Dw.AppImage");
        assert!(content.contains("Exec=/neu/Dw.AppImage"));
        assert!(content.contains("X-GNOME-Autostart-enabled=true"));
    }

    /// Gegenprobe: die Selbstregistrierung schreibt die Desktop-Datei unter
    /// dem zeichengenauen App-ID-Namen — jemand, der die PascalCase-ID
    /// klein schreibt, wird hier rot.
    #[test]
    fn selbstregistrierung_schreibt_exakt_die_app_id_datei() {
        let (_guard, home) = temp_home();
        self_register(&home, "/bin/dw").expect("Selbstregistrierung");
        let desktop = home
            .join(".local/share/applications")
            .join("at.priv.graf.Diktatwerkstatt.desktop");
        assert!(desktop.is_file(), "Desktop-Datei fehlt: {desktop:?}");
        assert!(
            crate::app_id::app_id_is_valid(
                desktop
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .trim_end_matches(".desktop")
            ),
            "Dateiname trägt keine gültige App-ID (E8)"
        );
        let icon = home
            .join(".local/share/icons/hicolor/scalable/apps")
            .join("at.priv.graf.Diktatwerkstatt.svg");
        assert!(icon.is_file(), "Icon fehlt: {icon:?}");
        let autostart = home
            .join(".config/autostart")
            .join("at.priv.graf.Diktatwerkstatt.desktop");
        assert!(autostart.is_file(), "Autostart fehlt: {autostart:?}");
    }

    #[test]
    fn selbstregistrierung_ueberschreibt_den_autostart_mit_neuem_pfad() {
        let (_guard, home) = temp_home();
        self_register(&home, "/alt/dw").expect("erste Registrierung");
        self_register(&home, "/neu/dw").expect("zweite Registrierung");
        let autostart = home.join(".config/autostart").join(desktop_file_name());
        let content = std::fs::read_to_string(&autostart).expect("Autostart lesen");
        assert!(content.contains("Exec=/neu/dw"));
        assert!(!content.contains("/alt/dw"));
    }
}
