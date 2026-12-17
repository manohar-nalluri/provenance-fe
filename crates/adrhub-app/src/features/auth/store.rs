//! Persistent storage for Google's refresh token (the macOS Keychain).

#[cfg(test)]
use std::sync::Mutex;

pub trait CredentialStore: Send + Sync {
    fn load(&self) -> Result<Option<String>, String>;
    fn save(&self, refresh_token: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

pub struct Keychain {
    entry: keyring::Entry,
}

impl Keychain {
    pub fn new() -> Result<Self, String> {
        keyring::Entry::new("io.foxsense.provenance", "google-refresh-token")
            .map(|entry| Self { entry })
            .map_err(|e| e.to_string())
    }
}

impl CredentialStore for Keychain {
    fn load(&self) -> Result<Option<String>, String> {
        match self.entry.get_password() {
            Ok(t) => Ok(Some(t)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn save(&self, refresh_token: &str) -> Result<(), String> {
        self.entry.set_password(refresh_token).map_err(|e| e.to_string())
    }
    fn delete(&self) -> Result<(), String> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub struct MemoryStore(Mutex<Option<String>>);

#[cfg(test)]
impl CredentialStore for MemoryStore {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, t: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(t.to_owned());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}
