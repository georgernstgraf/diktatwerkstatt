//! Woher die API-Schlüssel kommen: der [`SecretStore`].
//!
//! Der Kern weiß nur, **dass** es einen Schlüsselspeicher gibt. Wo der liegt —
//! Windows Credential Manager, Linux Secret Service, macOS Schlüsselbund —
//! entscheidet die Schale (#14). Schlüssel kommen **nie** aus der Datenbank und
//! **nie** aus Dateien (`docs/ai/DOMAIN.md`, „Daten und Geheimnisse"); der
//! Schlüssel fließt nur in den `Authorization: Bearer …`-Header.
//!
//! Fehlt ein Schlüssel, ist das kein Panic, sondern [`Error::SecretMissing`]
//! mit deutscher Handlungsanweisung — der Aufrufer kann den Nutzer informieren
//! und weitermachen.

use crate::error::Result;

/// Liest und schreibt API-Schlüssel.
///
/// Die Implementierungen der Schalen übersetzen ihre Plattformfehler in
/// [`Error::SecretStore`](crate::Error::SecretStore); ein fehlender Schlüssel
/// wird [`Error::SecretMissing`](crate::Error::SecretMissing). Der Kern selbst
/// implementiert diesen Trait nicht — Tests benutzen ein Fake, die Schale
/// (#14) benutzt den Secret Service, den Credential Manager bzw. den
/// Schlüsselbund.
pub trait SecretStore {
    /// Liest den Schlüssel `name`.
    ///
    /// Fehlt er im Speicher, liefert die Implementierung
    /// [`Error::SecretMissing`](crate::Error::SecretMissing) — kein Panic,
    /// kein leerer String.
    fn get(&self, name: &str) -> Result<String>;

    /// Legt den Schlüssel `name` an oder überschreibt ihn.
    fn set(&self, name: &str, value: &str) -> Result<()>;
}
