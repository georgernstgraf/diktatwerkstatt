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
    Capabilities, Committed, DiktatId, Effect, Engine, EngineConfig, Event, InsertPolicy,
    LlmClient, LlmConfig, LlmPolisher, PolishPrompts, State, Store, SttClient, SttConfig,
    SttTranscriber, Transcribe, WindowToken, WorkingDir,
};
use serde::Serialize;
use tauri::AppHandle;

use crate::app_id::TECH_NAME;
use crate::audio::{Downsampler, Recorder};
use crate::clipboard;
use crate::config::Config;
use crate::hotkeys::x11::insert_paste;
use crate::hotkeys::{Hotkey, ShellEvent, workbench_token};
use crate::secrets::KeyringSecretStore;
use crate::workbench::{self, Antwort, Meldung, UiCommand};
use crate::{environment, tray};

/// Das Label des Workbench-Fensters — Ziel aller Ereignisse.
const FENSTER: &str = "workbench";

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
    // Secret Service — niemals aus Dateien. Der Transkriber wird
    // eingepackt: jede **fertige** Fragment-Transkription geht nebenbei an
    // den Faden und von dort ans Fenster — so wächst der Rohtext-Reiter
    // mit, auch bei verborgenem Fenster (#7, Baustein 2).
    let stt = SttClient::new(stt_config(&startup.config));
    let (fragment_tx, fragment_rx) = std::sync::mpsc::channel::<FragmentMeldung>();
    let transcriber = MeldenderTranskriber::new(
        SttTranscriber::new(stt, Box::new(KeyringSecretStore)),
        fragment_tx,
    );
    // Fuer „Prompt anwenden" (der Workbench-Weg): eine zweite Instanz
    // desselben Polierers. Sie ist zustandslos je Aufruf (der Kern liest
    // den Schluessel pro Aufruf) — die Instanz der Engine bleibt
    // unberuehrt, keine neue Kern-API (Work-Order #7).
    let polisher = LlmPolisher::new(
        LlmClient::new(llm_config(&startup.config)),
        Box::new(KeyringSecretStore),
    );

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
                // PromptChoiceMissing — die Auswahl setzt die Workbench (#7).
                polish: None::<PolishPrompts>,
            },
            store,
            Box::new(transcriber),
            Box::new(LlmPolisher::new(
                LlmClient::new(llm_config(&startup.config)),
                Box::new(KeyringSecretStore),
            )),
        ),
        app,
        events: startup.events,
        insert_allowed: startup.capabilities.insert_keystroke
            == diktatwerkstatt_core::InsertKeystroke::Yes,
        workbench: workbench::Workbench::new(startup.config.fifo_limit),
        polisher,
        recorder: None,
        downsampler: None,
        worker: None,
        committed: None,
        fragmente: Some(fragment_rx),
        aufnahme_id: None,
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
            Ok(ShellEvent::Ui(command, kanal)) => runtime.ui(command, kanal),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                log::info!("Alle Ereignis-Quellen weg — Arbeiter-Thread endet");
                return Ok(());
            }
        }
        // Mitlaufende Fragmente: was der Worker committet hat, geht sofort
        // an den Kern — und was der Kern transkribiert hat, sofort ans
        // Fenster.
        runtime.drain_committed();
        runtime.drain_fragments();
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

/// Ein Diktat als Ereignis-Nutzlast: Kennung des Starts.
#[derive(Serialize)]
struct IdPayload {
    id: DiktatId,
}

/// Zustandsleiste: der Tray-Zustand als Frontend-Wort.
#[derive(Serialize)]
struct ZustandPayload {
    zustand: &'static str,
}

/// Fehlerhinweis des Kerns — Nummern und Ursachen, nie Diktattext.
#[derive(Serialize)]
struct FehlerPayload {
    meldung: String,
}

/// Der Zustand des Arbeiter-Threads.
struct Runtime {
    engine: Engine,
    app: AppHandle,
    /// Der Ereignis-Kanal (fuer den Recorder).
    events: std::sync::mpsc::Sender<ShellEvent>,
    /// Einfügen erlauben (aus dem Fähigkeitssatz — unter Wayland nie).
    insert_allowed: bool,
    /// Der UI-Zustand des Fensters: Prompt-Auswahl, FIFO-Größe,
    /// letzter Tray-Zustand (#7).
    workbench: workbench::Workbench,
    /// Politur für „Prompt anwenden" — die Instanz der Engine bleibt
    /// unberuehrt.
    polisher: LlmPolisher,
    recorder: Option<Recorder>,
    downsampler: Option<Downsampler>,
    worker: Option<diktatwerkstatt_core::Worker>,
    committed: Option<Receiver<Committed>>,
    /// Fertige Fragment-Transkriptionen für das mitwachsende Fenster.
    fragmente: Option<Receiver<FragmentMeldung>>,
    /// Das live verfolgte Diktat — fuer den autoritativen Stand am Abschluss.
    aufnahme_id: Option<DiktatId>,
}

/// Eine fertige Fragment-Transkription fürs Fenster: Nummer fuer die
/// Zustandsleiste („Transkribiere Fragment 3", keine Textinhalte), Text
/// fuer das Mitwachsen des Rohtext-Reiters. Wird nie geloggt.
#[derive(Debug, Serialize)]
struct FragmentMeldung {
    nummer: u32,
    text: String,
}

/// Wickelt den echten Transkriber: nach jedem fertigen Fragment geht sein
/// Text nebenbei an den Faden, der ihn ans Fenster schickt — der Rohtext
/// wächst mit (Baustein 2). Best effort: ist der Kanal zu, transkribiert
/// der Kern trotzdem weiter; das Fenster verpasst dann nur Mitwachs.
struct MeldenderTranskriber<T: Transcribe> {
    inner: T,
    meldungen: std::sync::mpsc::Sender<FragmentMeldung>,
}

impl<T: Transcribe> MeldenderTranskriber<T> {
    fn new(inner: T, meldungen: std::sync::mpsc::Sender<FragmentMeldung>) -> Self {
        Self { inner, meldungen }
    }
}

impl<T: Transcribe> Transcribe for MeldenderTranskriber<T> {
    fn transcribe_fragment(
        &mut self,
        dir: &WorkingDir,
        number: u32,
        stitched: bool,
    ) -> diktatwerkstatt_core::Result<String> {
        let text = self.inner.transcribe_fragment(dir, number, stitched)?;
        let _ = self.meldungen.send(FragmentMeldung {
            nummer: number,
            text: text.clone(),
        });
        Ok(text)
    }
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

    /// Ein Befehl des Fensters (#7): die Logik wohnt in `workbench`, die
    /// Effekte (Zwischenablage) führt hier aus, wer alle ausfuehrt —
    /// Einfügen entsteht daraus nie.
    fn ui(&mut self, command: UiCommand, kanal: std::sync::mpsc::Sender<Result<Antwort, Meldung>>) {
        let (ergebnis, effects) = workbench::fuehre_aus(
            &mut self.workbench,
            &mut self.engine,
            &mut self.polisher,
            command,
        );
        self.execute(effects);
        let _ = kanal.send(ergebnis);
    }

    /// Holt alle fertigen Fragment-Meldungen ab und schickt sie ans
    /// Fenster — auch bei verborgenem Fenster (das Frontend haelt nach).
    fn drain_fragments(&mut self) {
        while let Some(meldung) = self
            .fragmente
            .as_ref()
            .and_then(|kanal| kanal.try_recv().ok())
        {
            self.emit("workbench:fragment", &meldung);
        }
    }

    /// Schickt ein Ereignis ans Workbench-Fenster. Effektinhalte sind
    /// Mandantendaten — sie gehen ins Fenster und nirgends sonst.
    fn emit<S: Serialize + Clone>(&self, name: &str, payload: S) {
        use tauri::Emitter;
        if let Err(error) = self.app.emit_to(FENSTER, name, payload) {
            log::error!("Ereignis {name} nicht sendbar: {error}");
        }
    }

    /// Der eine Fehlerhinweis: Tray FEHLER plus Fenster (die Meldung zeigt
    /// die Zustandsleiste des Fensters; im Log steht sie zusaetzlich).
    fn failure_hint(&mut self) {
        tray::set_state(&self.app, State::Fehler, false);
        self.workbench.beobachte_zustand(State::Fehler);
        self.emit(
            "workbench:zustand",
            &ZustandPayload {
                zustand: workbench::zustand_text(State::Fehler),
            },
        );
        let meldung = self
            .engine
            .last_error()
            .unwrap_or("Unbekannter Fehler — siehe Protokoll")
            .to_owned();
        // Der Fehlerhinweis des Kerns nennt Nummern und Ursachen, nie
        // Diktattext.
        log::error!("Letzter Kern-Fehler: {meldung}");
        self.emit("workbench:fehler", &FehlerPayload { meldung });
        tray::show_workbench(&self.app);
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
                    // Die Zustandsleiste des Fensters haelt mit dem Tray mit.
                    self.workbench.beobachte_zustand(state);
                    self.emit(
                        "workbench:zustand",
                        &ZustandPayload {
                            zustand: workbench::zustand_text(state),
                        },
                    );
                    // Der Abschluss eines live verfolgten Diktats: der
                    // autoritative Stand (Rohtext, Politur, FIFO) geht ans
                    // Fenster — jede Abweichung vom Mitwachsen heilt hier.
                    if matches!(state, State::Ready | State::Polished)
                        && let Some(id) = self.aufnahme_id.take()
                        && let Ok(diktat) = self.engine.store().get(id)
                    {
                        self.emit("workbench:fertig", &workbench::DiktatDaten::of(&diktat));
                    }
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
        let neuestes = self
            .engine
            .store()
            .open_dictations()
            .ok()
            .and_then(|open| open.into_iter().max_by_key(|diktat| diktat.id));
        let Some(diktat) = neuestes else {
            log::error!("Kein offenes Diktat fuer die Aufnahme — Kern und Schale sind auseinander");
            self.failure_hint();
            return;
        };
        self.aufnahme_id = Some(diktat.id);
        // Das Fenster folgt dem neuen Diktat — der Rohtext-Reiter wächst
        // mit, auch solange das Fenster zu ist (Baustein 2).
        self.emit("workbench:aufnahme", &IdPayload { id: diktat.id });
        let Some(audio_dir) = diktat.audio_dir else {
            log::error!(
                "Offenes Diktat ohne Arbeitsverzeichnis — die Store-Wahrheit ist gebrochen"
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Der Stumm-Transkriber: liefert einen festen Text, liest nichts.
    struct StummTranskriber;

    impl Transcribe for StummTranskriber {
        fn transcribe_fragment(
            &mut self,
            _dir: &WorkingDir,
            _nummer: u32,
            _genaeht: bool,
        ) -> diktatwerkstatt_core::Result<String> {
            Ok("Fragmenttext".to_owned())
        }
    }

    /// Jedes fertige Fragment geht nebenbei an den Faden — Nummer und Text.
    #[test]
    fn meldender_transkriber_meldet_jedes_fertige_fragment() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut transkriber = MeldenderTranskriber::new(StummTranskriber, tx);
        let dir = WorkingDir::new("/dev/nicht-vorhanden");

        let text = transkriber
            .transcribe_fragment(&dir, 3, false)
            .expect("Text");
        assert_eq!(text, "Fragmenttext");
        let meldung = rx.recv().expect("Meldung");
        assert_eq!(meldung.nummer, 3);
        assert_eq!(meldung.text, "Fragmenttext");
    }

    /// Ist der Kanal zu, transkribiert der Kern trotzdem weiter — das
    /// Mitwachsen ist Hoffnung, kein Muss.
    #[test]
    fn meldender_transkriber_transkribiert_ohne_empfaenger_weiter() {
        let (tx, rx) = std::sync::mpsc::channel();
        drop(rx);
        let mut transkriber = MeldenderTranskriber::new(StummTranskriber, tx);
        let dir = WorkingDir::new("/dev/nicht-vorhanden");

        let text = transkriber
            .transcribe_fragment(&dir, 1, false)
            .expect("trotz totem Kanal");
        assert_eq!(text, "Fragmenttext");
    }
}
