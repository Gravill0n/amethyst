//! Archipelago client side: wire protocol types, data package cache, slot session.

pub mod datapackage;
pub mod net;
pub mod print;
pub mod protocol;
pub mod session;
pub mod slot;
pub mod ws;

use std::hash::BuildHasher;
use std::time::SystemTime;

/// The `Connect` uuid: 16 hex chars, different per run. `RandomState` is randomly keyed per
/// process.
pub fn run_uuid() -> String {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{:016x}",
        std::hash::RandomState::new().hash_one((now, std::process::id()))
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn uuid_is_16_hex() {
        let u = super::run_uuid();
        assert_eq!(u.len(), 16);
        assert!(u.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(u, super::run_uuid());
    }
}
