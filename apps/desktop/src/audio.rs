//! Audio über `cpal`: das Standardgerät wird **pro Aufnahme neu geöffnet**
//! (Gerätewechsel/-verlust meldet sich dann beim nächsten Diktat von selbst);
//! Downmix auf Mono und Resample auf 16 kHz mono `i16` — die Domäne des
//! Kerns ([`STT_SAMPLE_RATE`]).
//!
//! Zwei gemessene Fallen sind hier verbaut:
//!
//! - **`Data::len()` ist bei cpal 0.18 nicht die Bytegröße** — `bytes()`
//!   nehmen, sonst zählt man −87,5 % Frames (PITFALLS). Die Umrechnung ist
//!   eine eigene, getestete Funktion.
//! - **Ein Gerätewechsel invalidiert den offenen Stream** (Windows-Fund,
//!   gilt analog): der Fehler-Callback feuert, die Aufnahme endet mit einem
//!   meldbaren Fehler — der Rest wird committet, das Diktat bleibt fuer die
//!   Wiederaufnahme offen.
//!
//! Der Resampler ist `rubato` (FFT, synchron, feste Eingangschunks): die
//! Callbacks von cpal liefern variable Großen, deshalb puffert die Kette auf
//! 1024 Frames auf. Die Pause ist ein Stumm-Schalter **im** Callback plus
//! `stream.pause()` — was immer das Backend unterstuetzt, stumm ist stumm.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use diktatwerkstatt_core::STT_SAMPLE_RATE;

use crate::hotkeys::ShellEvent;

/// Eingangschunk des Resamplers in Frames — eine „leichte" Zweierpotenz nahe
/// der Callback-Größe (rubato-Empfehlung).
const CHUNK: usize = 1024;

/// Audio-Fehler der Schale — mit Handlungsanweisung.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// Kein Eingabegerät.
    #[error(
        "kein Eingabegerät gefunden. Handlungsanweisung: Mikrofon anschließen und erneut diktieren — die Aufnahme baut beim nächsten Diktat neu auf."
    )]
    NoDevice,
    /// Gerät verschwunden oder Konfiguration ungültig geworden.
    #[error(
        "Aufnahmegerät nicht mehr benutzbar: {message}. Das Diktat bleibt offen und wird beim nächsten Start wiederaufgenommen; die nächste Aufnahme baut neu auf."
    )]
    DeviceGone { message: String },
    /// Resampler nicht baubar (ungewöhnliche Rate).
    #[error("Resampler nicht baubar: {0}")]
    Resampler(String),
}

/// Eine laufende Aufnahme — der Stream lebt, solange die `Recorder`-Wert lebt.
pub struct Recorder {
    stream: cpal::Stream,
    muted: Arc<AtomicBool>,
    /// Abtastrate des Geräts (Eingangsseite der Kette).
    pub input_rate: u32,
}

impl Recorder {
    /// Öffnet das Standard-Eingabegerät und schickt jede Callback-Lieferung
    /// als Mono-Frames (Eingangsrate) an den Kanal. Der Callback blockt
    /// nie (unbegrenzter Kanal) und resampelt **nicht** — das macht der
    /// Arbeiter-Thread ([`Downsampler`]).
    pub fn start(events: mpsc::Sender<ShellEvent>) -> Result<Self, AudioError> {
        use cpal::traits::{DeviceTrait, HostTrait};

        let host = cpal::default_host();
        let device = host.default_input_device().ok_or(AudioError::NoDevice)?;
        let supported = device
            .default_input_config()
            .map_err(|error| AudioError::DeviceGone {
                message: error.to_string(),
            })?;
        let sample_format = supported.sample_format();
        // Kanalzahl und Rate VOR dem Wegzug der Konfiguration lesen.
        let channels = supported.channels().max(1) as usize;
        let input_rate = supported.sample_rate();
        let config: cpal::StreamConfig = supported.into();
        let muted = Arc::new(AtomicBool::new(false));
        // Der Callback bekommt seinen eigenen Zaehler, `Self` behält den.
        let muted_cb = muted.clone();

        let err_events = events.clone();
        let stream = device
            .build_input_stream_raw(
                config,
                sample_format,
                move |data: &cpal::Data, _info: &cpal::InputCallbackInfo| {
                    // Stumm-Schalter: die Pause greift im Callback, egal was
                    // das Backend von stream.pause() haelt.
                    if muted_cb.load(Ordering::Relaxed) {
                        return;
                    }
                    // DIE gemessene Falle: Data::bytes(), nicht len().
                    let mono = mono_frames(data.bytes(), sample_format, channels);
                    if !mono.is_empty() {
                        // Unbegrenzter Kanal: send() blockt nicht.
                        let _ = events.send(ShellEvent::Audio(mono));
                    }
                },
                move |error| {
                    log::error!("Aufnahmestrom abgebrochen: {error}");
                    let _ = err_events.send(ShellEvent::AudioFailed);
                },
                None,
            )
            .map_err(|error| AudioError::DeviceGone {
                message: error.to_string(),
            })?;
        use cpal::traits::StreamTrait;
        stream.play().map_err(|error| AudioError::DeviceGone {
            message: error.to_string(),
        })?;
        Ok(Self {
            stream,
            muted,
            input_rate,
        })
    }

    /// Mikrofon stumm (Pause): im Callback und, wenn das Backend es kann,
    /// am Stream.
    pub fn pause(&self) {
        use cpal::traits::StreamTrait;
        self.muted.store(true, Ordering::Relaxed);
        let _ = self.stream.pause();
    }

    /// Mikrofon wieder auf (Fortsetzen).
    pub fn resume(&self) {
        use cpal::traits::StreamTrait;
        self.muted.store(false, Ordering::Relaxed);
        let _ = self.stream.play();
    }
}

/// Mischt rohe Callback-Bytes auf Mono-`f32` (Eingangsrate) — die getestete
/// Falle: Bytegröße über das Sample-Format, Frames über die Kanalzahl.
pub fn mono_frames(bytes: &[u8], format: cpal::SampleFormat, channels: usize) -> Vec<f32> {
    let frames = match format {
        cpal::SampleFormat::F32 => bytes.len() / 4 / channels,
        cpal::SampleFormat::I16 => bytes.len() / 2 / channels,
        cpal::SampleFormat::U16 => bytes.len() / 2 / channels,
        _ => return Vec::new(),
    };
    let mut mono = Vec::with_capacity(frames);
    for frame in 0..frames {
        let mut sum = 0.0f32;
        for channel in 0..channels {
            let index = frame * channels + channel;
            let value = match format {
                cpal::SampleFormat::F32 => {
                    let mut raw = [0u8; 4];
                    let at = index * 4;
                    raw.copy_from_slice(&bytes[at..at + 4]);
                    f32::from_le_bytes(raw)
                }
                cpal::SampleFormat::I16 => {
                    let mut raw = [0u8; 2];
                    let at = index * 2;
                    raw.copy_from_slice(&bytes[at..at + 2]);
                    f32::from(i16::from_le_bytes(raw)) / 32_768.0
                }
                cpal::SampleFormat::U16 => {
                    let mut raw = [0u8; 2];
                    let at = index * 2;
                    raw.copy_from_slice(&bytes[at..at + 2]);
                    // Erst nach f32 wandeln, dann zentrieren — u16-Subtraktion
                    // unterlaeuft fuer alles unter 32768.
                    (f32::from(u16::from_le_bytes(raw)) - 32_768.0) / 32_768.0
                }
                _ => unreachable!("Format oben geprueft"),
            };
            sum += value;
        }
        mono.push(sum / channels as f32);
    }
    mono
}

/// Die Kette Eingangsrate → 16 kHz mono `i16`, gepuffert auf `CHUNK`-Frames.
///
/// Rein rechnerisch (kein Gerät noetig — der Gegenbeweis läuft in Tests):
/// Frames kommen in beliebigen Portionen, verlassen die Kette in Portionen
/// von etwa `CHUNK · 16 000 / input_rate` Frames als `i16`. Der Rest am Ende
/// wird mit Stille aufgefuellt (hoechstens ein Chunk, ~21 ms bei 48 kHz).
pub struct Downsampler {
    resampler: Option<Box<dyn rubato::Resampler<f32>>>,
    buffer: Vec<f32>,
    output: Vec<f32>,
}

impl Downsampler {
    /// Baut die Kette fuer eine Eingangsrate. Bei bereits 16 kHz wird der
    /// Resampler uebergangen (Quell=Gleiches Ziel).
    pub fn new(input_rate: u32) -> Result<Self, AudioError> {
        let resampler = if input_rate == STT_SAMPLE_RATE {
            None
        } else {
            let built = rubato::Fft::<f32>::new(
                input_rate as usize,
                STT_SAMPLE_RATE as usize,
                CHUNK,
                1,
                rubato::FixedSync::Input,
            )
            .map_err(|error| AudioError::Resampler(error.to_string()))?;
            Some(Box::new(built) as Box<dyn rubato::Resampler<f32>>)
        };
        Ok(Self {
            resampler,
            buffer: Vec::new(),
            output: vec![0.0; CHUNK * 2],
        })
    }

    /// Nimmt Mono-Frames (Eingangsrate) und liefert alle fertigen 16-kHz-
    /// `i16`-Frames dieses Aufrufs.
    pub fn push(&mut self, frames: &[f32]) -> Result<Vec<i16>, AudioError> {
        if self.resampler.is_none() {
            // Quell=Gleiches Ziel: nur quantisieren.
            return Ok(frames.iter().copied().map(quantize).collect());
        }
        self.buffer.extend_from_slice(frames);
        let mut out = Vec::new();
        while self.buffer.len() >= CHUNK {
            let chunk: Vec<f32> = self.buffer.drain(..CHUNK).collect();
            out.extend(self.process_chunk(&chunk)?);
        }
        Ok(out)
    }

    /// Nimmt den Rest mit Stille auf und liefert die letzten Frames — am
    /// Ende der Aufnahme genau einmal aufrufen.
    pub fn flush(&mut self) -> Vec<i16> {
        if self.resampler.is_none() {
            let rest: Vec<i16> = self.buffer.drain(..).map(quantize).collect();
            return rest;
        }
        let mut out = Vec::new();
        while !self.buffer.is_empty() {
            let take = self.buffer.len().min(CHUNK);
            let mut chunk: Vec<f32> = self.buffer.drain(..take).collect();
            chunk.resize(CHUNK, 0.0);
            match self.process_chunk(&chunk) {
                Ok(mut frames) => out.append(&mut frames),
                Err(error) => {
                    log::error!("Resampler verweigert den Rest: {error}");
                    break;
                }
            }
        }
        out
    }

    /// Ein fester Chunk durch den FFT-Resampler, dann `i16`.
    fn process_chunk(&mut self, chunk: &[f32]) -> Result<Vec<i16>, AudioError> {
        let Some(resampler) = self.resampler.as_mut() else {
            return Ok(chunk.iter().copied().map(quantize).collect());
        };
        let input = rubato::audioadapter_buffers::direct::InterleavedSlice::new(chunk, 1, CHUNK)
            .map_err(|error| AudioError::Resampler(error.to_string()))?;
        let capacity = resampler.output_frames_max();
        let mut output = std::mem::take(&mut self.output);
        output.resize(capacity.max(1), 0.0);
        let mut adapter = rubato::audioadapter_buffers::direct::InterleavedSlice::new_mut(
            &mut output,
            1,
            capacity,
        )
        .map_err(|error| AudioError::Resampler(error.to_string()))?;
        let (_read, written) = resampler
            .process_into_buffer(&input, &mut adapter, None)
            .map_err(|error| AudioError::Resampler(error.to_string()))?;
        self.output = output;
        Ok(self.output[..written]
            .iter()
            .copied()
            .map(quantize)
            .collect())
    }
}

/// `f32` → `i16` mit Klemmung.
fn quantize(value: f32) -> i16 {
    let scaled = value.clamp(-1.0, 1.0) * 32_767.0;
    scaled as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 s einer 440-Hz-Sinuswelle bei `rate`, Amplitude 0,5.
    fn sine(rate: u32, seconds: f64) -> Vec<f32> {
        let frames = (f64::from(rate) * seconds) as usize;
        (0..frames)
            .map(|frame| {
                let time = frame as f64 / f64::from(rate);
                (2.0 * std::f64::consts::PI * 440.0 * time).sin() as f32 * 0.5
            })
            .collect()
    }

    /// Gegenprobe (bindend): laesst jemand den Resampler weg oder verfaelscht
    /// das Verhaeltnis, liefert die Kette ~48 000 statt ~16 000 Frames und
    /// dieser Test wird rot.
    #[test]
    fn kette_liefert_16k_aus_48k() {
        let mut chain = Downsampler::new(48_000).expect("Kette baut");
        let input = sine(48_000, 1.0);
        let mut out: Vec<i16> = Vec::new();
        // Callback-artige, unregelmaessige Portionen.
        let mut offset = 0;
        while offset < input.len() {
            let take = (offset % 733 + 111).min(input.len() - offset);
            let mut chunk = chain.push(&input[offset..offset + take]).expect("push");
            out.append(&mut chunk);
            offset += take;
        }
        out.extend(chain.flush());
        // 47 Chunks à ~341 Frames ≈ 16 050 — Toleranz ±300.
        assert!(
            (15_800..=16_600).contains(&out.len()),
            "Kette lieferte {} Frames statt ~16 000",
            out.len()
        );
    }

    #[test]
    fn kette_erhaelt_den_pegel_und_keine_stille() {
        let mut chain = Downsampler::new(48_000).expect("Kette baut");
        let input = sine(48_000, 1.0);
        let mut out: Vec<i16> = Vec::new();
        let mut offset = 0;
        while offset < input.len() {
            let take = 1_024.min(input.len() - offset);
            let mut chunk = chain.push(&input[offset..offset + take]).expect("push");
            out.append(&mut chunk);
            offset += take;
        }
        out.extend(chain.flush());
        let rms = (out
            .iter()
            .map(|sample| f64::from(*sample) * f64::from(*sample))
            .sum::<f64>()
            / out.len() as f64)
            .sqrt();
        // Amplitude 0,5 ⇒ RMS ~0,35 ⇒ ~11 500 als i16. Stille waere 0.
        assert!(
            rms > 8_000.0,
            "Pegelpunkt verloren: RMS {rms:.0} statt ~11 500"
        );
    }

    #[test]
    fn quelle_gleich_ziel_laefgt_ohne_resampler() {
        let mut chain = Downsampler::new(STT_SAMPLE_RATE).expect("Kette baut");
        assert!(chain.resampler.is_none());
        let out = chain.push(&sine(16_000, 0.1)).expect("push");
        assert_eq!(out.len(), 1_600);
    }

    /// Die gemessene Falle in Funktion: `mono_frames` rechnet ueber die
    /// **Bytegroesse des Formats** und die Kanalzahl — `len()` haette hier
    /// vier statt zwei Frames geliefert (−50 %, PITFALLS-Struktur).
    #[test]
    fn mono_frames_rechnet_ueber_bytes_und_kanaele() {
        // Zwei Frames, zwei Kanaele, F32: 16 Bytes. Frame 0 ist
        // (links −1, rechts +1), Frame 1 ist (links +1, rechts −1).
        let bytes: Vec<u8> = [-1.0f32, 1.0, 1.0, -1.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let mono = mono_frames(&bytes, cpal::SampleFormat::F32, 2);
        assert_eq!(mono.len(), 2, "Frames, nicht Bytes zaehlen");
        assert_eq!(mono[0], 0.0, "Links −1 und rechts +1 mischen zu 0");
        assert_eq!(mono[1], 0.0);
    }

    #[test]
    fn mono_frames_i16_und_u16() {
        let bytes: Vec<u8> = [i16::MIN, i16::MAX]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let mono = mono_frames(&bytes, cpal::SampleFormat::I16, 1);
        assert_eq!(mono.len(), 2);
        assert!((mono[0] + 1.0).abs() < 1e-3);
        assert!((mono[1] - 1.0).abs() < 1e-3);

        let bytes: Vec<u8> = [0u16, u16::MAX]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let mono = mono_frames(&bytes, cpal::SampleFormat::U16, 1);
        assert_eq!(mono.len(), 2);
        assert!((mono[0] + 1.0).abs() < 1e-3);
        assert!((mono[1] - 1.0).abs() < 1e-3);
    }

    #[test]
    fn quantisierung_klemmt() {
        assert_eq!(quantize(0.0), 0);
        assert_eq!(quantize(1.0), 32_767);
        assert_eq!(quantize(-1.0), -32_767);
        assert_eq!(quantize(2.0), 32_767);
        assert_eq!(quantize(-2.0), -32_767);
    }
}
