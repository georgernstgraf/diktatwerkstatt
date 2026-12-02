//! Typisierte Fehler des Kerns.
//!
//! Der Kern panict nie an einer Stelle, an der ein Aufrufer etwas falsch machen
//! kann — eine offene Transkription, ein fehlendes Fragment, ein doppelter
//! Prompt-Alias sind Fehlerwerte (`docs/ai/DOMAIN.md`, Fehlerfälle).

use crate::store::{DiktatId, PromptId};

/// Ergebnis eines Kernvorgangs.
pub type Result<T> = std::result::Result<T, Error>;

/// Was im Kern schiefgehen kann.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Append auf ein Diktat, dessen Transkription noch läuft (Invariante 5).
    #[error("Diktat {id} ist noch offen: die Transkription läuft ({audio_dir})")]
    TranscriptionOpen {
        /// Das betroffene Diktat.
        id: DiktatId,
        /// Sein Arbeitsverzeichnis — der Beweis, dass es noch offen ist.
        audio_dir: String,
    },

    /// Ein Vorgang, der ein offenes Diktat braucht, traf ein abgeschlossenes.
    #[error("Diktat {id} ist bereits abgeschlossen: es hat kein Arbeitsverzeichnis mehr")]
    TranscriptionClosed {
        /// Das betroffene Diktat.
        id: DiktatId,
    },

    /// Das Diktat steht nicht in der Datenbank.
    #[error("Diktat {id} existiert nicht")]
    DiktatNotFound {
        /// Die gesuchte Kennung.
        id: DiktatId,
    },

    /// Der Prompt steht nicht in der Bibliothek.
    #[error("Prompt {id} existiert nicht")]
    PromptNotFound {
        /// Die gesuchte Kennung.
        id: PromptId,
    },

    /// Der Alias ist schon vergeben — `prompt.alias` ist `UNIQUE`.
    #[error("Prompt-Alias {alias:?} ist schon vergeben")]
    AliasTaken {
        /// Der abgelehnte Alias.
        alias: String,
    },

    /// Ein Fragment hat weder `.wav` noch `.txt`; die Verkettung wäre lückenhaft.
    #[error("Fragment {number:03} fehlt: es gibt weder eine .wav noch eine .txt")]
    FragmentMissing {
        /// Die fehlende Fragmentnummer.
        number: u32,
    },

    /// Die Fragmentnummer liegt außerhalb von `001` bis `999`.
    #[error("Fragmentnummer {number} liegt außerhalb von 001 bis 999")]
    FragmentNumber {
        /// Die abgelehnte Nummer.
        number: u32,
    },

    /// Die WAV-Datei ist kein 16-Bit-Mono-PCM.
    #[error("WAV: {0}")]
    Wav(&'static str),

    /// Die Datenbank stammt aus einer neueren Version der App.
    #[error("Schemaversion {found} der Datenbank ist neuer als die unterstützte {supported}")]
    SchemaTooNew {
        /// Was in `PRAGMA user_version` steht.
        found: i64,
        /// Was dieser Kern kennt.
        supported: i64,
    },

    /// SQLite hat den Vorgang abgelehnt.
    #[error("Datenbank: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Das Dateisystem hat den Vorgang abgelehnt.
    #[error("Dateisystem: {0}")]
    Io(#[from] std::io::Error),

    /// Das polierte Transkript enthält ein Konstrukt, das die Lieferung nicht
    /// kennt — Tabelle, Code, Bild, Link, kursiv, Roh-HTML und so weiter.
    ///
    /// Der Fehler wird gemeldet, nicht repariert (`docs/ai/DOMAIN.md`,
    /// „Lieferung").
    #[error("Lieferung: {0}")]
    Delivery(#[from] crate::delivery::DeliveryError),

    /// Der API-Schlüssel fehlt im Schlüsselspeicher.
    ///
    /// Kein Panic — der Aufrufer kann den Nutzer informieren; die Meldung
    /// nennt den Ausweg.
    #[error(
        "API-Schlüssel {name:?} fehlt im Schlüsselspeicher. Bitte ihn in der Schlüsselverwaltung des Systems eintragen (Windows Credential Manager, Linux Secret Service, macOS Schlüsselbund) und erneut versuchen."
    )]
    SecretMissing {
        /// Der gesuchte Name im Schlüsselspeicher.
        name: String,
    },

    /// Der Schlüsselspeicher selbst hat versagt (nicht: der Schlüssel fehlt).
    #[error("Schlüsselspeicher: {message}")]
    SecretStore {
        /// Die Meldung der Plattform-Implementierung.
        message: String,
    },

    /// Der STT-Dienst hat die Anfrage endgültig abgelehnt (4xx außer 429,
    /// nach allen Fallbacks).
    #[error("STT-Dienst lehnt ab (HTTP {status}): {message}")]
    SttStatus {
        /// Der HTTP-Statuscode.
        status: u16,
        /// Die Fehlermeldung des Dienstes.
        message: String,
    },

    /// Der STT-Dienst war nach der Retry-Leiter nicht erreichbar
    /// (Netzfehler oder Timeout). Auf dieser Ebene ist ein späterer erneuter
    /// Versuch sinnvoll — die Fragment-Transkription tut genau das.
    #[error("STT-Dienst nach {attempts} Versuchen nicht erreichbar: {cause}")]
    SttUnreachable {
        /// Die Zahl der Versuche (Default-Leiter: 3).
        attempts: u32,
        /// Die Ursache als Text.
        cause: String,
    },

    /// Der STT-Dienst war überlastet (429/5xx) und blieb es über die ganze
    /// Retry-Leiter.
    #[error("STT-Dienst überlastet (HTTP {status}) nach {attempts} Versuchen")]
    SttOverloaded {
        /// Der letzte HTTP-Statuscode.
        status: u16,
        /// Die Zahl der Versuche (Default-Leiter: 3).
        attempts: u32,
    },

    /// Die STT-Antwort behauptet Text, liefert aber keine oder leere
    /// `words[]`.
    ///
    /// Der Kern rekonstruiert den Text aus `words[]` — die Wort-Zeitstempel
    /// werden ohnehin für die Naht-Reparatur gebraucht — und nimmt das
    /// `text`-Feld dafür nicht als Ersatz (#6: es ist langfristig unzuverlässig
    /// segmentiert). Beides leer gilt als Stille und **ist kein** Fehler.
    #[error(
        "STT-Antwort ohne Wort-Zeitstempel: der Dienst meldet {chars} Zeichen Text, aber keine oder leere words[]. Der Text wird aus words[] rekonstruiert, das text-Feld ist dafür kein Ersatz."
    )]
    WordsMissing {
        /// Länge des gemeldeten (ungenutzten) Texts — Zahl, nie Inhalt.
        chars: usize,
    },

    /// Die STT-Antwort ließ sich nicht verstehen (kein gültiges JSON, keine
    /// Form, die der Kern kennt).
    #[error("STT-Antwort unverständlich: {message}")]
    SttMalformed {
        /// Was daran unverständlich war.
        message: String,
    },

    /// Eine konditionierte Naht wurde verlangt, aber das Vorfragment fehlt im
    /// Speicher.
    ///
    /// Der Pre-roll wird aus den Samples des Vorfragments **im Speicher**
    /// geschnitten — dafür gibt es keine Datei. Wer das Vorfragment nicht
    /// mitgibt, hat die Fragmentfolge außerhalb des Kerns verdreht.
    #[error(
        "Fragment {number:03} soll eine konditionierte Naht uploaden, aber das Vorfragment fehlt im Speicher"
    )]
    SeamMissingPrevious {
        /// Die Nummer des Fragments, dessen Naht nicht konditioniert werden kann.
        number: u32,
    },

    /// Die Fragment-Transkription hat ihre Obergrenze erreicht; die `.wav`
    /// bleibt liegen und der Aufruf kann wiederholt werden.
    #[error(
        "Fragment {number:03} wurde nach {attempts} Runden nicht angenommen; die .wav bleibt im Arbeitsverzeichnis liegen"
    )]
    FragmentExhausted {
        /// Die Nummer des Fragments.
        number: u32,
        /// Die Zahl der Runden (je Runde läuft die Retry-Leiter).
        attempts: u32,
    },

    /// Der LLM-Dienst hat die Anfrage endgültig abgelehnt (4xx außer 429).
    #[error("LLM-Dienst lehnt ab (HTTP {status}): {message}")]
    LlmStatus {
        /// Der HTTP-Statuscode.
        status: u16,
        /// Die Fehlermeldung des Dienstes.
        message: String,
    },

    /// Der LLM-Dienst war nach der Retry-Leiter nicht erreichbar
    /// (Netzfehler oder Timeout).
    #[error("LLM-Dienst nach {attempts} Versuchen nicht erreichbar: {cause}")]
    LlmUnreachable {
        /// Die Zahl der Versuche (Default-Leiter: 3).
        attempts: u32,
        /// Die Ursache als Text.
        cause: String,
    },

    /// Der LLM-Dienst war überlastet (429/5xx) und blieb es über die ganze
    /// Retry-Leiter.
    #[error("LLM-Dienst überlastet (HTTP {status}) nach {attempts} Versuchen")]
    LlmOverloaded {
        /// Der letzte HTTP-Statuscode.
        status: u16,
        /// Die Zahl der Versuche (Default-Leiter: 3).
        attempts: u32,
    },

    /// Das rohe Transkript passt nicht in den Kontext des Modells.
    ///
    /// Der Kern kürzt **nie** und zerlegt **nie** in Abschnitte (#6) — die
    /// Meldung nennt den Ausweg: ein Modell mit größerem Kontext.
    #[error(
        "Das Transkript passt nicht in den Kontext des Modells: {message}. Der Kern kürzt nie — bitte ein Modell mit größerem Kontext wählen."
    )]
    LlmTooLarge {
        /// Die Meldung des Dienstes zur Kontextgrenze.
        message: String,
    },

    /// Die LLM-Ausgabe wurde an der Token-Obergrenze abgeschnitten
    /// (`finish_reason == "length"`).
    ///
    /// Abgeschnittenen Text liefert der Kern nicht (#6: nie kürzen) —
    /// erhöhe die Ausgabelänge oder wähle ein anderes Modell.
    #[error(
        "Die LLM-Ausgabe wurde an der Token-Obergrenze abgeschnitten (finish_reason=length). Der Kern liefert nie abgeschnittenen Text."
    )]
    LlmTruncated,

    /// Die LLM-Antwort trägt keinen Text.
    #[error("Die LLM-Antwort ist leer (kein choices[0].message.content).")]
    LlmEmpty,

    /// Die LLM-Antwort ließ sich nicht verstehen (kein gültiges JSON, keine
    /// Form, die der Kern kennt).
    #[error("LLM-Antwort unverständlich: {message}")]
    LlmMalformed {
        /// Was daran unverständlich war.
        message: String,
    },

    /// „Diktieren poliert" ohne gewählte Prompt-Auswahl — der Aufruf wird
    /// verweigert, statt still roh zu liefern (`docs/ai/DOMAIN.md`,
    /// „Ablauf: poliert"). Der Zustand bleibt, wo er war; es entsteht kein
    /// Diktat.
    #[error(
        "Kein User-Prompt gewählt: „diktieren poliert“ braucht eine Prompt-Auswahl der Workbench. Bitte dort eine Auswahl treffen — still roh geliefert wird nie."
    )]
    PromptChoiceMissing,
}

impl Error {
    /// Baut [`Error::SecretMissing`].
    ///
    /// Öffentlich, weil `#[non_exhaustive]` die Variantenkonstruktion
    /// außerhalb des Kerns verbietet — und gerade die
    /// [`SecretStore`](crate::SecretStore)-Implementierungen (Schale #14,
    /// Test-Fakes) diesen Fehler melden sollen.
    pub fn secret_missing(name: impl Into<String>) -> Self {
        Self::SecretMissing { name: name.into() }
    }

    /// Baut [`Error::SecretStore`] — dasselbe Argument wie
    /// [`Error::secret_missing`]: Plattform-Implementierungen übersetzen
    /// ihre Fehler hierher.
    pub fn secret_store(message: impl Into<String>) -> Self {
        Self::SecretStore {
            message: message.into(),
        }
    }
}
