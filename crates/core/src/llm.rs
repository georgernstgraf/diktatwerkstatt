//! Der LLM-Client: OpenAI-kompatible Politur über **einen** Aufruf.
//!
//! Der vollständige `raw_text` geht als **ein** Aufruf an das LLM — mit
//! gewähltem System- und gewähltem User-Prompt (`docs/ai/DOMAIN.md`, „Ablauf:
//! poliert"). Passt der Text nicht in den Kontext des Modells oder schneidet
//! die Ausgabe an der Token-Obergrenze ab, gibt es einen typisierten Fehler —
//! **nie** eine Kürzung, **nie** ein Zerlegen in Abschnitte (#6).
//!
//! Die Retry-Leiter ist die des STT-Clients: 3 Versuche, nur bei
//! Netzfehler/5xx/429, Backoff 1 s / 2 s — im Test abschaltbar.

use std::thread::sleep;
use std::time::Duration;

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::secrets::SecretStore;

/// Zeitbudget eines LLM-Aufrufs (Vorschlag aus #6: 120 s — Politur dauert).
pub const LLM_TIMEOUT: Duration = Duration::from_secs(120);

/// Backoff der Retry-Leiter: der erste Wiederholungsversuch wartet 1×, der
/// zweite 2×. Tests setzen ihn auf `Duration::ZERO`.
pub const LLM_BACKOFF: Duration = Duration::from_secs(1);

/// Länge der Retry-Leiter: 3 Versuche.
pub const LLM_ATTEMPTS: u32 = 3;

/// Endpunkt und Modell eines LLM-Dienstes — Konstruktor-Parameter, kein
/// Parser (das Parsen einer Konfigurationsdatei gehört der Schale).
#[derive(Debug, Clone, PartialEq)]
pub struct LlmConfig {
    /// OpenAI-kompatible Basis-URL **ohne** `/chat/completions`.
    pub base_url: String,
    /// Modellname, z. B. `"llama-3.3-70b-versatile"`.
    pub model: String,
    /// Name des API-Schlüssels im [`SecretStore`]; `None` sendet keinen
    /// `Authorization`-Header (Ollama, LM Studio).
    pub api_key: Option<String>,
    /// Zeitbudget eines Aufrufs (Default [`LLM_TIMEOUT`]).
    pub timeout: Duration,
    /// Backoff der Retry-Leiter (Default [`LLM_BACKOFF`]; Tests: 0).
    pub backoff: Duration,
}

impl LlmConfig {
    /// Endpunkt und Modell mit den Defaults; der Schlüssel bleibt aus.
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            timeout: LLM_TIMEOUT,
            backoff: LLM_BACKOFF,
        }
    }
}

/// Der LLM-Client.
pub struct LlmClient {
    config: LlmConfig,
    agent: ureq::Agent,
}

impl LlmClient {
    /// Nimmt die Konfiguration und baut den HTTP-Agenten (synchron, rustls,
    /// Zeitbudget `config.timeout`).
    pub fn new(config: LlmConfig) -> Self {
        let agent = ureq::Agent::new_with_config(
            ureq::config::Config::builder()
                .http_status_as_error(false)
                .timeout_global(Some(config.timeout))
                .build(),
        );
        Self { config, agent }
    }

    /// Die benutzte Konfiguration.
    pub fn config(&self) -> &LlmConfig {
        &self.config
    }

    /// `GET {base}/models` — die Modellliste des Dienstes.
    pub fn list_models(&self, secrets: &dyn SecretStore) -> Result<Vec<String>> {
        let request = self.agent.get(format!("{}/models", self.config.base_url));
        let request = match self.bearer(secrets)? {
            Some(token) => request.header("authorization", token),
            None => request,
        };
        let mut response = request.call().map_err(http_error)?;
        let status = response.status().as_u16();
        let body = body_string(&mut response);
        if !(200..300).contains(&status) {
            return Err(Error::LlmStatus {
                status,
                message: body,
            });
        }
        let models: ModelsJson = parse_json(&body, |message| Error::LlmMalformed { message })?;
        Ok(models.data.into_iter().map(|model| model.id).collect())
    }

    /// Poliert das rohe Transkript: **ein** Aufruf über den ganzen Text.
    ///
    /// Die Nachricht der Nutzerinheit ist `user_prompt` und Transkript
    /// zusammen — getrennt durch eine Leerzeile. Der Kern kürzt nichts und
    /// zerlegt nichts: ist das Transkript größer als der Kontext des Modells
    /// ([`Error::LlmTooLarge`]) oder schneidet die Ausgabe an der
    /// Token-Obergrenze ab ([`Error::LlmTruncated`]), ist das ein Fehler.
    pub fn polish(
        &mut self,
        secrets: &dyn SecretStore,
        system_prompt: &str,
        user_prompt: &str,
        transcript: &str,
    ) -> Result<String> {
        let bearer = self.bearer(secrets)?;
        let user_content = format!("{user_prompt}\n\n{transcript}");
        let body = serde_json::json!({
            "model": self.config.model,
            "stream": false,
            "messages": [
                {"role": "system", "content": system_prompt},
                {"role": "user", "content": user_content},
            ],
        });

        let mut attempt = 0_u32;
        loop {
            attempt += 1;
            let request = self
                .agent
                .post(format!("{}/chat/completions", self.config.base_url));
            let request = match &bearer {
                Some(token) => request.header("authorization", token),
                None => request,
            };
            match request.send_json(&body) {
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    let text = body_string(&mut response);
                    if (200..300).contains(&status) {
                        return parse_completion(&text);
                    }
                    if status == 400 {
                        if let Some(message) = context_too_large(&text) {
                            return Err(Error::LlmTooLarge { message });
                        }
                        return Err(Error::LlmStatus {
                            status,
                            message: text,
                        });
                    }
                    if status == 429 || (500..600).contains(&status) {
                        if attempt >= LLM_ATTEMPTS {
                            return Err(Error::LlmOverloaded {
                                status,
                                attempts: attempt,
                            });
                        }
                        sleep(self.config.backoff * attempt);
                        continue;
                    }
                    return Err(Error::LlmStatus {
                        status,
                        message: text,
                    });
                }
                Err(error) => {
                    if !matches!(error, ureq::Error::Io(_) | ureq::Error::Timeout(_)) {
                        return Err(Error::LlmUnreachable {
                            attempts: 1,
                            cause: error.to_string(),
                        });
                    }
                    if attempt >= LLM_ATTEMPTS {
                        return Err(Error::LlmUnreachable {
                            attempts: attempt,
                            cause: error.to_string(),
                        });
                    }
                    sleep(self.config.backoff * attempt);
                }
            }
        }
    }

    /// Der `Authorization: Bearer …`-Wert, oder `None` ohne Schlüsselnamen.
    ///
    /// Der Schlüssel wird **pro Aufruf** gelesen — nie gespeichert, nie aus
    /// der Datenbank, nie aus einer Datei.
    fn bearer(&self, secrets: &dyn SecretStore) -> Result<Option<String>> {
        match &self.config.api_key {
            Some(name) => Ok(Some(format!("Bearer {}", secrets.get(name)?))),
            None => Ok(None),
        }
    }
}

/// Der Body einer Antwort als String (verlustbehaftet bei Müll-Bytes).
fn body_string(response: &mut ureq::http::Response<ureq::Body>) -> String {
    response
        .body_mut()
        .read_to_string()
        .unwrap_or_else(|_| String::new())
}

/// Ureq-Fehler ohne Leiter: Konfigurations- und Protokollfehler.
fn http_error(error: ureq::Error) -> Error {
    Error::LlmUnreachable {
        attempts: 1,
        cause: error.to_string(),
    }
}

/// `POST /chat/completions` Antwort.
#[derive(Deserialize)]
struct ChatJson {
    choices: Vec<ChoiceJson>,
}

/// Ein `choices[]`-Eintrag.
#[derive(Deserialize)]
struct ChoiceJson {
    message: Option<MessageJson>,
    finish_reason: Option<String>,
}

/// Ein `choices[].message`.
#[derive(Deserialize)]
struct MessageJson {
    content: Option<String>,
}

/// `GET /models`.
#[derive(Deserialize)]
struct ModelsJson {
    data: Vec<ModelJson>,
}

/// Ein `data[]`-Eintrag von `/models`.
#[derive(Deserialize)]
struct ModelJson {
    id: String,
}

/// Baut die Politur aus dem JSON — oder den typisierten Fehler.
fn parse_completion(body: &str) -> Result<String> {
    let json: ChatJson = parse_json(body, |message| Error::LlmMalformed { message })?;
    let Some(choice) = json.choices.into_iter().next() else {
        return Err(Error::LlmMalformed {
            message: "choices[] ist leer".to_owned(),
        });
    };
    if choice.finish_reason.as_deref() == Some("length") {
        // Die Ausgabe wurde an der Token-Obergrenze abgeschnitten: liefern
        // wäre Kürzen — und Kürzen ist nie (#6).
        return Err(Error::LlmTruncated);
    }
    let content = choice.message.and_then(|message| message.content);
    match content {
        Some(content) if !content.trim().is_empty() => Ok(content),
        _ => Err(Error::LlmEmpty),
    }
}

/// Meldet der Dienst eine überschrittene Kontextgrenze, die Meldung — sonst
/// `None`.
///
/// Erkannt wird der OpenAI-Fehlercode `context_length_exceeded` (und die
/// Ursachentexte anderer Dienste, soweit sie die Wörter „context length"
/// tragen); das ist absichtlich eng, damit ein beliebiger 400er nicht als
/// Kontexgrenze durchgeht.
fn context_too_large(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let error = value.get("error");
    let code = error
        .and_then(|error| error.get("code"))
        .and_then(|code| code.as_str())
        .unwrap_or_default();
    let message = error
        .and_then(|error| error.get("message"))
        .and_then(|message| message.as_str())
        .unwrap_or_default();
    if code.contains("context_length")
        || message.to_lowercase().contains("context length")
        || message.to_lowercase().contains("maximum context")
    {
        return Some(message.to_owned());
    }
    None
}

/// JSON parsen mit typisiertem Fehler statt Panics.
fn parse_json<T: serde::de::DeserializeOwned>(
    body: &str,
    error: impl FnOnce(String) -> Error,
) -> Result<T> {
    serde_json::from_str(body).map_err(|parse_error| error(parse_error.to_string()))
}
