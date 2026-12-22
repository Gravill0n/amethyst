//! Per-slot choices: `slots/<seed>/<slot>.json` (in the app config dir), holding which pack a slot
//! runs. Seed and slot names come from the AP server, so they are escaped before they touch a path.
//! Also the packs folders searched before M6 (no settings UI yet).

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

/// Which pack a slot runs. Saved as `"auto"`, `"none"` or `{"uid": …, "variant": …}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackChoice {
    /// The pack matched to the slot's game, if any.
    #[default]
    Auto,
    /// No pack: the slot shows "No logic".
    None,
    #[serde(untagged)]
    Pack { uid: String, variant: String },
}

#[derive(Serialize, Deserialize)]
struct SlotFile {
    version: u32,
    pack: PackChoice,
}

/// `config_dir/slots/<seed>/<slot>.json`, always exactly two levels under `slots`.
pub fn path(config_dir: &Path, seed: &str, slot: &str) -> PathBuf {
    config_dir
        .join("slots")
        .join(component(seed))
        .join(format!("{}.json", component(slot)))
}

/// An injective escape of `name` into one safe file name component: ASCII letters, digits, `-` and
/// `_` stay, every other byte becomes `%XX` (so no `/`, `\`, `.`, `..`, `:` or trailing space).
/// Windows device names (`CON`, `NUL`, `COM1`, …, reserved even with an extension) get their first
/// letter escaped, and the empty name becomes a lone `%`, which no other name produces.
fn component(name: &str) -> String {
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

/// The saved choice for `slot` of the room with seed `seed`. A missing file is `Auto`; an
/// unreadable, corrupt or unknown-version file is logged and read as `Auto` (the next save replaces
/// it).
pub fn load(config_dir: &Path, seed: &str, slot: &str) -> PackChoice {
    let path = path(config_dir, seed, slot);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return PackChoice::Auto,
        Err(e) => {
            eprintln!("could not read {}: {e}", path.display());
            return PackChoice::Auto;
        }
    };
    match serde_json::from_str::<SlotFile>(&text) {
        Ok(file) if file.version == VERSION => file.pack,
        Ok(file) => {
            eprintln!(
                "ignoring {} (unknown version {})",
                path.display(),
                file.version
            );
            PackChoice::Auto
        }
        Err(e) => {
            eprintln!("ignoring {} ({e})", path.display());
            PackChoice::Auto
        }
    }
}

/// Saves `choice` for `slot` of the room with seed `seed` (atomic write).
pub fn save(config_dir: &Path, seed: &str, slot: &str, choice: &PackChoice) -> io::Result<()> {
    let file = SlotFile {
        version: VERSION,
        pack: choice.clone(),
    };
    let text = serde_json::to_string_pretty(&file).expect("SlotFile always serialises");
    crate::write_atomic(&path(config_dir, seed, slot), text.as_bytes())
}

/// The packs folders to scan: `AMETHYST_PACKS_DIR` if set, else PopTracker's default user packs
/// folders that exist. `windows_documents`: the Documents known folder (Tauri's `document_dir()`),
/// used on Windows only.
pub fn pack_dirs(windows_documents: Option<PathBuf>) -> Vec<PathBuf> {
    // PopTracker reads XDG_DOCUMENTS_DIR on non-Windows only, and the Documents known folder
    // (CSIDL_PERSONAL, so OneDrive-redirected too) on Windows (src/core/fs.h:230-251).
    let documents = if cfg!(windows) {
        windows_documents.map(PathBuf::into_os_string)
    } else {
        std::env::var_os("XDG_DOCUMENTS_DIR")
    };
    pack_dirs_from(
        std::env::var_os("AMETHYST_PACKS_DIR"),
        std::env::home_dir(),
        documents,
    )
}

/// PopTracker v0.35.4 `src/poptracker.cpp:339-377` searches, in order: `./packs` (its working
/// dir), `<home>/PopTracker/packs`, `<documents>/PopTracker/packs`, `<documents>/EmoTracker/packs`
/// (opt-in `add_emo_packs`) and `<app dir>/packs`. Only the two user folders apply to us: our
/// working dir and app dir are not PopTracker's. `<documents>` (`src/core/fs.h:230-251`) is
/// `documents` (XDG_DOCUMENTS_DIR, or the Windows known folder) if set and not home, else
/// `<home>/Documents` if it is a folder, else home.
fn pack_dirs_from(
    env: Option<OsString>,
    home: Option<PathBuf>,
    documents: Option<OsString>,
) -> Vec<PathBuf> {
    if let Some(dir) = env.filter(|d| !d.is_empty()) {
        return vec![PathBuf::from(dir)];
    }
    let Some(home) = home.filter(|h| !h.as_os_str().is_empty()) else {
        return Vec::new();
    };
    let documents = match documents.map(PathBuf::from) {
        Some(d) if !d.as_os_str().is_empty() && d != home => d,
        _ if home.join("Documents").is_dir() => home.join("Documents"),
        _ => home.clone(),
    };
    let mut dirs = vec![
        home.join("PopTracker").join("packs"),
        documents.join("PopTracker").join("packs"),
    ];
    dirs.dedup();
    dirs.retain(|d| d.is_dir());
    dirs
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

    #[test]
    fn missing_file_loads_auto() {
        let dir = temp_dir("missing");
        assert_eq!(load(&dir, "123", "Alice"), PackChoice::Auto);
    }

    #[test]
    fn save_then_load_round_trips_each_choice() {
        let dir = temp_dir("roundtrip");
        let pack = PackChoice::Pack {
            uid: "fake_pack".into(),
            variant: "var_logic".into(),
        };
        for choice in [PackChoice::None, pack, PackChoice::Auto] {
            save(&dir, "123", "Alice", &choice).unwrap();
            assert_eq!(load(&dir, "123", "Alice"), choice);
        }
    }

    #[test]
    fn file_format_matches_the_plan() {
        let dir = temp_dir("format");
        let file = |choice: &PackChoice| {
            save(&dir, "123", "Alice", choice).unwrap();
            let text = fs::read_to_string(dir.join("slots/123/Alice.json")).unwrap();
            serde_json::from_str::<serde_json::Value>(&text).unwrap()
        };
        assert_eq!(
            file(&PackChoice::Auto),
            serde_json::json!({"version": 1, "pack": "auto"})
        );
        assert_eq!(
            file(&PackChoice::None),
            serde_json::json!({"version": 1, "pack": "none"})
        );
        assert_eq!(
            file(&PackChoice::Pack {
                uid: "u".into(),
                variant: "v".into()
            }),
            serde_json::json!({"version": 1, "pack": {"uid": "u", "variant": "v"}})
        );
    }

    #[test]
    fn corrupt_or_unknown_version_file_loads_auto() {
        let dir = temp_dir("corrupt");
        let file = path(&dir, "123", "Alice");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        for text in [
            "{not json",
            r#"{"version": 1, "pack": "sometimes"}"#,
            r#"{"version": 2, "pack": "none"}"#,
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(load(&dir, "123", "Alice"), PackChoice::Auto, "{text}");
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
            save(&dir, "123", name, &PackChoice::None).unwrap();
            assert_eq!(load(&dir, "123", name), PackChoice::None, "{name:?}");
        }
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

    #[test]
    fn pack_dirs_prefers_the_env_folder() {
        let home = temp_dir("env");
        fs::create_dir_all(home.join("PopTracker/packs")).unwrap();
        let dirs = pack_dirs_from(Some("/elsewhere/packs".into()), Some(home), None);
        assert_eq!(dirs, [PathBuf::from("/elsewhere/packs")]);
    }

    #[test]
    fn pack_dirs_lists_existing_defaults_only() {
        let home = temp_dir("defaults");
        assert!(pack_dirs_from(None, Some(home.clone()), None).is_empty());

        fs::create_dir_all(home.join("PopTracker/packs")).unwrap();
        assert_eq!(
            pack_dirs_from(Some("".into()), Some(home.clone()), None),
            [home.join("PopTracker/packs")]
        );

        fs::create_dir_all(home.join("Documents/PopTracker/packs")).unwrap();
        assert_eq!(
            pack_dirs_from(None, Some(home.clone()), None),
            [
                home.join("PopTracker/packs"),
                home.join("Documents/PopTracker/packs")
            ]
        );

        // XDG_DOCUMENTS_DIR replaces <home>/Documents, as in PopTracker.
        let docs = home.join("Dokumente");
        fs::create_dir_all(docs.join("PopTracker/packs")).unwrap();
        assert_eq!(
            pack_dirs_from(None, Some(home.clone()), Some(docs.clone().into())),
            [home.join("PopTracker/packs"), docs.join("PopTracker/packs")]
        );

        assert!(pack_dirs_from(None, None, None).is_empty());
    }
}
