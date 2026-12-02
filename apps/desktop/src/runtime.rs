//! Die Verdrahtung: der Arbeiter-Thread, der die `Engine` ruft und ihre
//! Effekte ausführt. Alle Entscheidungen trifft der Kern — hier wird nur
//! ausgeführt, was er sagt ([`Effect`]), und gemeldet, was passiert
//! ([`ShellEvent`]).
//!
//! Der Arbeiter-Thread hält:
//!
//! - die [`Engine`] (synchron, wie die Clients aus #6),
//! - den [`Recorder`] (nur waehrend einer Aufnahme — das Standardgerät wird
//!   pro Aufnahme neu geöffnet),
//! - die [`Downsampler`]-Kette,
//! - den [`Worker`] aus dem Kern mit seinem Kanal fertiger Fragmente.
//!
//! Der Vertrag zu `Event::AudioComplete` (bindend): erst senden, wenn jedes
//! zugehörige `FragmentCommitted` geliefert wurde — der Rest am Ende wird
//! abgeholt, bevor der Abschluss läuft.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use diktatwerkstatt_core::{
    Capabilities, Committed, Effect, Engine, EngineConfig, Event, InsertPolicy, LlmClient,
    LlmConfig, LlmPolisher, PolishPrompts, State, Store, SttClient, SttConfig, SttTranscriber,
    WindowToken, WorkingDir,
};
use tauri::AppHandle;

use crate::app_id::TECH_NAME;
use crate::audio::{Downsampler, Recorder};
use crate::clipboard;
use crate::config::Config;
use crate::hotkeys::x11::insert_paste;
use crate::hotkeys::{Hotkey, ShellEvent, workbench_token};
use crate::secrets::KeyringSecretStore;
use crate::{environment, tray};

/// Was der Arbeiter-Thread zum Start braucht.
pub struct Startup {
    /// Der Fähigkeitssatz der Sitzung (E2) — gefüllt, nie gedeutet.
    pub capabilities: Capabilities,
    /// Session-Art (entscheidet über den Sentinel des eigenen Fensters).
    pub session: environment::SessionKind,
    /// Die Konfiguration aus `config.json`.
    pub config: Config,
    /// Datenverzeichnis (`~/.local/share/diktatwerkstatt/`).
    pub data_dir: PathBuf,
    /// Der Ereignis-Kanal — Hotkey-Quellen und Aufnahme halten Klone.
    pub events: std::sync::mpsc::Sender<ShellEvent>,
}

/// Spawnt den Arbeiter-Thread; die Ereignis-Quellen (Hotkeys, Audio) halten
/// ihre Sender-Klone.
pub fn spawn(app: AppHandle, startup: Startup, inbox: Receiver<ShellEvent>) {
    std::thread::spawn(move || {
        if let Err(error) = run(app, startup, inbox) {
            log::error!("Arbeiter-Thread endet mit Fehler: {error}");
        }
    });
}

/// Der Startfehler — alles, was den Arbeiter-Thread schon beim Bau betrifft
/// (Datenbank, Verzeichnisse).
type StartError = diktatwerkstatt_core::Error;

fn run(app: AppHandle, startup: Startup, inbox: Receiver<ShellEvent>) -> Result<(), StartError> {
    let audio_root = startup.data_dir.join("audio");
    std::fs::create_dir_all(&audio_root)?;

    // Die Dienste: STT und LLM aus der Konfiguration, Schluessel aus dem
    // Secret Service — niemals aus Dateien.
    let stt = SttClient::new(stt_config(&startup.config));
    let llm = LlmClient::new(llm_config(&startup.config));
    let transcriber = SttTranscriber::new(stt, Box::new(KeyringSecretStore));
    let polisher = LlmPolisher::new(llm, Box::new(KeyringSecretStore));

    let store = Store::open(startup.data_dir.join("diktate.sqlite"))?;
    // Unter X11 bekommt die Engine den Sentinel des eigenen Fensters —
    // „nie ins eigene Fenster einfügen" (E3); unter Wayland ist er gegenstandslos
    // (kein Vordergrundfenster, E4).
    let workbench = (startup.session == environment::SessionKind::X11).then(workbench_token);
    let mut runtime = Runtime {
        engine: Engine::new(
            EngineConfig {
                capabilities: startup.capabilities.clone(),
                insert_after_dictation: InsertPolicy::from(startup.config.insert_after_dictation),
                workbench_window: workbench,
                audio_root,
                fifo_limit: startup.config.fifo_limit,
                // „Diktieren poliert" ohne Auswahl verweigert der Kern mit
                // PromptChoiceMissing — die Auswahl baut Welle 4 (Workbench).
                polish: None::<PolishPrompts>,
            },
            store,
            Box::new(transcriber),
            Box::new(polisher),
        ),
        app,
        events: startup.events,
        insert_allowed: startup.capabilities.insert_keystroke
            == diktatwerkstatt_core::InsertKeystroke::Yes,
        recorder: None,
        downsampler: None,
        worker: None,
        committed: None,
    };

    // Wiederaufnahme beim Start: offene Arbeitsverzeichnisse fertig
    // transkribieren, abschliessen, liefern. Eingefuegt wird nie.
    match runtime.engine.resume_open() {
        Ok(effects) => runtime.execute(effects),
        Err(error) => {
            log::error!("Wiederaufnahme gescheitert: {error}");
            runtime.failure_hint();
        }
    }

    // Poll-Takt: kurz genug fuer Live-Fragmente (21-Sekunden-Slices), lang
    // genug um den Faden ruhig zu halten.
    let tick = Duration::from_millis(50);
    loop {
        match inbox.recv_timeout(tick) {
            Ok(ShellEvent::Hotkey(action, foreground)) => runtime.hotkey(action, foreground),
            Ok(ShellEvent::HotkeysFailed(message)) => {
                log::error!("Hotkeys gescheitert: {message}");
                runtime.failure_hint();
            }
            Ok(ShellEvent::Audio(frames)) => runtime.audio(frames),
            Ok(ShellEvent::AudioFailed) => runtime.audio_failed(),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                log::info!("Alle Ereignis-Quellen weg — Arbeiter-Thread endet");
                return Ok(());
            }
        }
        // Mitlaufende Fragmente: was der Worker committet hat, geht sofort
        // an den Kern.
        runtime.drain_committed();
    }
}

/// Die Konfiguration eines Dienstes — der SchluesselNAME ist die Konstante
/// (unsere Keyring-Implementierung liest den einen Eintrag `diktatwerkstatt`).
fn stt_config(config: &Config) -> SttConfig {
    let mut built = SttConfig::new(config.stt.base_url.clone(), config.stt.model.clone());
    if config.stt.api_key_required {
        built.api_key = Some(TECH_NAME.to_owned());
    }
    built
}

fn llm_config(config: &Config) -> LlmConfig {
    let mut built = LlmConfig::new(config.llm.base_url.clone(), config.llm.model.clone());
    if config.llm.api_key_required {
        built.api_key = Some(TECH_NAME.to_owned());
    }
    built
}

/// Der Zustand des Arbeiter-Threads.
struct Runtime {
    engine: Engine,
    app: AppHandle,
    /// Der Ereignis-Kanal (fuer den Recorder).
    events: std::sync::mpsc::Sender<ShellEvent>,
    /// Einfügen erlauben (aus dem Fähigkeitssatz — unter Wayland nie).
    insert_allowed: bool,
    recorder: Option<Recorder>,
    downsampler: Option<Downsampler>,
    worker: Option<diktatwerkstatt_core::Worker>,
    committed: Option<Receiver<Committed>>,
}

impl Runtime {
    /// Ein Hotkey — Umschalter-Logik entscheidet der Kern.
    fn hotkey(&mut self, action: Hotkey, foreground: Option<WindowToken>) {
        let event = match action {
            Hotkey::DictateRaw => Event::DictateRaw { foreground },
            Hotkey::DictatePolished => Event::DictatePolished { foreground },
            Hotkey::TogglePause => Event::TogglePause,
        };
        self.core(event);
    }

    /// Ein Kern-Ereignis — Fehler werden gemeldet, nicht gepanict
    /// (PromptChoiceMissing: FEHLER-Zustand + Fensterhinweis, Work-Order).
    fn core(&mut self, event: Event) {
        match self.engine.handle(event) {
            Ok(effects) => self.execute(effects),
            Err(error) => {
                log::error!("Kern lehnt ab: {error}");
                self.failure_hint();
            }
        }
    }

    /// Der eine Fehlerhinweis: Tray FEHLER plus Fenster (die Meldung selbst
    /// zeigt Welle 4; bis dahin steht sie im Log und als Tooltip an).
    fn failure_hint(&mut self) {
        tray::set_state(&self.app, State::Fehler, false);
        tray::show_workbench(&self.app);
        if let Some(error) = self.engine.last_error() {
            log::error!("Letzter Kern-Fehler: {error}");
        }
    }

    /// Neue Mono-Frames: durch die Kette, in den Worker.
    fn audio(&mut self, frames: Vec<f32>) {
        if let (Some(chain), Some(worker)) = (&mut self.downsampler, &self.worker) {
            match chain.push(&frames) {
                Ok(samples) if !samples.is_empty() => worker.push(&samples),
                Ok(_) => {}
                Err(error) => log::error!("Audio-Kette: {error}"),
            }
        }
    }

    /// Das Aufnahmegerät ist weggebrochen (gemessene Falle): committiert
    /// bleibt committiert, der Rest wird noch abgeholt — das Diktat bleibt
    /// offen, der FEHLER-Zustand zeigt hin, der Neuaufbau passiert bei der
    /// nächsten Aufnahme von selbst.
    fn audio_failed(&mut self) {
        log::error!(
            "Aufnahmegerät weggebrochen — das Diktat bleibt offen und wird \
             beim nächsten Start wiederaufgenommen; die nächste Aufnahme baut neu auf."
        );
        self.recorder = None;
        if let Some(mut chain) = self.downsampler.take() {
            let tail = chain.flush();
            if let Some(worker) = &self.worker
                && !tail.is_empty()
            {
                worker.push(&tail);
            }
        }
        self.finish_worker();
        tray::set_state(&self.app, State::Fehler, false);
        tray::show_workbench(&self.app);
    }

    /// Holt alle committeten Fragmente ab und meldet sie dem Kern.
    fn drain_committed(&mut self) {
        while let Some(committed) = self
            .committed
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            let event = Event::FragmentCommitted {
                number: committed.number,
                stitched: committed.stitched,
            };
            self.core(event);
        }
    }
    /// Der Rest am Ende: Worker finishen, alle Fragmente abholen, DANN den
    /// Abschluss laufen lassen (Vertrag zu `AudioComplete`, bindend).
    fn finish_worker(&mut self) {
        if let Some(worker) = self.worker.take()
            && let Err(error) = worker.finish()
        {
            log::error!("Audio-Arbeiter endet mit Fehler: {error}");
        }
        if let Some(receiver) = self.committed.take() {
            while let Ok(committed) = receiver.try_recv() {
                let event = Event::FragmentCommitted {
                    number: committed.number,
                    stitched: committed.stitched,
                };
                self.core(event);
            }
        }
    }

    /// Führt die Effekte der Schale aus — alles, was der Kern der Welt
    /// ueberlaesst (die kerninternen hat er schon ausgefuehrt).
    fn execute(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::StartRecording { mode: _ } => self.start_recording(),
                Effect::PauseRecording => {
                    if let Some(recorder) = &self.recorder {
                        recorder.pause();
                    }
                }
                Effect::ResumeRecording => {
                    if let Some(recorder) = &self.recorder {
                        recorder.resume();
                    }
                }
                Effect::StopRecording => self.stop_recording(),
                // Fuehrt der Kern aus (TranscribeFragment, Polish) —
                // erscheinen hier nie.
                Effect::TranscribeFragment { .. } | Effect::Polish { .. } => {}
                Effect::WriteClipboard { html, text } => clipboard::write(&self.app, html, text),
                Effect::InsertKeystroke => {
                    if self.insert_allowed {
                        // Ein Strg+V unter X11; der Text bleibt in jedem
                        // Fall in der Zwischenablage (folglose Niederlage).
                        if let Err(error) = insert_paste() {
                            log::error!("Einfuegen gescheitert: {error}");
                        }
                    } else {
                        log::warn!(
                            "Einfuegen gefordert ohne Faehigkeit — unterlassen (Text liegt in der Zwischenablage)"
                        );
                    }
                }
                Effect::SetTray { state, blink } => {
                    tray::set_state(&self.app, state, blink);
                }
                Effect::OpenWindow => tray::show_workbench(&self.app),
            }
        }
    }

    /// Aufnahme beginnen: Standardgerät neu oeffnen, Arbeitsverzeichnis des
    /// frischen Diktats suchen, Preparer und Worker starten.
    fn start_recording(&mut self) {
        // Das juengste offene Diktat ist das frisch begonnene (begin_dictation
        // hat audio_dir gesetzt). Scheitert das Geraet, bleibt das Diktat
        // offen — beim naechsten Start wird es wiederaufgenommen.
        let audio_dir = self
            .engine
            .store()
            .open_dictations()
            .ok()
            .and_then(|open| open.into_iter().max_by_key(|diktat| diktat.id))
            .and_then(|diktat| diktat.audio_dir);
        let Some(audio_dir) = audio_dir else {
            log::error!("Kein offenes Diktat fuer die Aufnahme — Kern und Schale sind auseinander");
            self.failure_hint();
            return;
        };
        let dir = WorkingDir::new(audio_dir);
        if let Err(error) = dir.create() {
            log::error!("Arbeitsverzeichnis nicht anlegbar: {error}");
            self.failure_hint();
            return;
        }

        let recorder = match Recorder::start(self.events.clone()) {
            Ok(recorder) => recorder,
            Err(error) => {
                log::error!("Aufnahme startet nicht: {error}");
                self.failure_hint();
                return;
            }
        };

        match Downsampler::new(recorder.input_rate) {
            Ok(chain) => self.downsampler = Some(chain),
            Err(error) => {
                log::error!("Audio-Kette baut nicht: {error}");
                self.failure_hint();
                return;
            }
        }

        let preparer = diktatwerkstatt_core::Preparer::new(dir, Default::default());
        let (worker, committed) =
            diktatwerkstatt_core::Worker::start(preparer, Duration::from_millis(100));
        self.recorder = Some(recorder);
        self.worker = Some(worker);
        self.committed = Some(committed);
    }

    /// Aufnahme beenden: Stream fallen lassen, Kette leeren, Rest committen,
    /// alle Fragmente dem Kern melden, dann den Abschluss.
    fn stop_recording(&mut self) {
        self.recorder = None;
        if let Some(mut chain) = self.downsampler.take() {
            let tail = chain.flush();
            if let Some(worker) = &self.worker
                && !tail.is_empty()
            {
                worker.push(&tail);
            }
        }
        self.finish_worker();
        // Der Vertrag: jetzt kommt kein Fragment mehr.
        self.core(Event::AudioComplete);
    }
}
