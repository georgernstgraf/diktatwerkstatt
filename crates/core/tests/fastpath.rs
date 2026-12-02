//! Tests für den Fast Path (#8) — Zustände, Lieferung, Einfüge-Politik,
//! Fähigkeits-Schnittstelle.
//!
//! Alles läuft mit Fakes: kein Fenster, keine Zwischenablage, kein Netz, keine
//! Hardware. Die Fähigkeitsleiter ist die Testsuite (E2): ein Satz mit
//! `{foreground_window: nein, insert_keystroke: nein}` ist Wayland, einer mit
//! `{ja, ja}` ist X11 oder Windows — derselbe Kern, zwei erwartete Verhalten.
//! Das Zwischenablage-Protokoll sammelt die zurückgegebenen Effekte; „die
//! Zwischenablage bleibt unberührt" heißt hier: kein `WriteClipboard` vor dem
//! Abschluss.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use diktatwerkstatt_core::{
    Capabilities, ClipboardEnvelope, ClipboardExclusion, DictationMode, Effect, Engine,
    EngineConfig, Error, Event, InsertKeystroke, InsertPolicy, Polish, PolishPrompts, Result,
    State, Store, Transcribe, TraySupport, View, WindowToken, WorkingDir,
};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fakes: Transkription, Politur, Zwischenablage-Protokoll

/// Der Zustand der Fake-Transkription — die Tests halten ihn über ein
/// `Arc<Mutex<…>>`, auch nachdem die Engine das Fake besitzt.
#[derive(Default)]
struct TranskriptState {
    /// Jeder Aufruf: (Fragmentnummer, konditionierte Naht?).
    calls: Vec<(u32, bool)>,
    /// Antwort je Aufruf; fehlt eine, ist das Fragment Stille (leerer Text).
    responses: Vec<String>,
    /// Ab diesem (1-basierten) Aufruf schlägt die Transkription fehl.
    fail_from: Option<usize>,
}

type TranskriptHandle = Arc<Mutex<TranskriptState>>;

/// Die Fake-Transkription — erfüllt den Vertrag des [`Transcribe`]-Traits:
/// `NNN.txt` vor dem Löschen der `.wav`, Text zurück.
struct FakeTranskription {
    state: TranskriptHandle,
}

impl Transcribe for FakeTranskription {
    fn transcribe_fragment(
        &mut self,
        dir: &WorkingDir,
        number: u32,
        stitched: bool,
    ) -> Result<String> {
        let mut state = self.state.lock().expect("Fake-Zustand");
        state.calls.push((number, stitched));
        if let Some(from) = state.fail_from
            && state.calls.len() >= from
        {
            return Err(Error::SttOverloaded {
                status: 500,
                attempts: 3,
            });
        }
        let text = state
            .responses
            .get(state.calls.len() - 1)
            .cloned()
            .unwrap_or_default();
        dir.transcribe(number, &text)
            .expect("Fake: NNN.txt schreiben");
        Ok(text)
    }
}

/// Der Zustand der Fake-Politur.
#[derive(Default)]
struct PoliturState {
    /// Jeder Aufruf: (System-Prompt, User-Prompt, Rohtext).
    calls: Vec<(String, String, String)>,
    /// Die Antwort; [`None`] nimmt den Standardtext.
    response: Option<String>,
    /// Scheitern statt antworten.
    fail: bool,
}

type PoliturHandle = Arc<Mutex<PoliturState>>;

/// Die Fake-Politur — ein Aufruf, zeichnet die Prompts auf.
struct FakePolitur {
    state: PoliturHandle,
}

impl Polish for FakePolitur {
    fn polish(&mut self, system_prompt: &str, user_prompt: &str, raw_text: &str) -> Result<String> {
        let mut state = self.state.lock().expect("Fake-Zustand");
        state.calls.push((
            system_prompt.to_owned(),
            user_prompt.to_owned(),
            raw_text.to_owned(),
        ));
        if state.fail {
            return Err(Error::LlmTruncated);
        }
        Ok(state
            .response
            .clone()
            .unwrap_or_else(|| "Standardpolitur.".to_owned()))
    }
}

/// Der Fähigkeitensatz, den die Wayland-Schale melden würde
/// (`docs/ai/DOMAIN.md`, „Gemessen je Kompositor").
fn wayland_faehigkeiten() -> Capabilities {
    Capabilities {
        global_hotkey: true,
        foreground_window: false,
        insert_keystroke: InsertKeystroke::No,
        clipboard_envelope: ClipboardEnvelope::HtmlFragment,
        clipboard_exclusion: ClipboardExclusion::None,
        tray: TraySupport::Basic,
        autostart: false,
        secret_storage: true,
        audio_host: "fake-alsa".to_owned(),
    }
}

/// Der Fähigkeitensatz, den X11 (oder Windows) melden würde.
fn x11_faehigkeiten() -> Capabilities {
    Capabilities {
        foreground_window: true,
        insert_keystroke: InsertKeystroke::Yes,
        ..wayland_faehigkeiten()
    }
}

/// Ein Aufbau: Engine mit In-Memory-Store, Fakes, Protokoll. `aufbau` hält
/// das Tempdir am Leben (das `audio/`-Wurzelverzeichnis liegt darin).
struct Aufbau {
    fluss: Fluss,
    transkript: TranskriptHandle,
    politur: PoliturHandle,
    _temp: TempDir,
}

/// Die Engine plus das Effekt-Protokoll: je `handle`-Aufruf ein Eintrag —
/// das ist die Fake-Zwischenablage und das Fake-Tray zugleich.
struct Fluss {
    engine: Engine,
    audio_root: PathBuf,
    protokoll: Vec<Vec<Effect>>,
}

impl Fluss {
    /// Ein Ereignis in die Engine; die Effekte ins Protokoll und zurück.
    fn event(&mut self, event: Event) -> Vec<Effect> {
        let effects = self.engine.handle(event).expect("Engine-Handle");
        self.protokoll.push(effects.clone());
        effects
    }

    /// Die Audioseite: `NNN.wav` ablegen, dann das Ereignis senden.
    fn fragment(&mut self, number: u32, stitched: bool) {
        let id = self.neueste_id();
        let dir = WorkingDir::new(self.audio_root.join(id.to_string()));
        dir.stage_audio(number, b"fake-wav")
            .expect("Fake: NNN.wav ablegen");
        self.event(Event::FragmentCommitted { number, stitched });
    }

    /// Rohe Diktat-Runde: Start, zwei Fragmente, Stopp, Abschluss.
    fn runde_roh(&mut self, start: Option<WindowToken>, stopp: Option<WindowToken>) {
        self.event(Event::DictateRaw { foreground: start });
        self.fragment(1, false);
        self.fragment(2, true);
        self.event(Event::DictateRaw { foreground: stopp });
        self.event(Event::AudioComplete);
    }

    /// Polierte Diktat-Runde über ein Fragment.
    fn runde_politiert(&mut self, start: Option<WindowToken>, stopp: Option<WindowToken>) {
        self.event(Event::DictatePolished { foreground: start });
        self.fragment(1, false);
        self.event(Event::DictatePolished { foreground: stopp });
        self.event(Event::AudioComplete);
    }

    /// Die neueste Diktat-Kennung.
    fn neueste_id(&mut self) -> i64 {
        self.engine.store().list(1).expect("FIFO lesen")[0].id
    }

    /// Alles, was die Zwischenablage bekommen hätte — in Reihenfolge.
    fn clipboard_writes(&self) -> Vec<(String, String)> {
        self.protokoll
            .iter()
            .flatten()
            .filter_map(|effect| match effect {
                Effect::WriteClipboard { html, text } => Some((html.clone(), text.clone())),
                _ => None,
            })
            .collect()
    }

    /// Wie oft eingefügt worden wäre.
    fn inserts(&self) -> usize {
        self.protokoll
            .iter()
            .flatten()
            .filter(|effect| matches!(effect, Effect::InsertKeystroke))
            .count()
    }
}

/// Engine mit Fakes aufsetzen; `polish` ist die Prompt-Auswahl.
fn aufbau(caps: Capabilities, policy: InsertPolicy, workbench: Option<WindowToken>) -> Aufbau {
    let temp = TempDir::new().expect("Tempdir");
    let store = Store::open_in_memory().expect("In-Memory-Store");
    let transkript: TranskriptHandle = Arc::new(Mutex::new(TranskriptState::default()));
    let politur: PoliturHandle = Arc::new(Mutex::new(PoliturState::default()));
    let config = EngineConfig {
        capabilities: caps,
        insert_after_dictation: policy,
        workbench_window: workbench,
        audio_root: temp.path().to_path_buf(),
        fifo_limit: 10,
        polish: Some(PolishPrompts {
            system: "Systemrolle.".to_owned(),
            user: "Politiere das:".to_owned(),
        }),
    };
    let engine = Engine::new(
        config,
        store,
        Box::new(FakeTranskription {
            state: Arc::clone(&transkript),
        }),
        Box::new(FakePolitur {
            state: Arc::clone(&politur),
        }),
    );
    Aufbau {
        fluss: Fluss {
            engine,
            audio_root: temp.path().to_path_buf(),
            protokoll: Vec::new(),
        },
        transkript,
        politur,
        _temp: temp,
    }
}

// ---------------------------------------------------------------------------
// Abnahme 1 und 2: ein Diktat ohne jedes Fenster, Zwischenablage unberührt

#[test]
fn vollstaendiges_diktat_ohne_fenster_liefert_genau_einmal() {
    let mut test = aufbau(wayland_faehigkeiten(), InsertPolicy::SameWindow, None);
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["Erster Satz.".to_owned(), "Zweiter Satz.".to_owned()];

    let start = test.fluss.event(Event::DictateRaw { foreground: None });
    assert!(matches!(
        start[0],
        Effect::StartRecording {
            mode: DictationMode::Raw
        }
    ));
    assert!(start.contains(&Effect::SetTray {
        state: State::Recording,
        blink: true
    }));

    // Fragmente werden während der Aufnahme sofort transkribiert — ohne
    // Effekt für die Schale.
    test.fluss.fragment(1, false);
    test.fluss.fragment(2, true);
    assert!(
        test.fluss.protokoll[2].is_empty(),
        "live Transkription braucht keinen Effekt"
    );
    assert_eq!(
        test.transkript.lock().expect("Fake-Zustand").calls.len(),
        2,
        "sofort, nicht erst beim Abschluss"
    );

    let stopp = test.fluss.event(Event::DictateRaw { foreground: None });
    assert!(stopp.contains(&Effect::StopRecording));
    assert!(stopp.contains(&Effect::SetTray {
        state: State::Transcribing,
        blink: false
    }));

    // Abnahme 2: vor dem Abschluss bleibt die Zwischenablage unberührt.
    for batch in &test.fluss.protokoll {
        assert!(
            !batch
                .iter()
                .any(|effect| matches!(effect, Effect::WriteClipboard { .. })),
            "kein WriteClipboard vor dem Abschluss"
        );
    }

    // Abschluss: genau ein WriteClipboard, richtige Payload, richtiger Tray.
    let abschluss = test.fluss.event(Event::AudioComplete);
    let writes = test.fluss.clipboard_writes();
    assert_eq!(writes.len(), 1, "genau einmal");
    // Verkettung ohne Trenner (Invariante 10); Rohtext als ein <p>, nur
    // maskiert — kein Markdown-Parsing.
    assert_eq!(writes[0].0, "<p>Erster Satz.Zweiter Satz.</p>");
    assert_eq!(writes[0].1, "Erster Satz.Zweiter Satz.");
    assert!(abschluss.contains(&Effect::SetTray {
        state: State::Ready,
        blink: false
    }));
    assert_eq!(test.fluss.inserts(), 0, "Wayland fügt nie ein");

    // Der Abschluss ist vollständig committet: Verzeichnis weg, Rohtext da.
    let diktat = test.fluss.engine.store().get(1).expect("Diktat");
    assert!(!diktat.is_open());
    assert_eq!(diktat.raw_text, "Erster Satz.Zweiter Satz.");
}

#[test]
fn rohtext_bleibt_reiner_text_kein_markdown() {
    // `#` und `*` im Rohtext sind Fassade: kein `deliver()`, nur Maskierung.
    let mut test = aufbau(wayland_faehigkeiten(), InsertPolicy::Never, None);
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["## Kopf & <b>kein</b> Markup *bleibt*".to_owned()];
    test.fluss.runde_roh(None, None);

    let writes = test.fluss.clipboard_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].0,
        "<p>## Kopf &amp; &lt;b&gt;kein&lt;/b&gt; Markup *bleibt*</p>"
    );
    assert_eq!(writes[0].1, "## Kopf & <b>kein</b> Markup *bleibt*");
}

// ---------------------------------------------------------------------------
// Abnahme 3: Wayland fügt nie ein, X11 nur beim selben Token

#[test]
fn wayland_fake_fuegt_nie_ein_und_liefert_immer() {
    let mut test = aufbau(
        wayland_faehigkeiten(),
        InsertPolicy::Always,
        Some(WindowToken::new(7)),
    );
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["eins".to_owned(), "zwei".to_owned()];
    // Die Schale schickte Tokens — die Fähigkeit gewinnt trotzdem.
    test.fluss
        .runde_roh(Some(WindowToken::new(1)), Some(WindowToken::new(1)));

    assert_eq!(test.fluss.inserts(), 0, "insert_keystroke: nein");
    assert_eq!(
        test.fluss.clipboard_writes().len(),
        1,
        "geliefert wird immer"
    );
}

#[test]
fn x11_same_window_fuegt_nur_beim_gleichen_token_ein() {
    let mut test = aufbau(
        x11_faehigkeiten(),
        InsertPolicy::SameWindow,
        Some(WindowToken::new(7)),
    );
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["eins".to_owned(), "zwei".to_owned(), "drei".to_owned()];

    let gleich = WindowToken::new(1);
    let anders = WindowToken::new(2);

    // Gleiches Fenster bei Start und Stopp: ein Einfügen.
    test.fluss.runde_roh(Some(gleich), Some(gleich));
    assert_eq!(test.fluss.inserts(), 1);
    assert_eq!(test.fluss.clipboard_writes().len(), 1);

    // Anderes Fenster beim Stopp: kein Einfügen — aber geliefert.
    test.fluss.runde_roh(Some(gleich), Some(anders));
    assert_eq!(test.fluss.inserts(), 1, "kein zweites Einfügen");
    assert_eq!(test.fluss.clipboard_writes().len(), 2, "immer geliefert");

    // Ohne Token (Plattform kennt das Fenster nicht): kein Einfügen.
    test.fluss.runde_roh(None, None);
    assert_eq!(
        test.fluss.inserts(),
        1,
        "ohne Token keine Einfüge-Entscheidung"
    );
}

#[test]
fn same_window_ohne_foreground_faellt_auf_never() {
    // Einfügen möglich, Vordergrundfenster aber **nicht** lesbar — selbst
    // gleiche Tokens degradieren zu `never`, nie zu `always`.
    let mut caps = x11_faehigkeiten();
    caps.foreground_window = false;
    let mut test = aufbau(caps, InsertPolicy::SameWindow, Some(WindowToken::new(7)));
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["eins".to_owned(), "zwei".to_owned()];
    let token = WindowToken::new(1);
    test.fluss.runde_roh(Some(token), Some(token));

    assert_eq!(test.fluss.inserts(), 0, "Degradation: same_window → never");
    assert_eq!(test.fluss.clipboard_writes().len(), 1, "geliefert bleibt");
}

// ---------------------------------------------------------------------------
// Abnahme 4: nie ins eigene Fenster, auch bei `always`

#[test]
fn eigenes_fenster_wird_nie_eingefuegt_auch_bei_always() {
    let workbench = WindowToken::new(7);
    let fremd = WindowToken::new(1);

    // `always` + eigenes Fenster: kein Einfügen.
    let mut test = aufbau(x11_faehigkeiten(), InsertPolicy::Always, Some(workbench));
    test.transkript.lock().expect("Fake-Zustand").responses = vec![
        "eins".to_owned(),
        "zwei".to_owned(),
        "drei".to_owned(),
        "vier".to_owned(),
    ];
    test.fluss.runde_roh(Some(workbench), Some(workbench));
    assert_eq!(test.fluss.inserts(), 0, "nie ins eigene Fenster");
    assert_eq!(test.fluss.clipboard_writes().len(), 1, "der Text bleibt da");

    // `always` + fremdes Fenster: ein Einfügen.
    test.fluss.runde_roh(Some(fremd), Some(fremd));
    assert_eq!(test.fluss.inserts(), 1);

    // `same_window` + eigenes Fenster (Start und Stopp gleich): ebenso nie.
    let mut zweit = aufbau(
        x11_faehigkeiten(),
        InsertPolicy::SameWindow,
        Some(workbench),
    );
    zweit.transkript.lock().expect("Fake-Zustand").responses =
        vec!["eins".to_owned(), "zwei".to_owned()];
    zweit.fluss.runde_roh(Some(workbench), Some(workbench));
    assert_eq!(zweit.fluss.inserts(), 0);
}

// ---------------------------------------------------------------------------
// Polierter Modus: Payload aus deliver(), Prompts, Tray

#[test]
fn poliert_liefert_deliver_payload_und_fuegt_beim_abschluss_ein() {
    let mut test = aufbau(
        x11_faehigkeiten(),
        InsertPolicy::SameWindow,
        Some(WindowToken::new(7)),
    );
    test.transkript.lock().expect("Fake-Zustand").responses = vec!["roh mit **fett**".to_owned()];
    test.politur.lock().expect("Fake-Zustand").response =
        Some("## Betreff\n\nSehr geehrte **Damen**.".to_owned());

    let token = WindowToken::new(1);
    test.fluss.runde_politiert(Some(token), Some(token));

    // Die Prompt-Auswahl wurde angewendet — ein Aufruf, ganzer Rohtext.
    let politur = test.politur.lock().expect("Fake-Zustand");
    assert_eq!(politur.calls.len(), 1);
    assert_eq!(
        politur.calls[0],
        (
            "Systemrolle.".to_owned(),
            "Politiere das:".to_owned(),
            "roh mit **fett**".to_owned()
        )
    );
    drop(politur);

    // Polierte Nutzlast aus deliver(): Überschrift und fett als Struktur.
    let writes = test.fluss.clipboard_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].0,
        "<h2>Betreff</h2>\n<p>Sehr geehrte <strong>Damen</strong>.</p>"
    );
    assert_eq!(writes[0].1, "Betreff\nSehr geehrte Damen.");
    assert_eq!(test.fluss.inserts(), 1, "Einfügen folgt dem Abschluss");

    // Slot gesetzt (Invarianten 7 und 8): Fenster und Zwischenablage halten
    // denselben Text.
    let diktat = test.fluss.engine.store().get(1).expect("Diktat");
    assert_eq!(
        diktat.polished_text.as_deref(),
        Some("## Betreff\n\nSehr geehrte **Damen**.")
    );
    assert!(!diktat.is_open());
}

// ---------------------------------------------------------------------------
// Abnahme 5: Politurfehler ⇒ Rohtext als Rückfall

#[test]
fn politurfehler_liefert_rohtext_als_rueckfall() {
    let mut test = aufbau(
        x11_faehigkeiten(),
        InsertPolicy::Always,
        Some(WindowToken::new(9)),
    );
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["Rohtext als Rückfall.".to_owned()];
    test.politur.lock().expect("Fake-Zustand").fail = true;

    test.fluss
        .runde_politiert(Some(WindowToken::new(1)), Some(WindowToken::new(1)));

    // Rohtext in die Zwischenablage — niemals Text wegwerfen.
    let writes = test.fluss.clipboard_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, "<p>Rohtext als Rückfall.</p>");
    assert_eq!(writes[0].1, "Rohtext als Rückfall.");

    // Fehlerzustand und Fensterhinweis — kein Einfügen (kein Abschluss).
    assert_eq!(test.fluss.inserts(), 0);
    let abschluss = test.fluss.protokoll.last().expect("Abschluss-Stapel");
    assert!(abschluss.contains(&Effect::SetTray {
        state: State::Fehler,
        blink: false
    }));
    assert!(abschluss.contains(&Effect::OpenWindow));
    assert!(
        test.fluss.engine.last_error().is_some(),
        "Handlungsanweisung fürs Fenster"
    );

    // Der Slot blieb leer, der Rohtext ist committet.
    let diktat = test.fluss.engine.store().get(1).expect("Diktat");
    assert_eq!(diktat.polished_text, None);
    assert!(!diktat.is_open());
    assert_eq!(diktat.raw_text, "Rohtext als Rückfall.");
}

#[test]
fn unlieferbares_politiertes_ist_rueckfall_nicht_reparatur() {
    // Das LLM liefert eine Tabelle — deliver() lehnt ab: typisierter Fehler
    // statt stiller Reparatur, Rohtext als Rückfall.
    let mut test = aufbau(x11_faehigkeiten(), InsertPolicy::Never, None);
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["Rohtext mit Tabelle daneben.".to_owned()];
    test.politur.lock().expect("Fake-Zustand").response =
        Some("| links | rechts |\n|---|---|".to_owned());

    test.fluss.runde_politiert(None, None);

    let writes = test.fluss.clipboard_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].1, "Rohtext mit Tabelle daneben.");
    assert!(
        test.fluss
            .engine
            .last_error()
            .is_some_and(|meldung| meldung.contains("Tabelle"))
    );
    let diktat = test.fluss.engine.store().get(1).expect("Diktat");
    // Der unlieferbare Text belegt den Slot nicht.
    assert_eq!(diktat.polished_text, None);
}

// ---------------------------------------------------------------------------
// Nur Stille: nichts in die Zwischenablage

#[test]
fn nur_stille_liefert_nichts_in_die_zwischenablage() {
    let mut test = aufbau(wayland_faehigkeiten(), InsertPolicy::Never, None);
    // Antworten leer — Stille (leere .txt je Fragment ist gültig).
    test.fluss.runde_roh(None, None);

    assert!(
        test.fluss.clipboard_writes().is_empty(),
        "nichts in die Zwischenablage"
    );
    let abschluss = test.fluss.protokoll.last().expect("Abschluss-Stapel");
    assert!(abschluss.contains(&Effect::SetTray {
        state: State::Ready,
        blink: false
    }));
    assert!(
        abschluss.contains(&Effect::OpenWindow),
        "Meldung im Fenster"
    );
    let diktat = test.fluss.engine.store().get(1).expect("Diktat");
    assert!(!diktat.is_open());
    assert_eq!(diktat.raw_text, "");
}

// ---------------------------------------------------------------------------
// Umschalter, Pause, Moduspaar

#[test]
fn pause_nur_wirklich_in_recording_und_paused() {
    let mut test = aufbau(wayland_faehigkeiten(), InsertPolicy::Never, None);

    // Im Leerlauf folgenlos.
    assert!(test.fluss.event(Event::TogglePause).is_empty());

    test.fluss.event(Event::DictateRaw { foreground: None });
    let pause = test.fluss.event(Event::TogglePause);
    assert!(pause.contains(&Effect::PauseRecording));
    assert!(pause.contains(&Effect::SetTray {
        state: State::Paused,
        blink: false
    }));

    // Nochmals pausieren heißt fortsetzen.
    let fort = test.fluss.event(Event::TogglePause);
    assert!(fort.contains(&Effect::ResumeRecording));
    assert!(fort.contains(&Effect::SetTray {
        state: State::Recording,
        blink: true
    }));

    // Stopp aus PAUSED; danach ist Pause wieder folgenlos.
    let stopp = test.fluss.event(Event::DictateRaw { foreground: None });
    assert!(stopp.contains(&Effect::StopRecording));
    assert!(test.fluss.event(Event::TogglePause).is_empty());
}

#[test]
fn beide_diktier_hotkeys_beenden_die_aufnahme_modus_bleibt() {
    let mut test = aufbau(x11_faehigkeiten(), InsertPolicy::Never, None);
    test.transkript.lock().expect("Fake-Zustand").responses = vec![
        "Roh gestoppt mit dem anderen Hotkey.".to_owned(),
        "Noch eins.".to_owned(),
    ];
    test.politur.lock().expect("Fake-Zustand").response = Some("Poliert.".to_owned());

    // Roh gestartet, mit dem poliert-Hotkey beendet: Roh-Lieferung.
    test.fluss.event(Event::DictateRaw { foreground: None });
    test.fluss.fragment(1, false);
    test.fluss
        .event(Event::DictatePolished { foreground: None });
    let abschluss = test.fluss.event(Event::AudioComplete);
    assert_eq!(test.fluss.clipboard_writes().len(), 1);
    assert_eq!(
        test.fluss.clipboard_writes()[0].1,
        "Roh gestoppt mit dem anderen Hotkey."
    );
    assert!(abschluss.contains(&Effect::SetTray {
        state: State::Ready,
        blink: false
    }));
    assert_eq!(test.politur.lock().expect("Fake-Zustand").calls.len(), 0);

    // Umgekehrt: poliert gestartet, roh beendet — die Politur läuft.
    test.fluss
        .event(Event::DictatePolished { foreground: None });
    test.fluss.fragment(1, false);
    test.fluss.event(Event::DictateRaw { foreground: None });
    let abschluss2 = test.fluss.event(Event::AudioComplete);
    assert_eq!(test.fluss.clipboard_writes().len(), 2);
    assert_eq!(test.fluss.clipboard_writes()[1].1, "Poliert.");
    assert!(abschluss2.contains(&Effect::SetTray {
        state: State::Polished,
        blink: false
    }));
}

#[test]
fn poliert_ohne_promptwahl_wird_verweigert() {
    let mut test = aufbau(wayland_faehigkeiten(), InsertPolicy::Never, None);
    test.fluss.engine.set_polish(None);

    let fehler = test
        .fluss
        .engine
        .handle(Event::DictatePolished { foreground: None })
        .expect_err("ohne Auswahl verweigert");
    assert!(matches!(fehler, Error::PromptChoiceMissing));
    assert!(fehler.to_string().contains("Prompt-Auswahl"));

    // Es entstand kein Diktat, der Zustand blieb, wo er war.
    assert!(test.fluss.engine.store().list(10).unwrap().is_empty());
    let start = test.fluss.event(Event::DictateRaw { foreground: None });
    assert!(matches!(
        start[0],
        Effect::StartRecording {
            mode: DictationMode::Raw
        }
    ));
}

// ---------------------------------------------------------------------------
// Fehler während der Aufnahme: Diktat bleibt offen für die Wiederaufnahme

#[test]
fn stt_fehler_waehrend_der_aufnahme_haelt_das_diktat_offen() {
    let temp = TempDir::new().expect("Tempdir");
    let datenbank = temp.path().join("diktate.db");
    let audio_root = temp.path().join("audio");
    let store = Store::open(&datenbank).expect("Datei-Store");
    let transkript: TranskriptHandle = Arc::new(Mutex::new(TranskriptState {
        fail_from: Some(1),
        ..TranskriptState::default()
    }));
    let config = EngineConfig {
        capabilities: wayland_faehigkeiten(),
        insert_after_dictation: InsertPolicy::Never,
        workbench_window: None,
        audio_root: audio_root.clone(),
        fifo_limit: 10,
        polish: Some(PolishPrompts {
            system: "S.".to_owned(),
            user: "U.".to_owned(),
        }),
    };
    let mut engine = Engine::new(
        config,
        store,
        Box::new(FakeTranskription {
            state: Arc::clone(&transkript),
        }),
        Box::new(FakePolitur {
            state: Arc::new(Mutex::new(PoliturState::default())),
        }),
    );

    engine
        .handle(Event::DictateRaw { foreground: None })
        .expect("Start");
    let dir = WorkingDir::new(audio_root.join("1"));
    dir.stage_audio(1, b"fake-wav").expect("wav ablegen");
    let stapel = engine
        .handle(Event::FragmentCommitted {
            number: 1,
            stitched: false,
        })
        .expect("Fragment scheitert");

    // Aufnahme anhalten, Tray FEHLER, Fensterhinweis — die .wav bleibt.
    assert!(stapel.contains(&Effect::StopRecording));
    assert!(stapel.contains(&Effect::SetTray {
        state: State::Fehler,
        blink: false
    }));
    assert!(stapel.contains(&Effect::OpenWindow));
    assert!(engine.last_error().is_some());
    assert!(engine.store().get(1).expect("Diktat").is_open());
    assert!(dir.audio_path(1).expect("wav-Pfad").exists());

    // Neustart: dieselbe Datei, derselben Kern — die Wiederaufnahme holt
    // das Fragment nach und schließt ab. (Der Fake zählt Aufrufe über die
    // Engines hinweg: der gescheiterte war Aufruf 1, dieser ist Aufruf 2.)
    drop(engine);
    let store = Store::open(&datenbank).expect("Datei wieder öffnen");
    transkript.lock().expect("Fake-Zustand").fail_from = None;
    transkript.lock().expect("Fake-Zustand").responses =
        vec![String::new(), "Nachgeholter Text.".to_owned()];
    let config = EngineConfig {
        capabilities: wayland_faehigkeiten(),
        insert_after_dictation: InsertPolicy::Never,
        workbench_window: None,
        audio_root,
        fifo_limit: 10,
        polish: None,
    };
    let mut neu = Engine::new(
        config,
        store,
        Box::new(FakeTranskription {
            state: Arc::clone(&transkript),
        }),
        Box::new(FakePolitur {
            state: Arc::new(Mutex::new(PoliturState::default())),
        }),
    );
    let stapel = neu.resume_open().expect("Wiederaufnahme");
    let writes: Vec<_> = stapel
        .iter()
        .filter_map(|effect| match effect {
            Effect::WriteClipboard { html, text } => Some((html.clone(), text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].1, "Nachgeholter Text.");
    assert!(stapel.contains(&Effect::SetTray {
        state: State::Ready,
        blink: false
    }));
    assert!(
        !stapel
            .iter()
            .any(|effect| matches!(effect, Effect::InsertKeystroke))
    );
    let diktat = neu.store().get(1).expect("Diktat");
    assert!(!diktat.is_open());
    assert_eq!(diktat.raw_text, "Nachgeholter Text.");
}

// ---------------------------------------------------------------------------
// Abnahme 6: Wiederaufnahme

#[test]
fn wiederaufnahme_schliesst_offenes_diktat_ab() {
    let temp = TempDir::new().expect("Tempdir");
    let audio_root = temp.path().join("audio");
    let mut store = Store::open_in_memory().expect("In-Memory-Store");
    let diktat = store
        .begin_dictation(&audio_root, 10)
        .expect("Diktat anlegen");
    let dir = WorkingDir::new(audio_root.join(diktat.id.to_string()));
    // Fragment 1 erledigt, Fragment 2 offen — der Absturz dazwischen.
    dir.stage_audio(1, b"fake-wav").expect("wav 1");
    dir.stage_audio(2, b"fake-wav").expect("wav 2");
    dir.stage_transcript(1, "Erster Teil.").expect("txt 1");

    let transkript: TranskriptHandle = Arc::new(Mutex::new(TranskriptState {
        responses: vec!["Zweiter Teil.".to_owned()],
        ..TranskriptState::default()
    }));
    let config = EngineConfig {
        capabilities: wayland_faehigkeiten(),
        insert_after_dictation: InsertPolicy::SameWindow,
        workbench_window: None,
        audio_root: audio_root.clone(),
        fifo_limit: 10,
        polish: None,
    };
    let mut engine = Engine::new(
        config,
        store,
        Box::new(FakeTranskription {
            state: Arc::clone(&transkript),
        }),
        Box::new(FakePolitur {
            state: Arc::new(Mutex::new(PoliturState::default())),
        }),
    );
    let stapel = engine.resume_open().expect("Wiederaufnahme");

    // Nur das offene Fragment wurde transkribiert — und kahl: die
    // Speicher-Samples des Vorfragments sind mit der Sitzung verloren.
    let calls = transkript.lock().expect("Fake-Zustand").calls.clone();
    assert_eq!(calls, vec![(2, false)]);

    let writes: Vec<_> = stapel
        .iter()
        .filter_map(|effect| match effect {
            Effect::WriteClipboard { html, text } => Some((html.clone(), text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, "<p>Erster Teil.Zweiter Teil.</p>");
    assert_eq!(writes[0].1, "Erster Teil.Zweiter Teil.");
    assert!(
        !stapel
            .iter()
            .any(|effect| matches!(effect, Effect::InsertKeystroke))
    );
    assert!(stapel.contains(&Effect::SetTray {
        state: State::Ready,
        blink: false
    }));
    let diktat = engine.store().get(diktat.id).expect("Diktat");
    assert!(!diktat.is_open());
    assert_eq!(diktat.raw_text, "Erster Teil.Zweiter Teil.");
    assert!(!dir.exists());
}

#[test]
fn wiederaufnahme_ohne_verzeichnis_schliesst_mit_committetem_text_ab() {
    let temp = TempDir::new().expect("Tempdir");
    let audio_root = temp.path().join("audio");
    let mut store = Store::open_in_memory().expect("In-Memory-Store");
    let diktat = store
        .begin_dictation(&audio_root, 10)
        .expect("Diktat anlegen");
    // Abbruch zwischen dem Entfernen des Verzeichnisses und `audio_dir =
    // NULL`: der committete Rohtext gilt als fertig (Invariante 3).
    store
        .commit_raw_text(diktat.id, "Bereits committet.")
        .expect("committen");
    WorkingDir::new(audio_root.join(diktat.id.to_string()))
        .remove()
        .expect("Verzeichnis weg");

    let config = EngineConfig {
        capabilities: wayland_faehigkeiten(),
        insert_after_dictation: InsertPolicy::SameWindow,
        workbench_window: None,
        audio_root,
        fifo_limit: 10,
        polish: None,
    };
    let mut engine = Engine::new(
        config,
        store,
        Box::new(FakeTranskription {
            state: Arc::new(Mutex::new(TranskriptState::default())),
        }),
        Box::new(FakePolitur {
            state: Arc::new(Mutex::new(PoliturState::default())),
        }),
    );
    let stapel = engine.resume_open().expect("Wiederaufnahme");
    let writes: Vec<_> = stapel
        .iter()
        .filter_map(|effect| match effect {
            Effect::WriteClipboard { html, text } => Some((html.clone(), text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].1, "Bereits committet.");
    assert!(!engine.store().get(diktat.id).expect("Diktat").is_open());
}

// ---------------------------------------------------------------------------
// Abnahme 7: Rohtext-Edit verwirft das Polierte (über die Schnittstelle)

#[test]
fn rohtext_edit_ueber_die_schnittstelle_verwirft_politiertes() {
    let mut test = aufbau(wayland_faehigkeiten(), InsertPolicy::Never, None);
    test.transkript.lock().expect("Fake-Zustand").responses =
        vec!["Rohtext zum Polieren.".to_owned()];
    test.politur.lock().expect("Fake-Zustand").response = Some("**Pol.**".to_owned());
    test.fluss.runde_politiert(None, None);

    let diktat = test.fluss.engine.store().get(1).expect("Diktat");
    assert_eq!(diktat.polished_text.as_deref(), Some("**Pol.**"));

    // Der Edit im rohen Reiter — über denselben Store-Zugang, den die
    // Workbench bekommt: verwirft das Polierte, ohne Neupolitur.
    let korrigiert = test
        .fluss
        .engine
        .store()
        .correct_raw(1, "Korrigiert.")
        .expect("Korrektur");
    assert_eq!(korrigiert.polished_text, None);
    assert_eq!(korrigiert.view_text(View::Polished), "");
    let danach = test.fluss.engine.store().get(1).expect("Diktat");
    assert_eq!(danach.polished_text, None);
}
