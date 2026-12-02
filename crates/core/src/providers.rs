//! Provider-Presets — reine Daten, kein Parser.
//!
//! Diese Tabellen sind das Angebot; ausgewählt wird in der Schale, geparst
//! wird in dieser Welle nichts (#6: „Provider-Presets als Daten"). Eine
//! `base_url` ist der OpenAI-kompatible Stamm **ohne** die Wege
//! `/audio/transcriptions`, `/chat/completions` und `/models` — die hängt der
//! Client an.
//!
//! `api_key` ist der **Name** unter dem der Schlüssel im
//! [`SecretStore`](crate::SecretStore) liegt; `None` gehört zu lokalen
//! Diensten ohne Schlüssel.

/// Ein STT-Preset: Endpunkt, Modell, Schlüsselname.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SttPreset {
    /// Menschenlesbarer Name des Anbieters.
    pub name: &'static str,
    /// OpenAI-kompatible Basis-URL des Anbieters.
    pub base_url: &'static str,
    /// Vorgeschlagenes Modell (beim lokalen Dienst ein Platzhalter — der
    /// Server dort heißt, wie der Nutzer ihn heißt).
    pub model: &'static str,
    /// Name des API-Schlüssels im Schlüsselspeicher; `None` ohne Schlüssel.
    pub api_key: Option<&'static str>,
}

/// Die STT-Presets: Groq, OpenAI, lokal.
pub const STT_PRESETS: &[SttPreset] = &[
    SttPreset {
        name: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        model: "whisper-large-v3",
        api_key: Some("groq"),
    },
    // Abkündigung: OpenAI stellt `whisper-1` (und `gpt-4o-transcribe`) zum
    // 26.02.2027 ab; der Nachfolger biasing über einen eigenen
    // `keywords`-Kanal statt des `prompt`-Parameters. Der Client in `stt.rs`
    // benutzt `prompt` nur als austauschbaren Anhang, kein Biasing-Kanal
    // wird hier erfunden.
    SttPreset {
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model: "whisper-1",
        api_key: Some("openai"),
    },
    SttPreset {
        name: "Lokal",
        base_url: "http://127.0.0.1:9000/v1",
        model: "whisper-1",
        api_key: None,
    },
];

/// Ein LLM-Preset: Endpunkt und Schlüsselname.
///
/// Das Modell wählt der Nutzer — die Angebote wechseln schneller, als eine
/// Tabelle sie halten kann.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LlmPreset {
    /// Menschenlesbarer Name des Anbieters.
    pub name: &'static str,
    /// OpenAI-kompatible Basis-URL des Anbieters.
    pub base_url: &'static str,
    /// Name des API-Schlüssels im Schlüsselspeicher; `None` ohne Schlüssel.
    pub api_key: Option<&'static str>,
}

/// Die LLM-Presets: die üblichen Dienste plus Ollama und LM Studio.
pub const LLM_PRESETS: &[LlmPreset] = &[
    LlmPreset {
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        api_key: Some("openai"),
    },
    LlmPreset {
        name: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        api_key: Some("groq"),
    },
    LlmPreset {
        name: "Mistral",
        base_url: "https://api.mistral.ai/v1",
        api_key: Some("mistral"),
    },
    LlmPreset {
        name: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        api_key: Some("deepseek"),
    },
    LlmPreset {
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        api_key: Some("openrouter"),
    },
    LlmPreset {
        name: "Ollama",
        base_url: "http://127.0.0.1:11434/v1",
        api_key: None,
    },
    LlmPreset {
        name: "LM Studio",
        base_url: "http://127.0.0.1:1234/v1",
        api_key: None,
    },
];
