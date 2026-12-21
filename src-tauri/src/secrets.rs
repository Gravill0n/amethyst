//! Room passwords, kept only in the OS keyring (Secret Service on Linux, Credential Manager on
//! Windows). Entry: service `amethyst`, user `room:<room id>`. Errors never carry the password.

use std::fmt;

const SERVICE: &str = "amethyst";

#[derive(Clone, Debug, PartialEq)]
pub enum SecretError {
    /// No secret service, or it is locked or denied access.
    Unavailable(String),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            SecretError::Unavailable(why) => write!(f, "no system keyring available: {why}"),
        }
    }
}

impl std::error::Error for SecretError {}

/// Room passwords by room id. A missing entry is `Ok(None)` for `get` and `Ok(())` for `delete`.
pub trait SecretStore {
    fn set(&self, room: &str, pw: &str) -> Result<(), SecretError>;
    fn get(&self, room: &str) -> Result<Option<String>, SecretError>;
    fn delete(&self, room: &str) -> Result<(), SecretError>;
}

/// The OS keyring.
pub struct KeyringStore;

fn entry(room: &str) -> Result<keyring::Entry, SecretError> {
    keyring::Entry::new(SERVICE, &format!("room:{room}")).map_err(unavailable)
}

/// `BadEncoding` holds the stored bytes, so only `Display` (which never prints them) is kept.
fn unavailable(e: keyring::Error) -> SecretError {
    SecretError::Unavailable(e.to_string())
}

/// keyring's Secret Service backend runs its own tokio runtime and blocks on D-Bus: call this from
/// a blocking thread (the app uses tokio's blocking pool), never from inside an async task nor on
/// the UI main thread.
impl SecretStore for KeyringStore {
    fn set(&self, room: &str, pw: &str) -> Result<(), SecretError> {
        entry(room)?.set_password(pw).map_err(unavailable)
    }

    fn get(&self, room: &str) -> Result<Option<String>, SecretError> {
        match entry(room)?.get_password() {
            Ok(pw) => Ok(Some(pw)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(unavailable(e)),
        }
    }

    fn delete(&self, room: &str) -> Result<(), SecretError> {
        match entry(room)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(unavailable(e)),
        }
    }
}

/// In-memory store for tests, so they never touch the real keyring. `unavailable` makes every
/// call fail as if there were no secret service.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryStore {
    secrets: std::sync::Mutex<std::collections::HashMap<String, String>>,
    pub unavailable: bool,
}

#[cfg(test)]
impl MemoryStore {
    fn secrets(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, std::collections::HashMap<String, String>>, SecretError>
    {
        if self.unavailable {
            return Err(SecretError::Unavailable("simulated".into()));
        }
        Ok(self.secrets.lock().unwrap())
    }
}

#[cfg(test)]
impl SecretStore for MemoryStore {
    fn set(&self, room: &str, pw: &str) -> Result<(), SecretError> {
        self.secrets()?.insert(room.into(), pw.into());
        Ok(())
    }

    fn get(&self, room: &str) -> Result<Option<String>, SecretError> {
        Ok(self.secrets()?.get(room).cloned())
    }

    fn delete(&self, room: &str) -> Result<(), SecretError> {
        self.secrets()?.remove(room);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENTINEL: &str = "s3ntinel-hunter2-pw";

    #[test]
    fn memory_set_then_get_returns_the_password() {
        let store = MemoryStore::default();
        store.set("r1", "opensesame").unwrap();
        assert_eq!(store.get("r1").unwrap().as_deref(), Some("opensesame"));
        assert_eq!(store.get("r2").unwrap(), None);
    }

    #[test]
    fn memory_delete_then_get_returns_none() {
        let store = MemoryStore::default();
        store.set("r1", "opensesame").unwrap();
        store.delete("r1").unwrap();
        assert_eq!(store.get("r1").unwrap(), None);
    }

    #[test]
    fn memory_delete_of_a_missing_entry_is_ok() {
        assert_eq!(MemoryStore::default().delete("nope"), Ok(()));
    }

    #[test]
    fn memory_unavailable_fails_every_call_without_the_password() {
        let store = MemoryStore {
            unavailable: true,
            ..Default::default()
        };
        let err = store.set("r1", SENTINEL).unwrap_err();
        assert!(matches!(err, SecretError::Unavailable(_)));
        assert!(!err.to_string().contains(SENTINEL));
        assert!(!format!("{err:?}").contains(SENTINEL));
        assert!(matches!(store.get("r1"), Err(SecretError::Unavailable(_))));
        assert!(matches!(
            store.delete("r1"),
            Err(SecretError::Unavailable(_))
        ));
    }

    #[test]
    fn keyring_errors_map_to_unavailable_without_the_password() {
        let errors = [
            keyring::Error::BadEncoding(SENTINEL.as_bytes().to_vec()),
            keyring::Error::NoStorageAccess("collection is locked".into()),
            keyring::Error::PlatformFailure("no secret service".into()),
            keyring::Error::Invalid("user".into(), "too long".into()),
            keyring::Error::TooLong("user".into(), 255),
        ];
        for e in errors {
            let err = unavailable(e);
            assert!(matches!(err, SecretError::Unavailable(_)));
            assert!(!err.to_string().contains(SENTINEL), "{err}");
            assert!(!format!("{err:?}").contains(SENTINEL), "{err:?}");
        }
    }

    /// Touches the real OS keyring: run by hand with `cargo test --lib secrets -- --ignored`.
    #[test]
    #[ignore]
    fn keyring_round_trip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let room = format!("test-{}-{nanos}", std::process::id());
        let store = KeyringStore;
        store.set(&room, "round-trip-pw").unwrap();
        assert_eq!(store.get(&room).unwrap().as_deref(), Some("round-trip-pw"));
        store.delete(&room).unwrap();
        assert_eq!(store.get(&room).unwrap(), None);
        assert_eq!(store.delete(&room), Ok(()));
    }
}
