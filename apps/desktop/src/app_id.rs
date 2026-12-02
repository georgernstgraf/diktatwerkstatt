//! Die App-ID (E8) — eine Konstante, ein Validator, keine zweite Wahrheit.
//!
//! Vorläufig `at.priv.graf.Diktatwerkstatt`: reverse-DNS der Domain
//! `graf.priv.at`, letztes Segment in PascalCase; die `.desktop`-Datei heißt
//! zeichengenau `at.priv.graf.Diktatwerkstatt.desktop`. Endgültig wird die ID
//! zusammen mit der Namens-/Domainfrage beschlossen; die Tür schließt sich mit
//! dem ersten öffentlichen Build, weil Portal-Bindungen an der ID hängen
//! (`docs/ai/DECISIONS.md`, E8).

/// Die App-ID — zeichengenau gleich der `.desktop`-Basis und des Portal-Namens.
pub const APP_ID: &str = "at.priv.graf.Diktatwerkstatt";

/// Der menschenlesbare Name (Fenster, Tray, Menü).
pub const APP_NAME: &str = "Diktatwerkstatt";

/// Der technische Name (Datenverzeichnis, DB-Datei, Schlüsselspeicher-Dienst).
pub const TECH_NAME: &str = "diktatwerkstatt";

/// Dateiname der Desktop-Datei: zeichengenau die App-ID plus Endung (E8).
pub fn desktop_file_name() -> String {
    format!("{APP_ID}.desktop")
}

/// Prüft eine App-ID gegen die E8-Regeln: reverse-DNS mit mindestens zwei
/// Segmenten, das letzte Segment in PascalCase (beginnt mit einem Großbuchstaben,
/// dann alphanumerisch oder `-_`), kein Segment leer, keins beginnt mit einer
/// Ziffer.
///
/// Der Validator ist bewusst strenger als die Portal-Regel (die auch
/// durchgehend kleines_last_segment zuließe): Dateiname und ID müssen
/// deckungsgleich bleiben, und das ist mit PascalCase am wenigsten
/// fehleranfällig (E8).
pub fn app_id_is_valid(app_id: &str) -> bool {
    let segments: Vec<&str> = app_id.split('.').collect();
    if segments.len() < 2 {
        return false;
    }
    for (index, segment) in segments.iter().enumerate() {
        if segment.is_empty() {
            return false;
        }
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if first.is_ascii_digit() {
            return false;
        }
        // Nur das letzte Segment darf PascalCase-Anspruch erheben — die
        // vorangehenden Segmente einer reverse-DNS-ID sind klein.
        if index + 1 == segments.len() && !first.is_ascii_uppercase() {
            return false;
        }
        if !first.is_ascii_alphanumeric()
            || chars.any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_id_haelt_die_e8_regeln() {
        assert!(app_id_is_valid(APP_ID));
    }

    #[test]
    fn desktop_datei_name_ist_zeichengenau_die_app_id() {
        assert_eq!(desktop_file_name(), "at.priv.graf.Diktatwerkstatt.desktop");
    }

    /// Gegenprobe: kleingeschriebenes letztes Segment wird abgelehnt — bricht
    /// jemand die PascalCase-Regel (E8), wird dieser Test rot.
    #[test]
    fn kleingeschrieben_letztes_segment_wird_abgelehnt() {
        assert!(!app_id_is_valid("at.priv.graf.diktatwerkstatt"));
    }

    #[test]
    fn ungueltige_formen_werden_abgelehnt() {
        assert!(!app_id_is_valid("Diktatwerkstatt"));
        assert!(!app_id_is_valid("at..graf.Dw"));
        assert!(!app_id_is_valid("at.priv.graf.0Dw"));
        assert!(!app_id_is_valid("at.graf..Dw"));
    }
}
