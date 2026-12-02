//! `~/.config/diktatwerkstatt/config.json` — anlegen mit Defaults, wenn sie
//! fehlt; Einstellungen wohnen nie in der Datenbank (DECISIONS 2026-11-16).
//!
//! **API-Schlüssel stehen hier nie** (`docs/ai/DOMAIN.md`, „Daten und
//! Geheimnisse"): der Schlüssel liegt im Secret Service (Service
//! `diktatwerkstatt`, Account `$USER`), niemals in einer Datei. Die
//! Konfiguration sagt nur, **ob** der Dienst einen Schlüssel verlangt.
//!
//! Fehlt die Datei, entsteht sie mit Defaults. Ist sie unlesbar oder
//! unverstehbar, gilt die Datei als kaputt: die Defaults greifen, die Datei
//! wird nicht angetastet, der Fehler wird gemeldet — ein Nutzer, der seine
//! Konfiguration verschriftlicht hat, verliert sie nicht.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use diktatwerkstatt_core::InsertPolicy;

/// Endpunkt eines OpenAI-kompatiblen Dienstes — getrennt für STT und LLM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointConfig {
    /// OpenAI-kompatible Basis-URL **ohne** `/audio/transcriptions` bzw.
    /// `/chat/completions` (Default: Groq, siehe `STT_PRESETS`).
    pub base_url: String,
    /// Modellname, z. B. `"whisper-large-v3"`.
    pub model: String,
    /// Verlangt der Dienst einen API-Schlüssel? Der Schlüssel selbst liegt
    /// im Secret Service — hier steht nur die Anforderung, nie ein Wert.
    #[serde(default = "default_api_key_required")]
    pub api_key_required: bool,
}

fn default_api_key_required() -> bool {
    true
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.groq.com/openai/v1".to_owned(),
            model: "whisper-large-v3".to_owned(),
            api_key_required: true,
        }
    }
}

/// Die Einstellung `insert_after_dictation` als JSON-Wort (`never`,
/// `same_window`, `always`) — Default `same_window`. Die Wayland-Degradation
/// (`same_window → never` ohne Vordergrundfenster) macht der Kern, nicht die
/// Datei (E2, E4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InsertMode {
    Never,
    #[default]
    #[serde(rename = "same_window")]
    SameWindow,
    Always,
}

impl From<InsertMode> for InsertPolicy {
    fn from(mode: InsertMode) -> Self {
        match mode {
            InsertMode::Never => Self::Never,
            InsertMode::SameWindow => Self::SameWindow,
            InsertMode::Always => Self::Always,
        }
    }
}

/// Die Hotkey-**Vorschläge** — unter Wayland wählt der Nutzer die echte
/// Bindung im Erst-Einwilligungs-Dialog des Portals; unter X11 greifen sie
/// direkt, sofern die Kombination frei ist. `Ctrl+Alt+F<n>` ist tabu
/// (VT-Wechsel, gemessen, PITFALLS) — der Validator lehnt es ab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeySuggestions {
    /// Vorschlag für „diktieren roh".
    pub diktieren_roh: String,
    /// Vorschlag für „diktieren poliert".
    pub diktieren_poliert: String,
    /// Vorschlag für „pausieren/fortsetzen".
    pub pausieren_fortsetzen: String,
}

impl Default for HotkeySuggestions {
    fn default() -> Self {
        Self {
            diktieren_roh: "<Ctrl><Alt>D".to_owned(),
            diktieren_poliert: "<Ctrl><Alt>P".to_owned(),
            pausieren_fortsetzen: "<Ctrl><Alt>K".to_owned(),
        }
    }
}

/// Die Konfiguration der Schale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// STT-Dienst (Transkription).
    #[serde(default)]
    pub stt: EndpointConfig,
    /// LLM-Dienst (Politur).
    #[serde(default = "default_llm")]
    pub llm: EndpointConfig,
    /// N des FIFO — an `EngineConfig::fifo_limit` durchgereicht.
    #[serde(default = "default_fifo_limit")]
    pub fifo_limit: usize,
    /// Einstellung `insert_after_dictation` (Default `same_window`).
    #[serde(default)]
    pub insert_after_dictation: InsertMode,
    /// Hotkey-Vorschläge für Portal-Dialog und X11-Grabs.
    #[serde(default)]
    pub hotkeys: HotkeySuggestions,
}

fn default_llm() -> EndpointConfig {
    EndpointConfig {
        base_url: "https://api.groq.com/openai/v1".to_owned(),
        model: "llama-3.3-70b-versatile".to_owned(),
        api_key_required: true,
    }
}

fn default_fifo_limit() -> usize {
    7
}

impl Default for Config {
    fn default() -> Self {
        Self {
            stt: EndpointConfig::default(),
            llm: default_llm(),
            fifo_limit: default_fifo_limit(),
            insert_after_dictation: InsertMode::default(),
            hotkeys: HotkeySuggestions::default(),
        }
    }
}

/// Der Pfad der Konfigurationsdatei (legt das Verzeichnis nicht an).
pub fn config_path(home: &Path) -> PathBuf {
    home.join(".config/diktatwerkstatt/config.json")
}

/// Lädt die Konfiguration oder legt sie mit Defaults an. Ist die Datei
/// unlesbar oder kein gültiges JSON, greifen die Defaults und der Fehler wird
/// gemeldet — die Datei bleibt unangetastet.
pub fn load_or_create(home: &Path) -> Result<Config, String> {
    let path = config_path(home);
    if !path.exists() {
        let config = Config::default();
        write_config(&path, &config)?;
        return Ok(config);
    }
    let raw = fs::read_to_string(&path)
        .map_err(|error| format!("Konfiguration {path:?} unlesbar: {error}"))?;
    match serde_json::from_str(&raw) {
        Ok(config) => Ok(config),
        // Fehlende Felder sind erlaubt (serde-Defaults); unverstehbare Datei
        // gilt als kaputt — Defaults, ohne die Datei anzutasten.
        Err(error) => Err(format!(
            "Konfiguration {path:?} unverständlich ({error}); es gelten die Defaults. Die Datei wurde nicht verändert."
        )),
    }
}

fn write_config(path: &Path, config: &Config) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!("Konfigurationsverzeichnis {parent:?} nicht anlegbar: {error}")
        })?;
    }
    let json =
        serde_json::to_string_pretty(config).map_err(|error| format!("Serialisieren: {error}"))?;
    // Schreiben über `.tmp` + `rename`, damit eine halb geschriebene Datei
    // nie als gültig gilt (dieselbe Regel wie im Kern, Invariante 3).
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|error| format!("Schreiben {tmp:?}: {error}"))?;
    fs::rename(&tmp, path).map_err(|error| format!("Umbenennen nach {path:?}: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("TempDir");
        let home = dir.path().to_path_buf();
        (dir, home)
    }

    #[test]
    fn fehlende_datei_entsteht_mit_defaults() {
        let (_guard, home) = temp_home();
        let config = load_or_create(&home).expect("Defaults");
        assert_eq!(config.fifo_limit, 7);
        assert_eq!(config.insert_after_dictation, InsertMode::SameWindow);
        assert!(config_path(&home).is_file());
    }

    #[test]
    fn defaults_bleiben_stabil_und_schluessellos() {
        let config = Config::default();
        let json = serde_json::to_string(&config).expect("serialisieren");
        // Es gibt kein Feld, das einen Schlüsselwert halten könnte — die
        // einzige Schlüsselaussage ist `api_key_required: true`.
        assert!(json.contains("\"api_key_required\":true"));
        assert!(!json.contains("\"api_key\""));
        assert!(!json.contains("\"token\""));
    }

    #[test]
    fn vorhandene_datei_wird_gelesen_und_nicht_ueberschrieben() {
        let (_guard, home) = temp_home();
        let path = config_path(&home);
        std::fs::create_dir_all(path.parent().unwrap()).expect("Verzeichnis");
        std::fs::write(
            &path,
            r#"{"fifo_limit": 3, "insert_after_dictation": "never"}"#,
        )
        .expect("schreiben");
        let config = load_or_create(&home).expect("lesen");
        assert_eq!(config.fifo_limit, 3);
        assert_eq!(config.insert_after_dictation, InsertMode::Never);
        // Fehlende Felder ergänzen die Defaults.
        assert_eq!(config.hotkeys.diktieren_roh, "<Ctrl><Alt>D");
        let raw = std::fs::read_to_string(&path).expect("noch da");
        assert!(raw.contains("\"fifo_limit\": 3"));
    }

    #[test]
    fn kaputte_datei_gilt_als_fehler_und_bleibt_liegen() {
        let (_guard, home) = temp_home();
        let path = config_path(&home);
        std::fs::create_dir_all(path.parent().unwrap()).expect("Verzeichnis");
        std::fs::write(&path, "{kein json").expect("schreiben");
        let error = load_or_create(&home).expect_err("kaputte Datei");
        assert!(error.contains("unverständlich"));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("kein json")
        );
    }

    #[test]
    fn insert_mode_kartiert_auf_die_kern_einstellung() {
        assert_eq!(
            InsertPolicy::from(InsertMode::SameWindow),
            InsertPolicy::SameWindow
        );
        assert_eq!(InsertPolicy::from(InsertMode::Never), InsertPolicy::Never);
        assert_eq!(InsertPolicy::from(InsertMode::Always), InsertPolicy::Always);
    }
}
