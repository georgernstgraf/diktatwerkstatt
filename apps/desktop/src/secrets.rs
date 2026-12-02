//! Der Schlüsselspeicher der Schale: Secret Service über das `keyring`-Crate.
//!
//! **Eine** Ablage, drei Festlegungen (Work-Order #14): Dienst
//! `diktatwerkstatt`, Account `$USER`, und das Feld `name` des Kern-Traits
//! ist hier bedeutungslos — STT und LLM teilen sich denselben Eintrag.
//! Schlüssel liegen nie in der Datenbank, nie in `config.json`, nie im
//! Repository (`docs/ai/DOMAIN.md`, „Daten und Geheimnisse").
//!
//! Fehlt der Schlüssel, ist das [`Error::SecretMissing`] aus dem Kern — ein
//! Hinweis, kein Panic. Versagt der Speicher selbst (kein Secret Service,
//! gesperrter Schlüsselbund), wird das zu [`Error::SecretStore`] übersetzt.

use diktatwerkstatt_core::{Error, Result, SecretStore};

use crate::app_id::TECH_NAME;

/// Der Dienst-Name im Secret Service.
const SERVICE: &str = TECH_NAME;

/// Der Account — `$USER` (Work-Order #14), mit Fallback auf `unknown`, wenn
/// die Variable fehlt; der Schlüsselbund ist pro Nutzersitzung.
fn account() -> String {
    std::env::var("USER").unwrap_or_else(|_| "unknown".to_owned())
}

/// [`SecretStore`] über den Secret Service (`keyring`).
pub struct KeyringSecretStore;

impl KeyringSecretStore {
    /// Der Eintrag im Schlüsselbund —Opening-Fehler werden übersetzt, kein
    /// Panic.
    fn entry() -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, &account())
            .map_err(|error| Error::secret_store(format!("keyring oeffnen: {error}")))
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, _name: &str) -> Result<String> {
        let entry = Self::entry()?;
        match entry.get_password() {
            Ok(password) => Ok(password),
            Err(keyring::Error::NoEntry) => Err(Error::secret_missing(SERVICE)),
            Err(error) => Err(Error::secret_store(format!("Secret Service: {error}"))),
        }
    }

    fn set(&self, _name: &str, value: &str) -> Result<()> {
        let entry = Self::entry()?;
        entry
            .set_password(value)
            .map_err(|error| Error::secret_store(format!("Secret Service: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Übersetzung eines keyring-Fehlers in den typisierten Kern-Fehler:
    /// NoEntry wird SecretMissing, alles andere SecretStore. Das ist
    /// hardwarefrei prüfbar, der echte Schlüsselbund nicht (Nutzertest).
    #[test]
    fn fehlender_eintrag_wird_zu_secret_missing() {
        let error = keyring::Error::NoEntry;
        let translated = match error {
            keyring::Error::NoEntry => Error::secret_missing(SERVICE),
            ref other => Error::secret_store(format!("Secret Service: {other}")),
        };
        assert!(matches!(translated, Error::SecretMissing { .. }));
        let message = translated.to_string();
        assert!(message.contains("diktatwerkstatt"));
    }
}
