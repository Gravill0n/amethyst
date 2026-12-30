//! Per-slot files: `slots/<seed>/<slot>.json` (in the app config dir), holding whether you silenced
//! the slot. Seed and slot names come from the AP server, so they are escaped before they touch a
//! path.
//! Also where a slot's YAML is kept.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

/// Other keys are ignored, and gone at the next save: before M6 files also held a pack choice,
/// manual overrides and a picked goal.
#[derive(Serialize, Deserialize)]
struct SlotFile {
    version: u32,
    /// None of the slot's changes gives a notification. Left out of the file when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    muted: bool,
}

/// `config_dir/slots/<seed>/<slot>.json`, always exactly two levels under `slots`.
pub fn path(config_dir: &Path, seed: &str, slot: &str) -> PathBuf {
    config_dir
        .join("slots")
        .join(component(seed))
        .join(format!("{}.json", component(slot)))
}

/// `config_dir/yamls/<seed>/<slot>`: where the helper keeps the slot's YAML, as `slot.yaml`.
pub fn yaml_dir(config_dir: &Path, seed: &str, slot: &str) -> PathBuf {
    (config_dir.join("yamls"))
        .join(component(seed))
        .join(component(slot))
}

/// An injective escape of `name` into one safe file name component: ASCII letters, digits, `-` and
/// `_` stay, every other byte becomes `%XX` (so no `/`, `\`, `.`, `..`, `:` or trailing space).
/// Windows device names (`CON`, `NUL`, `COM1`, …, reserved even with an extension) get their first
/// letter escaped, and the empty name becomes a lone `%`, which no other name produces.
pub(crate) fn component(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    let upper = out.to_ascii_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if device {
        out = format!("%{:02X}{}", out.as_bytes()[0], &out[1..]);
    }
    if out.is_empty() {
        out.push('%');
    }
    out
}

/// Whether `slot` of the room with seed `seed` is silenced. A missing file reads as not; an
/// unreadable, corrupt or unknown-version file is logged and reads as not too (the next save
/// replaces it).
pub fn load_muted(config_dir: &Path, seed: &str, slot: &str) -> bool {
    let path = path(config_dir, seed, slot);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
        Err(e) => {
            eprintln!("could not read {}: {e}", path.display());
            return false;
        }
    };
    match serde_json::from_str::<SlotFile>(&text) {
        Ok(file) if file.version == VERSION => file.muted,
        Ok(file) => {
            eprintln!(
                "ignoring {} (unknown version {})",
                path.display(),
                file.version
            );
            false
        }
        Err(e) => {
            eprintln!("ignoring {} ({e})", path.display());
            false
        }
    }
}

/// Saves whether `slot` of the room with seed `seed` is silenced. The mute is all the file holds,
/// so it is written whole (atomic).
pub fn save_muted(config_dir: &Path, seed: &str, slot: &str, muted: bool) -> io::Result<()> {
    let file = SlotFile {
        version: VERSION,
        muted,
    };
    let text = serde_json::to_string_pretty(&file).expect("SlotFile always serialises");
    crate::write_atomic(&path(config_dir, seed, slot), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("amethyst-slots-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Alice's file in `dir`, with its folder made.
    fn alice(dir: &Path) -> PathBuf {
        let file = path(dir, "123", "Alice");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        file
    }

    fn on_disk(file: &Path) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    }

    #[test]
    fn the_mute_survives_a_reload_and_is_all_the_file_holds() {
        let dir = temp_dir("mute");
        assert!(!load_muted(&dir, "123", "Alice"), "no file");
        for (muted, want) in [
            (true, serde_json::json!({"version": 1, "muted": true})),
            (false, serde_json::json!({"version": 1})),
        ] {
            save_muted(&dir, "123", "Alice", muted).unwrap();
            assert_eq!(load_muted(&dir, "123", "Alice"), muted);
            assert_eq!(on_disk(&dir.join("slots/123/Alice.json")), want);
        }
        save_muted(&dir, "123", "Alice", true).unwrap();
        assert!(!load_muted(&dir, "123", "Bob"));
    }

    #[test]
    fn older_files_keep_their_mute_and_lose_the_rest() {
        let dir = temp_dir("older");
        let file = alice(&dir);
        let m3 = r#""overrides": {"u": {"items": {"a": {"active": true, "stage": 1, "count": 1}},
            "sections": {"Loc/Sec": 2}}}"#;
        for (keys, muted) in [
            // M2, M3, M5.
            (r#""pack": {"uid": "u", "variant": "v"}"#.to_owned(), false),
            (format!(r#""pack": "none", {m3}"#), false),
            (r#""pack": "auto", "muted": true"#.to_owned(), true),
            (
                format!(r#""pack": "auto", {m3}, "muted": true, "goal": -7"#),
                true,
            ),
            (r#""pack": "auto", "goal": 5"#.to_owned(), false),
            // What is ignored can't lose the mute, whatever it holds.
            (r#""pack": "sometimes", "muted": true"#.to_owned(), true),
            (
                r#""pack": 3, "overrides": [], "goal": "x", "muted": true"#.to_owned(),
                true,
            ),
        ] {
            fs::write(&file, format!(r#"{{"version": 1, {keys}}}"#)).unwrap();
            assert_eq!(load_muted(&dir, "123", "Alice"), muted, "{keys}");
            save_muted(&dir, "123", "Alice", true).unwrap();
            assert_eq!(
                on_disk(&file),
                serde_json::json!({"version": 1, "muted": true}),
                "{keys}"
            );
        }
    }

    #[test]
    fn concurrent_saves_leave_a_whole_file() {
        let dir = temp_dir("threads");
        save_muted(&dir, "123", "Alice", true).unwrap();
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    for _ in 0..50 {
                        save_muted(&dir, "123", "Alice", true).unwrap();
                        assert!(load_muted(&dir, "123", "Alice"));
                    }
                });
            }
        });
        let left = fs::read_dir(dir.join("slots/123")).unwrap().count();
        assert_eq!(left, 1, "no temp file stays");
    }

    #[test]
    fn a_corrupt_or_unknown_version_file_is_not_muted() {
        let dir = temp_dir("corrupt");
        let file = alice(&dir);
        for text in [
            "{not json",
            r#"{"muted": true}"#,
            r#"{"version": 1, "muted": "yes"}"#,
            r#"{"version": 2, "muted": true}"#,
        ] {
            fs::write(&file, text).unwrap();
            assert!(!load_muted(&dir, "123", "Alice"), "{text}");
            save_muted(&dir, "123", "Alice", true).unwrap();
            assert!(load_muted(&dir, "123", "Alice"), "replaced: {text}");
        }
    }

    #[test]
    fn hostile_names_stay_inside_slots_and_never_collide() {
        let dir = temp_dir("hostile");
        let slots = dir.join("slots");
        let names = [
            "..",
            ".",
            "",
            "/",
            "../../etc/passwd",
            "a/b",
            "a\\b",
            "a%2Fb",
            "a_b",
            "C:x",
            "CON",
            "con",
            "COM1",
            "lpt9",
            "x ",
            "x.",
            "%",
            "Ålice",
        ];
        let mut seen = std::collections::HashSet::new();
        for name in names {
            for (seed, slot) in [(name, "Alice"), ("123", name)] {
                let p = path(&dir, seed, slot);
                let rel = p.strip_prefix(&slots).unwrap();
                let parts: Vec<_> = rel.components().collect();
                assert_eq!(parts.len(), 2, "{name:?} -> {}", p.display());
                assert!(
                    parts
                        .iter()
                        .all(|c| matches!(c, std::path::Component::Normal(_))),
                    "{name:?} -> {}",
                    p.display()
                );
                assert!(seen.insert(p.clone()), "{name:?} collides: {}", p.display());
            }
            save_muted(&dir, "123", name, true).unwrap();
            assert!(load_muted(&dir, "123", name), "{name:?}");
        }
        // A YAML's folder has the same two levels.
        let yamls = yaml_dir(&dir, "../1", "a/b");
        assert_eq!(yamls, dir.join("yamls/%2E%2E%2F1/a%2Fb"));
        // Nothing was written outside `slots`.
        let mut top: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        top.sort();
        assert_eq!(top, ["slots"]);
    }

    #[test]
    fn device_names_are_escaped() {
        assert_eq!(component("CON"), "%43ON");
        assert_eq!(component("com1"), "%63om1");
        assert_eq!(component("CONSOLE"), "CONSOLE");
        assert_eq!(component("Gravi_Emerald"), "Gravi_Emerald");
    }
}
