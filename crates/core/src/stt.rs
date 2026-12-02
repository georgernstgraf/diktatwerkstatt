//! Der STT-Client: OpenAI-kompatible Transkription und die Naht-Verdrahtung.
//!
//! Das Feld spricht genau drei Wege: `POST {base}/audio/transcriptions`
//! (`verbose_json`, Wort-Zeitstempel), `POST {base}/chat/completions` (der
//! LLM-Client in `llm.rs`) und `GET {base}/models`.
//!
//! Fünf Regeln tragen das Modul (#6):
//!
//! - **Der Text entsteht aus `words[]`**, nicht aus dem `text`-Feld — das ist
//!   langfristig unzuverlässig segmentiert, und die Wort-Zeitstempel werden
//!   ohnehin für die Naht-Reparatur gebraucht. Beides leer gilt als Stille.
//! - **Die Retry-Leiter**: 3 Versuche, nur bei Netzfehler/5xx/429, Backoff
//!   1 s / 2 s. Für die Fragment-Transkription läuft **darüber** ein
//!   exponentieller Backoff bis Erfolg, mit Obergrenze als typisiertem
//!   Fehler — das Fragment bleibt derweil als `.wav` liegen.
//! - **400 mit `prompt`** ⇒ erneut ohne `prompt`, Prompts für die Restdauer
//!   der Sitzung abschalten. **400 mit `timestamp_granularities`** ⇒ erneut
//!   ohne.
//! - **Kein `language`-Parameter** — die Sprache kommt aus der Antwort.
//! - **Naht nur nach Q-Gate**: nur ein konditioniertes Fragment bekommt
//!   Pre-roll, Naht-Prompt und Echo-Trim (`audio::seam`); ein kahles bekommt
//!   keins von alledem.
//!
//! # Abkündigung (Ausbaustelle, kein eigener Mechanismus)
//!
//! OpenAI kündigt `whisper-1`/`gpt-4o-transcribe` zum 26.02.2027 ab; der
//! Nachfolger bietet einen eigenen `keywords`-Kanal statt des
//! `prompt`-Parameters. Der `prompt`-Kanal ist hier eine **austauschbare
//! Anhangstelle** (`whisper_prompt: Option<&str>` in
//! [`SttClient::transcribe`]), keine tragende Wand — ein späterer
//! `keywords`-Mechanismus kann ihn ablösen, ohne die Leiter oder die
//! Naht-Verdrahtung zu berühren.

use std::fs;
use std::thread::sleep;
use std::time::Duration;

use serde::Deserialize;
use ureq::unversioned::multipart::{Form, Part};

use crate::audio::fragmenter::Committed;
use crate::audio::pcm::{condition, wav_bytes, wav_samples};
use crate::audio::seam::{self, ECHO_MAX_TOKENS, PRE_ROLL_MS, PROMPT_MAX_CHARS};
use crate::error::{Error, Result};
use crate::fragments::WorkingDir;
use crate::secrets::SecretStore;

/// Abtastrate des STT-Uploads: 16 kHz mono, die Domäne des Kerns.
pub const STT_SAMPLE_RATE: u32 = 16_000;

/// Zeitbudget eines STT-Aufrufs (Vorschlag aus #6: 30 s).
pub const STT_TIMEOUT: Duration = Duration::from_secs(30);

/// Backoff der Retry-Leiter: der erste Wiederholungsversuch wartet 1×, der
/// zweite 2×. Tests setzen ihn auf `Duration::ZERO`.
pub const STT_BACKOFF: Duration = Duration::from_secs(1);

/// Länge der Retry-Leiter: 3 Versuche.
pub const STT_ATTEMPTS: u32 = 3;

/// Runden der Fragment-Transkription, bevor die Obergrenze zum typisierten
/// Fehler wird (je Runde läuft die Retry-Leiter).
pub const FRAGMENT_ATTEMPTS: u32 = 8;

/// Start des exponentiellen Fragment-Backoffs (verdoppelt je Runde, geklemmt
/// an [`FRAGMENT_BACKOFF_CAP`]). Tests setzen ihn auf `Duration::ZERO`.
pub const FRAGMENT_BACKOFF: Duration = Duration::from_secs(1);

/// Obergrenze des exponentiellen Fragment-Backoffs.
pub const FRAGMENT_BACKOFF_CAP: Duration = Duration::from_secs(64);

/// Endpunkt und Modell eines STT-Dienstes — Konstruktor-Parameter, kein
/// Parser (das Parsen einer Konfigurationsdatei gehört der Schale).
#[derive(Debug, Clone, PartialEq)]
pub struct SttConfig {
    /// OpenAI-kompatible Basis-URL **ohne** `/audio/transcriptions`.
    pub base_url: String,
    /// Modellname, z. B. `"whisper-large-v3"`.
    pub model: String,
    /// Name des API-Schlüssels im [`SecretStore`]; `None` sendet keinen
    /// `Authorization`-Header (lokale Dienste).
    pub api_key: Option<String>,
    /// Zeitbudget eines Aufrufs (Default [`STT_TIMEOUT`]).
    pub timeout: Duration,
    /// Backoff der Retry-Leiter (Default [`STT_BACKOFF`]; Tests: 0).
    pub backoff: Duration,
    /// Runden der Fragment-Transkription bis zur Obergrenze (Default
    /// [`FRAGMENT_ATTEMPTS`]).
    pub fragment_attempts: u32,
    /// Start des exponentiellen Fragment-Backoffs (Default
    /// [`FRAGMENT_BACKOFF`]; Tests: 0).
    pub fragment_backoff: Duration,
    /// Obergrenze des exponentiellen Fragment-Backoffs (Default
    /// [`FRAGMENT_BACKOFF_CAP`]).
    pub fragment_backoff_cap: Duration,
}

impl SttConfig {
    /// Endpunkt und Modell mit den Defaults; der Schlüssel bleibt aus.
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            timeout: STT_TIMEOUT,
            backoff: STT_BACKOFF,
            fragment_attempts: FRAGMENT_ATTEMPTS,
            fragment_backoff: FRAGMENT_BACKOFF,
            fragment_backoff_cap: FRAGMENT_BACKOFF_CAP,
        }
    }
}

/// Ein Wort mit seinen Zeitstempeln — das Rohmaterial der Naht-Reparatur.
#[derive(Debug, Clone, PartialEq)]
pub struct WordTiming {
    /// Das Wort, wie der Dienst es schreibt (Satzzeichen inklusive).
    pub word: String,
    /// Anfang in Sekunden.
    pub start: f64,
    /// Ende in Sekunden.
    pub end: f64,
}

/// Das Ergebnis einer Transkription.
#[derive(Debug, Clone, PartialEq)]
pub struct SttResponse {
    /// Der aus `words[]` rekonstruierte Text (je ein Leerzeichen zwischen den
    /// Wörtern). Stille ergibt einen leeren Text.
    pub text: String,
    /// Die Sprache aus der Antwort — gelesen, nie geraten.
    pub language: Option<String>,
    /// Die Wort-Zeitstempel aus `words[]`.
    pub words: Vec<WordTiming>,
}

/// Das Vorfragment im Speicher: Samples und Transkript.
///
/// Der Pre-roll wird daraus **im Speicher** geschnitten — dafür gibt es keine
/// Datei und kein I/O. Die Schale hält das zuletzt transkribierte Fragment
/// und reicht es an [`SttClient::transcribe_fragment`] weiter.
#[derive(Debug, Clone, PartialEq)]
pub struct FragmentContext {
    /// Die Samples des Vorfragments.
    pub samples: Vec<i16>,
    /// Das Transkript des Vorfragments.
    pub text: String,
}

/// Der STT-Client. Hält Endpunkt, Modell, Zeitbudget und den Sitzungszustand
/// der Prompts (`400` mit `prompt` schaltet sie für die Restdauer der
/// Sitzung ab).
pub struct SttClient {
    config: SttConfig,
    agent: ureq::Agent,
    prompts_enabled: bool,
}

impl SttClient {
    /// Nimmt die Konfiguration und baut den HTTP-Agenten (synchron, rustls,
    /// Zeitbudget `config.timeout`).
    pub fn new(config: SttConfig) -> Self {
        let agent = ureq::Agent::new_with_config(
            ureq::config::Config::builder()
                .http_status_as_error(false)
                .timeout_global(Some(config.timeout))
                .build(),
        );
        Self {
            config,
            agent,
            prompts_enabled: true,
        }
    }

    /// Die benutzte Konfiguration.
    pub fn config(&self) -> &SttConfig {
        &self.config
    }

    /// Werden Whisper-Prompts noch gesendet? `400` mit `prompt` schaltet sie
    /// für die Restdauer der Sitzung ab (#6).
    pub fn prompts_enabled(&self) -> bool {
        self.prompts_enabled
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
            return Err(Error::SttStatus {
                status,
                message: body,
            });
        }
        let models: ModelsJson = parse_json(&body, |message| Error::SttMalformed { message })?;
        Ok(models.data.into_iter().map(|model| model.id).collect())
    }

    /// Transkribiert Samples: Upload-Konditionierung (`condition`), dann
    /// `POST {base}/audio/transcriptions` mit `verbose_json` und
    /// Wort-Zeitstempeln, dann Text aus `words[]`.
    ///
    /// Ein Whisper-Prompt (`whisper_prompt`) wird nur gesendet, solange die
    /// Prompts der Sitzung nicht abgeschaltet sind. Die Retry-Leiter
    /// (Netzfehler/5xx/429, 3 Versuche, Backoff 1 s/2 s) läuft hier; die
    /// 400-Fallbacks (ohne `prompt`, ohne `timestamp_granularities`) sind
    /// eigene, sofortige Wiederholungen.
    pub fn transcribe(
        &mut self,
        secrets: &dyn SecretStore,
        samples: &[i16],
        sample_rate: u32,
        whisper_prompt: Option<&str>,
    ) -> Result<SttResponse> {
        let bearer = self.bearer(secrets)?;
        let wav = wav_bytes(&condition(samples, sample_rate), sample_rate);

        let mut send_prompt = whisper_prompt.filter(|_| self.prompts_enabled);
        let mut granularities = true;
        let mut attempt = 0_u32;
        loop {
            attempt += 1;
            let mut form = Form::new()
                .text("model", &self.config.model)
                .text("response_format", "verbose_json");
            if granularities {
                form = form.text("timestamp_granularities[]", "word");
            }
            if let Some(prompt) = send_prompt {
                form = form.text("prompt", prompt);
            }
            form = form.part("file", audio_wav_part(&wav));

            let request = self
                .agent
                .post(format!("{}/audio/transcriptions", self.config.base_url));
            let request = match &bearer {
                Some(token) => request.header("authorization", token),
                None => request,
            };
            match request.send(form) {
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    let body = body_string(&mut response);
                    if (200..300).contains(&status) {
                        return parse_transcription(&body);
                    }
                    if status == 400 {
                        if send_prompt.take().is_some() {
                            // 400 mit prompt ⇒ erneut ohne; für die Restdauer
                            // der Sitzung abschalten (#6).
                            self.prompts_enabled = false;
                            continue;
                        }
                        if granularities {
                            granularities = false;
                            continue;
                        }
                        return Err(Error::SttStatus {
                            status,
                            message: body,
                        });
                    }
                    if status == 429 || (500..600).contains(&status) {
                        if attempt >= STT_ATTEMPTS {
                            return Err(Error::SttOverloaded {
                                status,
                                attempts: attempt,
                            });
                        }
                        sleep(self.config.backoff * attempt);
                        continue;
                    }
                    return Err(Error::SttStatus {
                        status,
                        message: body,
                    });
                }
                Err(error) => {
                    if !matches!(error, ureq::Error::Io(_) | ureq::Error::Timeout(_)) {
                        return Err(Error::SttUnreachable {
                            attempts: 1,
                            cause: error.to_string(),
                        });
                    }
                    if attempt >= STT_ATTEMPTS {
                        return Err(Error::SttUnreachable {
                            attempts: attempt,
                            cause: error.to_string(),
                        });
                    }
                    sleep(self.config.backoff * attempt);
                }
            }
        }
    }

    /// Transkribiert ein committetes Fragment inklusive Naht-Logik und legt
    /// `NNN.txt` ab — der eine Aufruf, den die Schale pro Fragment tut.
    ///
    /// Der Ablauf (#6, Naht-Verdrahtung aus #5):
    ///
    /// 1. `NNN.wav` aus dem Arbeitsverzeichnis lesen.
    /// 2. [`Committed::stitched`] entscheidet: nur eine konditionierte Naht
    ///    bekommt Pre-roll ([`seam::upload`] aus den **Speicher**-Samples des
    ///    Vorfragments), Naht-Prompt ([`seam::prompt`], ≤ 96 Zeichen) und
    ///    **nach** der Antwort Echo-Trim ([`seam::trim_echo`], ≤ 8 Token).
    ///    Ein kahler Fragmentanfang bekommt keins von alledem.
    /// 3. [`SttClient::transcribe`] (konditioniert den Upload, fährt die
    ///    Retry-Leiter).
    /// 4. `NNN.txt` schreiben und `NNN.wav` löschen — Invariante 2, Text vor
    ///    Audio. Erst danach gilt das Fragment als erledigt.
    ///
    /// Netzfehler/5xx/429 halten das Fragment in der Schleife:
    /// exponentieller Backoff bis Erfolg, Obergrenze
    /// [`SttConfig::fragment_attempts`] Runden ⇒ [`Error::FragmentExhausted`],
    /// die `.wav` bleibt liegen. Nicht wiederholbare Fehler (etwa 401) kommen
    /// sofort zurück; auch dann bleibt die `.wav` liegen.
    pub fn transcribe_fragment(
        &mut self,
        secrets: &dyn SecretStore,
        dir: &WorkingDir,
        committed: &Committed,
        previous: Option<&FragmentContext>,
    ) -> Result<String> {
        let fragment = wav_samples(&fs::read(dir.audio_path(committed.number)?)?)?;
        let stitched = committed.stitched;

        let (audio, whisper_prompt, previous_text) = if stitched {
            let previous = previous.ok_or(Error::SeamMissingPrevious {
                number: committed.number,
            })?;
            let pre_roll_samples = PRE_ROLL_MS as usize * STT_SAMPLE_RATE as usize / 1_000;
            let audio = seam::upload(&previous.samples, &fragment, true, pre_roll_samples);
            let whisper_prompt = seam::prompt(&previous.text, PROMPT_MAX_CHARS);
            (audio, whisper_prompt, Some(previous.text.as_str()))
        } else {
            // Kahl gebliebene Naht: kein Pre-roll, kein Prompt — und unten
            // auch kein Echo-Trim.
            (fragment, None, None)
        };

        let mut round = 0_u32;
        loop {
            round += 1;
            match self.transcribe(secrets, &audio, STT_SAMPLE_RATE, whisper_prompt.as_deref()) {
                Ok(response) => {
                    let text = match previous_text {
                        // Echo-Trim erst nach der Antwort — gegen die Wörter,
                        // die der Pre-roll doppelt hörte.
                        Some(previous_text) => {
                            seam::trim_echo(&response.text, previous_text, ECHO_MAX_TOKENS).0
                        }
                        None => response.text,
                    };
                    dir.transcribe(committed.number, &text)?;
                    return Ok(text);
                }
                Err(Error::SttUnreachable { .. } | Error::SttOverloaded { .. }) => {
                    if round >= self.config.fragment_attempts {
                        return Err(Error::FragmentExhausted {
                            number: committed.number,
                            attempts: round,
                        });
                    }
                    let factor = 1_u32 << (round - 1).min(16);
                    let backoff = (self.config.fragment_backoff.saturating_mul(factor))
                        .min(self.config.fragment_backoff_cap);
                    sleep(backoff);
                }
                Err(error) => return Err(error),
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

/// Eine `audio/wav`-Anhangstelle für das Multipart-Formular.
fn audio_wav_part(wav: &[u8]) -> Part<'_> {
    // "audio/wav" ist eine Konstante und immer gültig; ein Misserfolg wäre
    // ein Programmierfehler an dieser Stelle, kein Aufruferfehler.
    Part::bytes(wav)
        .file_name("fragment.wav")
        .mime_str("audio/wav")
        .expect("audio/wav ist ein gültiger MIME-Typ")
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
    Error::SttUnreachable {
        attempts: 1,
        cause: error.to_string(),
    }
}

/// `verbose_json` der Transkription — `text` wird gelesen, aber nicht
/// verwendet; über es zu stolpern wäre kein Fehler (es darf fehlen).
#[derive(Deserialize)]
struct TranscriptionJson {
    text: Option<String>,
    language: Option<String>,
    words: Option<Vec<WordJson>>,
}

/// Ein `words[]`-Eintrag; `start`/`end` fehlen bei manchen Diensten.
#[derive(Deserialize)]
struct WordJson {
    word: String,
    start: Option<f64>,
    end: Option<f64>,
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

/// Baut die Antwort aus dem JSON: Text aus `words[]`, Sprache aus dem Feld.
fn parse_transcription(body: &str) -> Result<SttResponse> {
    let json: TranscriptionJson = parse_json(body, |message| Error::SttMalformed { message })?;
    let words = json.words.unwrap_or_default();
    let claimed = json.text.unwrap_or_default();

    if words.is_empty() {
        if claimed.trim().is_empty() {
            // Stille: ein leeres Fragment ist kein Fehler.
            return Ok(SttResponse {
                text: String::new(),
                language: json.language,
                words: Vec::new(),
            });
        }
        return Err(Error::WordsMissing {
            chars: claimed.chars().count(),
        });
    }

    // Rekonstruktion aus words[]: je ein Leerzeichen, Wortränder getrimmt
    // (Whisper hängt führende Leerzeichen in die Token).
    let text = words
        .iter()
        .map(|word| word.word.trim())
        .collect::<Vec<_>>()
        .join(" ");
    let timings = words
        .into_iter()
        .map(|word| WordTiming {
            word: word.word.trim().to_owned(),
            start: word.start.unwrap_or_default(),
            end: word.end.unwrap_or_default(),
        })
        .collect();
    Ok(SttResponse {
        text,
        language: json.language,
        words: timings,
    })
}

/// JSON parsen mit typisiertem Fehler statt Panics.
fn parse_json<T: serde::de::DeserializeOwned>(
    body: &str,
    error: impl FnOnce(String) -> Error,
) -> Result<T> {
    serde_json::from_str(body).map_err(|parse_error| error(parse_error.to_string()))
}
