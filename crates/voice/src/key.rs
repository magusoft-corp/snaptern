//! The user's ElevenLabs API key.
//!
//! It is kept in the system's credential store: the Keychain on macOS, Credential Manager on
//! Windows (this computer only, never roaming) and the Secret Service on Linux (GNOME Keyring,
//! KWallet or KeePassXC). Where no store answers (a server without a desktop session, a
//! sandbox without access), it is kept in memory until Snaptern quits, never in a file.
//! `SNAPTERN_ELEVENLABS_API_KEY` (or `ELEVENLABS_API_KEY`) overrides both, for scripts and
//! AI agents.
//!
//! The key never goes into settings, projects, logs or command lines: [`ApiKey`] prints as
//! `ApiKey(…)`, and its memory is wiped when it is dropped.

use std::sync::{Mutex, OnceLock};
use zeroize::Zeroizing;

/// Environment variables read before the credential store, in this order.
pub const ENV_VARS: [&str; 2] = ["SNAPTERN_ELEVENLABS_API_KEY", "ELEVENLABS_API_KEY"];
const SERVICE: &str = "Snaptern";
const USER: &str = "ElevenLabs API key";
/// Longest key accepted (ElevenLabs keys are about 50 characters).
const MAX_LEN: usize = 256;

/// An API key; its memory is wiped when dropped and it never prints.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(Zeroizing<String>);

impl ApiKey {
    /// A key as typed or pasted: surrounding spaces and quotes are dropped. `None` when it
    /// can't be a key (empty, inner spaces, control characters, too long).
    pub fn parse(text: &str) -> Option<ApiKey> {
        let key = text.trim().trim_matches(|c| c == '"' || c == '\'').trim();
        let ok =
            !key.is_empty() && key.len() <= MAX_LEN && key.chars().all(|c| c.is_ascii_graphic());
        ok.then(|| ApiKey(Zeroizing::new(key.to_string())))
    }

    /// The key itself, only for the request header.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `sk_…3f9a`: enough to recognise the key, not to use it.
    pub fn masked(&self) -> String {
        let k = self.0.as_str();
        let tail: String = k
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let head: String = k.chars().take(3).collect();
        if k.chars().count() <= 8 {
            format!("…{tail}")
        } else {
            format!("{head}…{tail}")
        }
    }
}

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiKey(…)")
    }
}

/// Where the key in use comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    /// `SNAPTERN_ELEVENLABS_API_KEY` or `ELEVENLABS_API_KEY`.
    Environment,
    /// The system's credential store ([`store_name`]).
    Store,
    /// Memory only, until Snaptern quits: no credential store answered.
    Session,
}

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("that doesn't look like an API key")]
    Invalid,
    #[error("the {store} couldn't be used: {reason}")]
    Store { store: &'static str, reason: String },
}

/// The credential store's name as people know it.
pub fn store_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Keychain"
    } else if cfg!(windows) {
        "Windows Credential Manager"
    } else {
        "system keyring"
    }
}

fn session() -> &'static Mutex<Option<ApiKey>> {
    static SESSION: Mutex<Option<ApiKey>> = Mutex::new(None);
    &SESSION
}

fn lock_session() -> std::sync::MutexGuard<'static, Option<ApiKey>> {
    session().lock().unwrap_or_else(|e| e.into_inner())
}

/// The key from the environment, if set.
pub fn env_key() -> Option<ApiKey> {
    ENV_VARS
        .iter()
        .find_map(|v| std::env::var(v).ok().and_then(|k| ApiKey::parse(&k)))
}

/// Sets the platform's store as keyring-core's default, once.
fn init_store() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new();
        #[cfg(windows)]
        let store = windows_native_keyring_store::Store::new();
        #[cfg(target_os = "linux")]
        let store = zbus_secret_service_keyring_store::Store::new();
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        let store: keyring_core::Result<std::sync::Arc<keyring_core::mock::Store>> = Err(
            keyring_core::Error::NotSupportedByStore("no credential store".into()),
        );
        let store = store.map_err(|e| e.to_string())?;
        keyring_core::set_default_store(store);
        Ok(())
    })
    .clone()
}

fn entry() -> Result<keyring_core::Entry, KeyError> {
    entry_named(USER)
}

fn entry_named(user: &str) -> Result<keyring_core::Entry, KeyError> {
    let fail = |reason: String| KeyError::Store {
        store: store_name(),
        reason,
    };
    init_store().map_err(fail)?;
    // Windows: this computer only. The default would roam with a domain profile.
    let mods = std::collections::HashMap::from([("persistence", "Local")]);
    let made = if cfg!(windows) {
        keyring_core::Entry::new_with_modifiers(SERVICE, user, &mods)
    } else {
        keyring_core::Entry::new(SERVICE, user)
    };
    made.map_err(|e| fail(e.to_string()))
}

/// The key saved in the credential store, if any.
pub fn stored_key() -> Result<Option<ApiKey>, KeyError> {
    let entry = entry()?;
    match entry.get_password() {
        Ok(k) => Ok(ApiKey::parse(&Zeroizing::new(k))),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(e) => Err(KeyError::Store {
            store: store_name(),
            reason: e.to_string(),
        }),
    }
}

/// The key to use and where it comes from: the environment, then a key kept for this session,
/// then the credential store. A store that can't be read counts as no key (logged).
pub fn load() -> Option<(ApiKey, KeySource)> {
    if let Some(k) = env_key() {
        return Some((k, KeySource::Environment));
    }
    if let Some(k) = lock_session().clone() {
        return Some((k, KeySource::Session));
    }
    match stored_key() {
        Ok(k) => k.map(|k| (k, KeySource::Store)),
        Err(e) => {
            log::warn!("ElevenLabs key: {e}");
            None
        }
    }
}

/// Saves `text` as the key: in the credential store, else for this session only (the
/// returned source says which, and the error why the store failed).
pub fn save(text: &str) -> Result<(KeySource, Option<KeyError>), KeyError> {
    let key = ApiKey::parse(text).ok_or(KeyError::Invalid)?;
    let stored = entry().and_then(|e| {
        e.set_password(key.expose()).map_err(|e| KeyError::Store {
            store: store_name(),
            reason: e.to_string(),
        })
    });
    match stored {
        Ok(()) => {
            *lock_session() = None;
            Ok((KeySource::Store, None))
        }
        Err(e) => {
            log::warn!("ElevenLabs key kept for this session only: {e}");
            *lock_session() = Some(key);
            Ok((KeySource::Session, Some(e)))
        }
    }
}

/// Forgets the key: the session's copy and the credential store's.
pub fn remove() -> Result<(), KeyError> {
    *lock_session() = None;
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(e) => Err(KeyError::Store {
            store: store_name(),
            reason: e.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_cleaned_up_and_never_print() {
        let k = ApiKey::parse("  \"sk_0123456789abcdef3f9a\"\n").unwrap();
        assert_eq!(k.expose(), "sk_0123456789abcdef3f9a");
        assert_eq!(k.masked(), "sk_…3f9a");
        assert_eq!(format!("{k:?}"), "ApiKey(…)");
        assert!(!format!("{:?}", Some(&k)).contains("0123"));
        assert_eq!(ApiKey::parse("short").unwrap().masked(), "…hort");
        assert!(ApiKey::parse("").is_none());
        assert!(ApiKey::parse("two words").is_none());
        assert!(ApiKey::parse(&"x".repeat(300)).is_none());
    }

    /// Saves, reads and removes a test entry (not the real key) in this computer's
    /// credential store. Run by hand: `cargo test -p snaptern-voice -- --ignored`.
    #[test]
    #[ignore]
    fn round_trip_through_the_system_store() {
        let e = entry_named("Snaptern test entry").unwrap();
        e.set_password("sk_snaptern_test_key_0000").unwrap();
        let again = entry_named("Snaptern test entry").unwrap();
        assert_eq!(again.get_password().unwrap(), "sk_snaptern_test_key_0000");
        again.delete_credential().unwrap();
        assert!(matches!(
            entry_named("Snaptern test entry").unwrap().get_password(),
            Err(keyring_core::Error::NoEntry)
        ));
    }
}
