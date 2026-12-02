//! Tests für den STT- und LLM-Client (#6) — alle gegen den lokalen Mock.
//!
//! Kein Test braucht echtes Netz: der Mini-HTTP-Server horcht auf
//! 127.0.0.1, `cargo test` bleibt hardware- und netzfrei. Die Backoffs
//! stehen auf `Duration::ZERO`; kein Test trödelt mit `sleep`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use diktatwerkstatt_core::{
    Committed, Error, FragmentContext, LLM_PRESETS, LlmClient, LlmConfig, Result, STT_PRESETS,
    SecretStore, SttClient, SttConfig, WorkingDir, wav_bytes, wav_samples,
};
use serde_json::{Value, json};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fake-Schlüsselspeicher

/// Ein Fake-Schlüsselspeicher —get/set im Gedächtnis, ohne Plattform.
#[derive(Default)]
struct FakeStore {
    keys: Mutex<BTreeMap<String, String>>,
}

impl SecretStore for FakeStore {
    fn get(&self, name: &str) -> Result<String> {
        self.keys
            .lock()
            .expect("FakeStore-Zugriff")
            .get(name)
            .cloned()
            .ok_or_else(|| Error::secret_missing(name))
    }

    fn set(&self, name: &str, value: &str) -> Result<()> {
        self.keys
            .lock()
            .expect("FakeStore-Zugriff")
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Mini-HTTP-Mock auf 127.0.0.1

/// Eine aufgenommene Anfrage (header, Body, alles klein gehalten).
#[derive(Clone)]
struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Req {
    /// Der Wert eines Headers (Namen klein geschrieben), wenn vorhanden.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Die Werte eines Multipart-Felds als String.
    fn form_values(&self, name: &str) -> Vec<String> {
        multipart_parts(self)
            .iter()
            .filter(|(field, _)| field == name)
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .collect()
    }

    /// Die Bytes der Dateianhangstelle `file`.
    fn file_bytes(&self) -> Vec<u8> {
        multipart_parts(self)
            .into_iter()
            .find(|(field, _)| field == "file")
            .map(|(_, bytes)| bytes)
            .unwrap_or_default()
    }

    /// Der Body als JSON (Null bei Müll).
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// Eine Mock-Antwort.
struct MockResponse {
    status: u16,
    body: Vec<u8>,
    delay: Option<Duration>,
}

impl MockResponse {
    /// Eine JSON-Antwort mit Status.
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            body: value.to_string().into_bytes(),
            delay: None,
        }
    }
}

type Handler = Arc<dyn Fn(&Req) -> MockResponse + Send + Sync>;

/// Der Mock-Server: ein Thread für `accept`, einer je Verbindung, keep-alive.
struct MockServer {
    port: u16,
    requests: Arc<Mutex<Vec<Req>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    /// Startet den Mock mit dem Handler.
    fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("Loopback zu binden");
        listener
            .set_nonblocking(true)
            .expect("Nonblocking zu schalten");
        let port = listener.local_addr().expect("lokale Adresse").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_requests = Arc::clone(&requests);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handler = Arc::clone(&handler);
                        let requests = Arc::clone(&thread_requests);
                        thread::spawn(move || serve_connection(stream, handler, requests));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    /// Basis-URL des Mocks.
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    /// Alle bisher aufgenommenen Anfragen.
    fn requests(&self) -> Vec<Req> {
        self.requests.lock().expect("Anfrageliste").clone()
    }

    /// Die Zahl bisheriger Anfragen.
    fn count(&self) -> usize {
        self.requests.lock().expect("Anfrageliste").len()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Bedient eine Verbindung: Anfrage für Anfrage, bis der Client schließt.
fn serve_connection(stream: TcpStream, handler: Handler, requests: Arc<Mutex<Vec<Req>>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(clone) => clone,
        Err(_) => return,
    });
    let mut writer = stream;

    loop {
        let mut request_line = String::new();
        match reader.read_line(&mut request_line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if request_line.trim().is_empty() {
            continue;
        }
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_owned();
        let path = parts.next().unwrap_or_default().to_owned();

        let mut headers = Vec::new();
        loop {
            let mut header_line = String::new();
            match reader.read_line(&mut header_line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let header = header_line.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':') {
                headers.push((name.trim().to_lowercase(), value.trim().to_owned()));
            }
        }

        let chunked = headers
            .iter()
            .any(|(name, value)| name == "transfer-encoding" && value.contains("chunked"));
        let body = if chunked {
            read_chunked(&mut reader)
        } else {
            let length: usize = headers
                .iter()
                .find(|(name, _)| name == "content-length")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(0);
            read_exact(&mut reader, length)
        };

        let request = Req {
            method,
            path,
            headers,
            body,
        };
        requests.lock().expect("Anfrageliste").push(request.clone());
        let response = handler(&request);
        if let Some(delay) = response.delay {
            thread::sleep(delay);
        }

        let reason = match response.status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            _ => "",
        };
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            response.status,
            reason,
            response.body.len()
        );
        if writer.write_all(head.as_bytes()).is_err() {
            return;
        }
        if writer.write_all(&response.body).is_err() {
            return;
        }
    }
}

/// Liest exakt `length` Bytes (leer bei Überhang-Versuchen des Clients).
fn read_exact(reader: &mut BufReader<TcpStream>, length: usize) -> Vec<u8> {
    let mut body = vec![0_u8; length];
    if reader.read_exact(&mut body).is_err() {
        return Vec::new();
    }
    body
}

/// Liest einen chunked-Body bis zum Null-Chunk.
fn read_chunked(reader: &mut BufReader<TcpStream>) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).is_err() {
            return body;
        }
        let size = usize::from_str_radix(size_line.trim(), 16).unwrap_or(0);
        body.extend(read_exact(reader, size));
        let _ = read_exact(reader, 2); // CRLF hinter dem Chunk
        if size == 0 {
            return body;
        }
    }
}

/// Die (name, bytes)-Paare eines Multipart-Bodys.
fn multipart_parts(request: &Req) -> Vec<(String, Vec<u8>)> {
    let content_type = request.header("content-type").unwrap_or_default();
    let Some(boundary) = content_type.split("boundary=").nth(1) else {
        return Vec::new();
    };
    let boundary = boundary.trim().trim_matches('"');
    let separator = format!("--{boundary}").into_bytes();

    let mut positions = Vec::new();
    let mut offset = 0;
    while let Some(position) = find(&request.body[offset..], &separator) {
        positions.push(offset + position);
        offset += position + separator.len();
    }

    let mut parts = Vec::new();
    for pair in positions.windows(2) {
        let start = pair[0] + separator.len();
        let end = pair[1];
        let mut section = &request.body[start..end];
        if section.starts_with(b"\r\n") {
            section = &section[2..];
        }
        if section.ends_with(b"\r\n") {
            section = &section[..section.len() - 2];
        }
        let Some(split) = find(section, b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&section[..split]).into_owned();
        let content = section[split + 4..].to_vec();
        let name = head.lines().find_map(|line| {
            let lowered = line.to_lowercase();
            if !lowered.starts_with("content-disposition:") {
                return None;
            }
            line.split("name=\"")
                .nth(1)?
                .split('"')
                .next()
                .map(str::to_owned)
        });
        if let Some(name) = name {
            parts.push((name, content));
        }
    }
    parts
}

/// Nicht überlappende Suche — Position des ersten Vorkommens.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ---------------------------------------------------------------------------
// Test-Helfer

/// Eine STT-Konfiguration gegen den Mock: Backoffs aus, Zeit großzügig.
fn stt_config(base_url: &str, api_key: Option<&str>) -> SttConfig {
    let mut config = SttConfig::new(base_url, "whisper-large-v3");
    config.api_key = api_key.map(str::to_owned);
    config.backoff = Duration::ZERO;
    config.fragment_backoff = Duration::ZERO;
    config.timeout = Duration::from_secs(10);
    config
}

/// Eine LLM-Konfiguration gegen den Mock: Backoffs aus, Zeit großzügig.
fn llm_config(base_url: &str, api_key: Option<&str>) -> LlmConfig {
    let mut config = LlmConfig::new(base_url, "politur-modell");
    config.api_key = api_key.map(str::to_owned);
    config.backoff = Duration::ZERO;
    config.timeout = Duration::from_secs(10);
    config
}

/// Eine `verbose_json`-Antwort mit Wort-Zeitstempeln.
fn transcription(words: &[&str], text: &str, language: Option<&str>) -> Value {
    json!({
        "text": text,
        "language": language,
        "words": words
            .iter()
            .enumerate()
            .map(|(index, word)| {
                json!({"word": word, "start": index as f64, "end": index as f64 + 0.4})
            })
            .collect::<Vec<_>>(),
    })
}

/// Ein committetes Fragment.
fn committed(number: u32, stitched: bool) -> Committed {
    Committed {
        number,
        path: PathBuf::new(), // transcribe_fragment liest über das Arbeitsverzeichnis
        start_sample: 0,
        end_sample: 0,
        quality: None,
        forced: false,
        stitched,
        cut: None,
    }
}

/// Legt `NNN.wav` mit Stille-Samples im Arbeitsverzeichnis ab.
fn stage_fragment(dir: &WorkingDir, number: u32, samples: usize) {
    dir.create().expect("Arbeitsverzeichnis");
    dir.stage_audio(number, &wav_bytes(&vec![0_i16; samples], 16_000))
        .expect("Fragment ablegen");
}

/// Ein vorbereitetes Arbeitsverzeichnis in einem Tempdir.
fn working_dir() -> (TempDir, WorkingDir) {
    let temp = TempDir::new().expect("Tempdir");
    let dir = WorkingDir::new(temp.path().join("arbeit"));
    dir.create().expect("Arbeitsverzeichnis");
    (temp, dir)
}

// ---------------------------------------------------------------------------
// STT: Rekonstruktion und Antwortform

#[test]
fn stt_rekonstruiert_text_aus_words_nicht_aus_text_feld() {
    let mock = MockServer::start(Arc::new(|req: &Req| {
        // `language` darf der Kern nie senden (#6): patzig antworten, wenn
        // er es doch tut.
        if req.form_values("language").is_empty() {
            MockResponse::json(
                200,
                transcription(&["Hallo,", "Welt."], "GANZ ANDERS", Some("german")),
            )
        } else {
            MockResponse::json(400, json!({"error": {"message": "language? nie!"}}))
        }
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "schluessel-1").expect("Schlüssel setzen");

    let response = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect("Transkription");

    // Das text-Feld lügt absichtlich: nur words[] zählt.
    assert_eq!(response.text, "Hallo, Welt.");
    assert_eq!(response.language.as_deref(), Some("german"));
    assert_eq!(response.words.len(), 2);
    assert_eq!(response.words[0].word, "Hallo,");
    assert_eq!(response.words[0].start, 0.0);
    assert!(
        mock.requests()[0]
            .header("authorization")
            .is_some_and(|value| value == "Bearer schluessel-1")
    );
}

#[test]
fn stt_stille_ohne_words_ist_kein_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, transcription(&[], "", None))
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let response = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect("Stille ist kein Fehler");
    assert_eq!(response.text, "");
}

#[test]
fn stt_leere_words_mit_text_ist_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, transcription(&[], "behaupteter Text", None))
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect_err("words[] fehlt");
    assert!(matches!(error, Error::WordsMissing { .. }));
    assert!(error.to_string().contains("words[]"));
}

#[test]
fn stt_fehlendes_words_feld_mit_text_ist_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(
            200,
            json!({"text": "behaupteter Text", "language": "german"}),
        )
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect_err("words[] fehlt");
    assert!(matches!(error, Error::WordsMissing { .. }));
}

#[test]
fn stt_unverstaendliche_antwort_ist_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| MockResponse::json(200, Value::Null)));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect_err("kein JSON");
    assert!(matches!(error, Error::SttMalformed { .. }));
}

// ---------------------------------------------------------------------------
// STT: 400-Fallbacks

#[test]
fn stt_vierhundert_mit_prompt_faellt_ohne_prompt_zurueck() {
    let mock = MockServer::start(Arc::new(|req: &Req| {
        if req.form_values("prompt").is_empty() {
            MockResponse::json(200, transcription(&["eins", "zwei"], "x", None))
        } else {
            MockResponse::json(400, json!({"error": {"message": "prompt nicht erlaubt"}}))
        }
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    // Erster Aufruf: mit Prompt ⇒ 400 ⇒ nochmal ohne ⇒ Erfolg.
    let response = client
        .transcribe(&store, &[0_i16; 160], 16_000, Some("Fachwort"))
        .expect("Fallback ohne Prompt");
    assert_eq!(response.text, "eins zwei");
    assert!(
        !client.prompts_enabled(),
        "Prompts sind für die Sitzung aus"
    );

    // Zweiter Aufruf: Prompt wird gar nicht mehr gesendet.
    client
        .transcribe(&store, &[0_i16; 160], 16_000, Some("Fachwort"))
        .expect("zweiter Aufruf");
    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].form_values("prompt"), vec!["Fachwort"]);
    assert!(requests[1].form_values("prompt").is_empty());
    assert!(requests[2].form_values("prompt").is_empty());
}

#[test]
fn stt_vierhundert_mit_granularities_faellt_ohne_zurueck() {
    let mock = MockServer::start(Arc::new(|req: &Req| {
        if req.form_values("timestamp_granularities[]").is_empty() {
            MockResponse::json(200, transcription(&["eins"], "x", None))
        } else {
            MockResponse::json(
                400,
                json!({"error": {"message": "granularities nicht erlaubt"}}),
            )
        }
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let response = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect("Fallback ohne granularities");
    assert_eq!(response.text, "eins");
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].form_values("timestamp_granularities[]"),
        vec!["word"]
    );
    assert!(
        requests[1]
            .form_values("timestamp_granularities[]")
            .is_empty()
    );
    // Ein granularities-Fallback schaltet die Prompts nicht aus.
    assert!(client.prompts_enabled());
}

#[test]
fn stt_vierhundert_ohne_fallback_ist_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(400, json!({"error": {"message": "bad model"}}))
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect_err("bleibt 400");
    assert!(matches!(error, Error::SttStatus { status: 400, .. }));
    assert!(error.to_string().contains("bad model"));
    assert_eq!(
        mock.count(),
        2,
        "prompt-Fallback entfällt, granularities einmal"
    );
}

// ---------------------------------------------------------------------------
// STT: Retry-Leiter

#[test]
fn stt_vierhundertneunundzwanzig_nach_leiter_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(429, json!({"error": {"message": "slow down"}}))
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect_err("immer 429");
    assert!(matches!(
        error,
        Error::SttOverloaded {
            attempts: 3,
            status: 429
        }
    ));
    assert_eq!(mock.count(), 3);
}

#[test]
fn stt_vierhundertneunundzwanzig_dann_erfolg() {
    let seen = Arc::new(Mutex::new(0));
    let mock = MockServer::start(Arc::new(move |_: &Req| {
        let mut count = seen.lock().expect("Zähler");
        *count += 1;
        if *count == 1 {
            MockResponse::json(429, json!({}))
        } else {
            MockResponse::json(200, transcription(&["nach", "Wiederholung"], "x", None))
        }
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let response = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect("zweiter Versuch klappt");
    assert_eq!(response.text, "nach Wiederholung");
    assert_eq!(mock.count(), 2);
}

#[test]
fn stt_fuenfhundert_dann_erfolg() {
    let seen = Arc::new(Mutex::new(0));
    let mock = MockServer::start(Arc::new(move |_: &Req| {
        let mut count = seen.lock().expect("Zähler");
        *count += 1;
        if *count <= 2 {
            MockResponse::json(500, json!({}))
        } else {
            MockResponse::json(200, transcription(&["dritter", "Versuch"], "x", None))
        }
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let response = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect("Leiter trägt");
    assert_eq!(response.text, "dritter Versuch");
    assert_eq!(mock.count(), 3);
}

#[test]
fn stt_timeout_nach_leiter_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| MockResponse {
        status: 200,
        body: b"{}".to_vec(),
        delay: Some(Duration::from_millis(200)),
    }));
    let store = FakeStore::default();
    let mut config = stt_config(&mock.url(), Some("test"));
    config.timeout = Duration::from_millis(30);
    let mut client = SttClient::new(config);
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect_err("Timeout");
    assert!(matches!(error, Error::SttUnreachable { attempts: 3, .. }));
    assert_eq!(mock.count(), 3);
}

// ---------------------------------------------------------------------------
// STT: Schlüssel und /models

#[test]
fn stt_fehlender_schluessel_ist_fehler_mit_anleitung() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, transcription(&["nie", "erreicht"], "x", None))
    }));
    let store = FakeStore::default(); // bleibt leer
    let mut client = SttClient::new(stt_config(&mock.url(), Some("fehlt")));

    let error = client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect_err("Schlüssel fehlt");
    assert!(matches!(error, Error::SecretMissing { .. }));
    assert!(error.to_string().contains("Schlüsselverwaltung"));
    assert_eq!(mock.count(), 0, "ohne Schlüssel geht kein Aufruf raus");
}

#[test]
fn stt_ohne_schluesselnamen_kein_authorization_header() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, transcription(&["lokal"], "x", None))
    }));
    let store = FakeStore::default();
    let mut client = SttClient::new(stt_config(&mock.url(), None));

    client
        .transcribe(&store, &[0_i16; 160], 16_000, None)
        .expect("lokaler Dienst braucht keinen Schlüssel");
    assert!(mock.requests()[0].header("authorization").is_none());
}

#[test]
fn stt_models_liste() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(
            200,
            json!({"object": "list", "data": [{"id": "whisper-large-v3"}, {"id": "anderes"}]}),
        )
    }));
    let store = FakeStore::default();
    let client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let models = client.list_models(&store).expect("Modelle");
    assert_eq!(
        models,
        vec!["whisper-large-v3".to_owned(), "anderes".to_owned()]
    );
    assert_eq!(mock.requests()[0].method, "GET");
    assert_eq!(mock.requests()[0].path, "/v1/models");
}

// ---------------------------------------------------------------------------
// STT: Fragment-Transkription und Naht-Verdrahtung

#[test]
fn fragment_kahl_ohne_naht() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, transcription(&["eins", "zwei"], "x", None))
    }));
    let store = FakeStore::default();
    let (_temp, dir) = working_dir();
    stage_fragment(&dir, 1, 4_000);
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let text = client
        .transcribe_fragment(&store, &dir, &committed(1, false), None)
        .expect("Fragment ohne Naht");

    assert_eq!(text, "eins zwei");
    let request = &mock.requests()[0];
    assert!(
        request.form_values("prompt").is_empty(),
        "kahle Naht: kein Prompt"
    );
    let samples = wav_samples(&request.file_bytes()).expect("WAV im Upload");
    assert_eq!(samples.len(), 4_000, "kahle Naht: kein Pre-roll");
    assert!(dir.transcript_path(1).expect("txt-Pfad").exists());
    assert!(!dir.audio_path(1).expect("wav-Pfad").exists());
}

#[test]
fn fragment_mit_naht_pre_roll_prompt_und_echo_trim() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        // Der Dienst transkribiert Pre-roll und Prompt-Echo mit — genau der
        // Fall, für den trim_echo gebaut ist.
        MockResponse::json(
            200,
            transcription(
                &["besucht", "Der", "Vortrag", "begann", "pünktlich."],
                "x",
                None,
            ),
        )
    }));
    let store = FakeStore::default();
    let (_temp, dir) = working_dir();
    stage_fragment(&dir, 2, 4_000);
    let previous = FragmentContext {
        samples: vec![0_i16; 16_000],
        text: "Der Vortrag zum Thema Nanoröhren war gut besucht".to_owned(),
    };
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let text = client
        .transcribe_fragment(&store, &dir, &committed(2, true), Some(&previous))
        .expect("Fragment mit Naht");

    assert_eq!(text, "Der Vortrag begann pünktlich.", "Echo ist weg");
    let request = &mock.requests()[0];
    assert_eq!(
        request.form_values("prompt"),
        vec![previous.text.clone()],
        "Naht-Prompt ist das Transkript-Ende"
    );
    let samples = wav_samples(&request.file_bytes()).expect("WAV im Upload");
    assert_eq!(
        samples.len(),
        20_000,
        "Pre-roll (1 s) plus Fragment (0,25 s)"
    );
    assert!(dir.transcript_path(2).expect("txt-Pfad").exists());
    assert!(!dir.audio_path(2).expect("wav-Pfad").exists());
}

#[test]
fn fragment_naht_ohne_vorfragment_ist_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, transcription(&["nie", "erreicht"], "x", None))
    }));
    let store = FakeStore::default();
    let (_temp, dir) = working_dir();
    stage_fragment(&dir, 2, 4_000);
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe_fragment(&store, &dir, &committed(2, true), None)
        .expect_err("Vorfragment fehlt");
    assert!(matches!(
        error,
        Error::SeamMissingPrevious { number: 2, .. }
    ));
    assert_eq!(mock.count(), 0);
    assert!(
        dir.audio_path(2).expect("wav-Pfad").exists(),
        "wav bleibt liegen"
    );
}

#[test]
fn fragment_netzfehler_dann_erfolg() {
    let seen = Arc::new(Mutex::new(0));
    let mock = MockServer::start(Arc::new(move |_: &Req| {
        let mut count = seen.lock().expect("Zähler");
        *count += 1;
        if *count <= 4 {
            MockResponse::json(500, json!({}))
        } else {
            MockResponse::json(200, transcription(&["dann", "klappt", "es"], "x", None))
        }
    }));
    let store = FakeStore::default();
    let (_temp, dir) = working_dir();
    stage_fragment(&dir, 1, 4_000);
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let text = client
        .transcribe_fragment(&store, &dir, &committed(1, false), None)
        .expect("exponentielle Runde trägt");
    assert_eq!(text, "dann klappt es");
    assert!(
        mock.count() >= 5,
        "eine volle Leiter, dann die offene Runde"
    );
    assert!(dir.transcript_path(1).expect("txt-Pfad").exists());
    assert!(!dir.audio_path(1).expect("wav-Pfad").exists());
}

#[test]
fn fragment_obergrenze_laesst_wav_liegen() {
    let mock = MockServer::start(Arc::new(|_: &Req| MockResponse::json(500, json!({}))));
    let store = FakeStore::default();
    let (_temp, dir) = working_dir();
    stage_fragment(&dir, 1, 4_000);
    let mut config = stt_config(&mock.url(), Some("test"));
    config.fragment_attempts = 2;
    let mut client = SttClient::new(config);
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe_fragment(&store, &dir, &committed(1, false), None)
        .expect_err("Obergrenze");
    assert!(matches!(
        error,
        Error::FragmentExhausted {
            number: 1,
            attempts: 2
        }
    ));
    assert_eq!(mock.count(), 6, "zwei Runden à drei Leiter-Versuche");
    assert!(
        dir.audio_path(1).expect("wav-Pfad").exists(),
        "wav bleibt liegen"
    );
    assert!(!dir.transcript_path(1).expect("txt-Pfad").exists());
}

#[test]
fn fragment_unwiederholbarer_fehler_ohne_runden() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(401, json!({"error": {"message": "bad key"}}))
    }));
    let store = FakeStore::default();
    let (_temp, dir) = working_dir();
    stage_fragment(&dir, 1, 4_000);
    let mut client = SttClient::new(stt_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .transcribe_fragment(&store, &dir, &committed(1, false), None)
        .expect_err("401 ist kein Netzfehler");
    assert!(matches!(error, Error::SttStatus { status: 401, .. }));
    assert_eq!(mock.count(), 1, "keine Runde, keine Leiter");
    assert!(
        dir.audio_path(1).expect("wav-Pfad").exists(),
        "wav bleibt liegen"
    );
}

// ---------------------------------------------------------------------------
// LLM: ein Aufruf, nie kürzen

#[test]
fn llm_politur_ein_aufruf_ueber_das_ganze_transkript() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(
            200,
            json!({"choices": [{"message": {"role": "assistant", "content": "Polierter Text."}, "finish_reason": "stop"}]}),
        )
    }));
    let store = FakeStore::default();
    let mut client = LlmClient::new(llm_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let polished = client
        .polish(
            &store,
            "Systemanweisung.",
            "Useranweisung:",
            "Das rohe Transkript.",
        )
        .expect("Politur");

    assert_eq!(polished, "Polierter Text.");
    assert_eq!(mock.count(), 1, "genau ein Aufruf");
    let request = &mock.requests()[0];
    assert_eq!(request.path, "/v1/chat/completions");
    let body = request.json();
    assert_eq!(body["model"], "politur-modell");
    assert_eq!(body["stream"], false);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "Systemanweisung.");
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(
        body["messages"][1]["content"],
        "Useranweisung:\n\nDas rohe Transkript."
    );
    assert!(
        request
            .header("authorization")
            .is_some_and(|value| value == "Bearer wert")
    );
}

#[test]
fn llm_abgeschnittene_ausgabe_ist_fehler_nicht_text() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(
            200,
            json!({"choices": [{"message": {"role": "assistant", "content": "Halbes ge"}, "finish_reason": "length"}]}),
        )
    }));
    let store = FakeStore::default();
    let mut client = LlmClient::new(llm_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .polish(&store, "s", "u", "roh")
        .expect_err("abgeschnitten ist abgeschnitten");
    assert!(matches!(error, Error::LlmTruncated));
}

#[test]
fn llm_ueberschrittene_modellkapazitaet_ist_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(
            400,
            json!({"error": {"message": "This model's maximum context length is 4096 tokens.", "type": "invalid_request_error", "code": "context_length_exceeded"}}),
        )
    }));
    let store = FakeStore::default();
    let mut client = LlmClient::new(llm_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .polish(&store, "s", "u", "roh")
        .expect_err("zu groß ist zu groß");
    assert!(matches!(error, Error::LlmTooLarge { .. }));
    assert!(error.to_string().contains("kürzt nie"));
}

#[test]
fn llm_grosses_transkript_ein_aufruf_typisierter_fehler() {
    // ~20.000 Tokens: rund 100.000 Zeichen erfundener Text.
    let transcript: String = "Nanoröhre ".repeat(20_000);
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(
            400,
            json!({"error": {"message": "maximum context length exceeded", "code": "context_length_exceeded"}}),
        )
    }));
    let store = FakeStore::default();
    let mut client = LlmClient::new(llm_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .polish(&store, "s", "u", &transcript)
        .expect_err("nie kürzen, nie zerlegen");
    assert!(matches!(error, Error::LlmTooLarge { .. }));
    assert_eq!(mock.count(), 1, "ein Aufruf über das ganze Transkript");
    let content = mock.requests()[0].json()["messages"][1]["content"]
        .as_str()
        .expect("user content")
        .to_owned();
    assert_eq!(
        content,
        format!("u\n\n{transcript}"),
        "das Transkript kam ganz an"
    );
}

#[test]
fn llm_vierhundertneunundzwanzig_nach_leiter_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(429, json!({"error": {"message": "slow down"}}))
    }));
    let store = FakeStore::default();
    let mut client = LlmClient::new(llm_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .polish(&store, "s", "u", "roh")
        .expect_err("immer 429");
    assert!(matches!(
        error,
        Error::LlmOverloaded {
            attempts: 3,
            status: 429
        }
    ));
    assert_eq!(mock.count(), 3);
}

#[test]
fn llm_timeout_nach_leiter_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| MockResponse {
        status: 200,
        body: b"{}".to_vec(),
        delay: Some(Duration::from_millis(200)),
    }));
    let store = FakeStore::default();
    let mut config = llm_config(&mock.url(), Some("test"));
    config.timeout = Duration::from_millis(30);
    let mut client = LlmClient::new(config);
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client.polish(&store, "s", "u", "roh").expect_err("Timeout");
    assert!(matches!(error, Error::LlmUnreachable { attempts: 3, .. }));
    assert_eq!(mock.count(), 3);
}

#[test]
fn llm_leere_antwort_ist_fehler() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(
            200,
            json!({"choices": [{"message": {"content": ""}, "finish_reason": "stop"}]}),
        )
    }));
    let store = FakeStore::default();
    let mut client = LlmClient::new(llm_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let error = client
        .polish(&store, "s", "u", "roh")
        .expect_err("leere Antwort");
    assert!(matches!(error, Error::LlmEmpty));
}

#[test]
fn llm_fehlender_schluessel_ist_fehler_mit_anleitung() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, json!({"choices": []}))
    }));
    let store = FakeStore::default();
    let mut client = LlmClient::new(llm_config(&mock.url(), Some("fehlt")));

    let error = client
        .polish(&store, "s", "u", "roh")
        .expect_err("Schlüssel fehlt");
    assert!(matches!(error, Error::SecretMissing { .. }));
    assert!(error.to_string().contains("Schlüsselverwaltung"));
    assert_eq!(mock.count(), 0);
}

#[test]
fn llm_models_liste() {
    let mock = MockServer::start(Arc::new(|_: &Req| {
        MockResponse::json(200, json!({"data": [{"id": "politur-modell"}]}))
    }));
    let store = FakeStore::default();
    let client = LlmClient::new(llm_config(&mock.url(), Some("test")));
    store.set("test", "wert").expect("Schlüssel setzen");

    let models = client.list_models(&store).expect("Modelle");
    assert_eq!(models, vec!["politur-modell".to_owned()]);
    assert_eq!(mock.requests()[0].path, "/v1/models");
}

// ---------------------------------------------------------------------------
// Provider-Presets

#[test]
fn presets_sind_daten_und_oeffnen_lokale_dienste_ohne_schluessel() {
    let stt_names: Vec<_> = STT_PRESETS.iter().map(|preset| preset.name).collect();
    for wanted in ["Groq", "OpenAI", "Lokal"] {
        assert!(stt_names.contains(&wanted), "STT-Preset {wanted} fehlt");
    }
    for preset in STT_PRESETS {
        assert!(!preset.base_url.is_empty());
        assert!(!preset.model.is_empty());
    }

    let llm_names: Vec<_> = LLM_PRESETS.iter().map(|preset| preset.name).collect();
    for wanted in ["OpenAI", "Groq", "Ollama", "LM Studio"] {
        assert!(llm_names.contains(&wanted), "LLM-Preset {wanted} fehlt");
    }
    for preset in LLM_PRESETS {
        assert!(!preset.base_url.is_empty());
        if preset.name == "Ollama" || preset.name == "LM Studio" {
            assert!(
                preset.api_key.is_none(),
                "{} läuft ohne Schlüssel",
                preset.name
            );
        }
    }

    // Namen sind eindeutig — sonst taugt die Tabelle als Auswahl nicht.
    let mut sorted = llm_names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), llm_names.len());
}
