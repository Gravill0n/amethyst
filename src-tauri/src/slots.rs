//! Per-slot choices: `slots/<seed>/<slot>.json` (in the app config dir), holding which pack a slot
//! runs, its [`SlotPrefs`] and, per pack uid, the manual overrides. Seed and slot names come from
//! the AP server, so they are escaped before they touch a path.
//! Also the packs folders searched before M6 (no settings UI yet).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::pack::items::ItemPin;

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

/// A slot's manual overrides for one pack: pinned final states that win over AP data until "Reset
/// to AP data".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overrides {
    /// By layout code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, ItemPin>,
    /// Cleared chest count, by the real section's full ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sections: BTreeMap<String, i64>,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.sections.is_empty()
    }
}

/// What you set for a slot's notifications. A default is left out of the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotPrefs {
    /// None of its changes gives a notification.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// The location id picked as its goal: replaces the known one (see `notify::known_goal`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct SlotFile {
    version: u32,
    pack: PackChoice,
    /// By pack uid, so a variant switch keeps them. Absent in M2 files.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    overrides: BTreeMap<String, Overrides>,
    /// Absent before M5. Its fields sit beside `pack`.
    #[serde(flatten)]
    prefs: SlotPrefs,
}

/// Every write is a read-modify-write of the whole file under this lock, so the pack choice, the
/// overrides and the prefs never drop each other's changes.
// ponytail: one lock for every slot file; per-path locks if saves ever contend.
static WRITE: Mutex<()> = Mutex::new(());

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

/// The file of `slot`. A missing file reads as defaults (`Auto`, no overrides, no prefs); an unreadable,
/// corrupt or unknown-version file is logged and read as defaults too (the next save replaces it).
fn read(config_dir: &Path, seed: &str, slot: &str) -> SlotFile {
    let empty = SlotFile {
        version: VERSION,
        pack: PackChoice::Auto,
        overrides: BTreeMap::new(),
        prefs: SlotPrefs::default(),
    };
    let path = path(config_dir, seed, slot);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return empty,
        Err(e) => {
            eprintln!("could not read {}: {e}", path.display());
            return empty;
        }
    };
    match serde_json::from_str::<SlotFile>(&text) {
        Ok(file) if file.version == VERSION => file,
        Ok(file) => {
            eprintln!(
                "ignoring {} (unknown version {})",
                path.display(),
                file.version
            );
            empty
        }
        Err(e) => {
            eprintln!("ignoring {} ({e})", path.display());
            empty
        }
    }
}

/// Reads the file of `slot`, applies `change` and writes it back (atomic), under [`WRITE`].
fn update(
    config_dir: &Path,
    seed: &str,
    slot: &str,
    change: impl FnOnce(&mut SlotFile),
) -> io::Result<()> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = read(config_dir, seed, slot);
    change(&mut file);
    let text = serde_json::to_string_pretty(&file).expect("SlotFile always serialises");
    crate::write_atomic(&path(config_dir, seed, slot), text.as_bytes())
}

/// The saved choice for `slot` of the room with seed `seed` (`Auto` if none, see [`read`]).
pub fn load(config_dir: &Path, seed: &str, slot: &str) -> PackChoice {
    read(config_dir, seed, slot).pack
}

/// Saves `choice` for `slot` of the room with seed `seed`, keeping the rest.
pub fn save(config_dir: &Path, seed: &str, slot: &str, choice: &PackChoice) -> io::Result<()> {
    update(config_dir, seed, slot, |file| file.pack = choice.clone())
}

/// The saved overrides of pack `uid` for `slot` (empty if none, see [`read`]).
pub fn load_overrides(config_dir: &Path, seed: &str, slot: &str, uid: &str) -> Overrides {
    read(config_dir, seed, slot)
        .overrides
        .remove(uid)
        .unwrap_or_default()
}

/// Saves the overrides of pack `uid` for `slot`, keeping the pack choice, the prefs and other
/// packs' overrides. Empty overrides remove the pack's entry.
pub fn save_overrides(
    config_dir: &Path,
    seed: &str,
    slot: &str,
    uid: &str,
    overrides: &Overrides,
) -> io::Result<()> {
    update(config_dir, seed, slot, |file| {
        if overrides.is_empty() {
            file.overrides.remove(uid);
        } else {
            file.overrides.insert(uid.to_owned(), overrides.clone());
        }
    })
}

/// The saved prefs of `slot` (defaults if none, see [`read`]).
pub fn load_prefs(config_dir: &Path, seed: &str, slot: &str) -> SlotPrefs {
    read(config_dir, seed, slot).prefs
}

/// Applies `change` to the saved prefs of `slot`, keeping the pack choice and the overrides, and
/// returns the new prefs.
pub fn save_prefs(
    config_dir: &Path,
    seed: &str,
    slot: &str,
    change: impl FnOnce(&mut SlotPrefs),
) -> io::Result<SlotPrefs> {
    let mut prefs = SlotPrefs::default();
    update(config_dir, seed, slot, |file| {
        change(&mut file.prefs);
        prefs = file.prefs;
    })?;
    Ok(prefs)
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

    fn pin(count: i64) -> ItemPin {
        ItemPin {
            active: true,
            stage: 1,
            count,
        }
    }

    fn overrides(code: &str, count: i64) -> Overrides {
        Overrides {
            items: BTreeMap::from([(code.to_owned(), pin(count))]),
            sections: BTreeMap::from([("Loc/Sec".to_owned(), 2)]),
        }
    }

    #[test]
    fn m2_file_loads_with_no_overrides() {
        let dir = temp_dir("m2");
        let file = path(&dir, "123", "Alice");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            r#"{"version": 1, "pack": {"uid": "u", "variant": "v"}}"#,
        )
        .unwrap();
        let choice = PackChoice::Pack {
            uid: "u".into(),
            variant: "v".into(),
        };
        assert_eq!(load(&dir, "123", "Alice"), choice);
        assert_eq!(
            load_overrides(&dir, "123", "Alice", "u"),
            Overrides::default()
        );

        // Adding overrides to an M2 file keeps its pack choice.
        save_overrides(&dir, "123", "Alice", "u", &overrides("a", 1)).unwrap();
        assert_eq!(load(&dir, "123", "Alice"), choice);
        assert_eq!(load_overrides(&dir, "123", "Alice", "u"), overrides("a", 1));
    }

    #[test]
    fn pack_and_overrides_saves_keep_each_other() {
        let dir = temp_dir("keep");
        save_overrides(&dir, "123", "Alice", "u", &overrides("a", 1)).unwrap();
        let other = PackChoice::Pack {
            uid: "u".into(),
            variant: "other".into(),
        };
        save(&dir, "123", "Alice", &other).unwrap();
        assert_eq!(load_overrides(&dir, "123", "Alice", "u"), overrides("a", 1));
        save_overrides(&dir, "123", "Alice", "u", &overrides("b", 3)).unwrap();
        assert_eq!(load(&dir, "123", "Alice"), other);
        assert_eq!(load_overrides(&dir, "123", "Alice", "u"), overrides("b", 3));
    }

    /// The saved file of Alice.
    fn on_disk(dir: &Path) -> serde_json::Value {
        let text = fs::read_to_string(path(dir, "123", "Alice")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn prefs_survive_a_reload_and_defaults_leave_no_key() {
        let dir = temp_dir("prefs");
        assert_eq!(load_prefs(&dir, "123", "Alice"), SlotPrefs::default());
        let muted = save_prefs(&dir, "123", "Alice", |p| p.muted = true).unwrap();
        assert_eq!(load_prefs(&dir, "123", "Alice"), muted);
        assert_eq!(
            on_disk(&dir),
            serde_json::json!({"version": 1, "pack": "auto", "muted": true})
        );
        // A second save keeps what the first one set.
        let both = save_prefs(&dir, "123", "Alice", |p| p.goal = Some(-7)).unwrap();
        assert_eq!(
            both,
            SlotPrefs {
                muted: true,
                goal: Some(-7)
            }
        );
        assert_eq!(load_prefs(&dir, "123", "Alice"), both);
        assert_eq!(
            on_disk(&dir),
            serde_json::json!({"version": 1, "pack": "auto", "muted": true, "goal": -7})
        );
        save_prefs(&dir, "123", "Alice", |p| *p = SlotPrefs::default()).unwrap();
        assert_eq!(
            on_disk(&dir),
            serde_json::json!({"version": 1, "pack": "auto"})
        );
        assert_eq!(load_prefs(&dir, "123", "Bob"), SlotPrefs::default());
    }

    #[test]
    fn each_save_keeps_the_prefs_the_pack_and_the_overrides() {
        let pack = PackChoice::Pack {
            uid: "u".into(),
            variant: "v".into(),
        };
        let prefs = SlotPrefs {
            muted: true,
            goal: Some(42),
        };
        type Save<'a> = &'a dyn Fn(&Path);
        let saves: [Save; 3] = [
            &|d| save(d, "123", "Alice", &pack).unwrap(),
            &|d| save_overrides(d, "123", "Alice", "u", &overrides("a", 1)).unwrap(),
            &|d| {
                save_prefs(d, "123", "Alice", |p| *p = prefs).unwrap();
            },
        ];
        // Every order, each save made twice in a row.
        for (n, order) in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ]
        .into_iter()
        .enumerate()
        {
            let dir = temp_dir(&format!("all-three-{n}"));
            for i in order {
                saves[i](&dir);
                saves[i](&dir);
            }
            assert_eq!(load(&dir, "123", "Alice"), pack, "{order:?}");
            assert_eq!(load_prefs(&dir, "123", "Alice"), prefs, "{order:?}");
            assert_eq!(
                load_overrides(&dir, "123", "Alice", "u"),
                overrides("a", 1),
                "{order:?}"
            );
        }
    }

    #[test]
    fn older_and_partial_files_keep_what_they_hold() {
        let dir = temp_dir("partial");
        let file = path(&dir, "123", "Alice");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let m4 = r#""overrides": {"u": {"items": {"a": {"active": true, "stage": 1, "count": 1}},
            "sections": {"Loc/Sec": 2}}}"#;
        for (extra, muted, goal) in [
            ("", false, None),
            (r#", "muted": true"#, true, None),
            (r#", "goal": 5"#, false, Some(5)),
            (r#", "goal": null"#, false, None),
        ] {
            let text = format!(r#"{{"version": 1, "pack": "none", {m4}{extra}}}"#);
            fs::write(&file, &text).unwrap();
            let prefs = SlotPrefs { muted, goal };
            assert_eq!(load_prefs(&dir, "123", "Alice"), prefs, "{extra}");
            let before = on_disk(&dir);

            // Saving what is already there changes nothing, and adds no key.
            save(&dir, "123", "Alice", &PackChoice::None).unwrap();
            save_prefs(&dir, "123", "Alice", |_| ()).unwrap();
            let mut after = on_disk(&dir);
            if extra.contains("null") {
                after["goal"] = serde_json::Value::Null;
            }
            assert_eq!(after, before, "{extra}");
            assert_eq!(load_overrides(&dir, "123", "Alice", "u"), overrides("a", 1));
        }
    }

    #[test]
    fn two_pack_uids_coexist_and_empty_overrides_are_dropped() {
        let dir = temp_dir("uids");
        save_overrides(&dir, "123", "Alice", "u1", &overrides("a", 1)).unwrap();
        save_overrides(&dir, "123", "Alice", "u2", &overrides("b", 2)).unwrap();
        assert_eq!(
            load_overrides(&dir, "123", "Alice", "u1"),
            overrides("a", 1)
        );
        assert_eq!(
            load_overrides(&dir, "123", "Alice", "u2"),
            overrides("b", 2)
        );

        let text = fs::read_to_string(path(&dir, "123", "Alice")).unwrap();
        assert!(text.contains("\n  \"overrides\": {"), "not pretty: {text}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap()["overrides"]["u1"],
            serde_json::json!({
                "items": {"a": {"active": true, "stage": 1, "count": 1}},
                "sections": {"Loc/Sec": 2}
            })
        );

        // Reset: an emptied uid leaves the file, then `overrides` itself goes.
        save_overrides(&dir, "123", "Alice", "u1", &Overrides::default()).unwrap();
        assert_eq!(
            load_overrides(&dir, "123", "Alice", "u2"),
            overrides("b", 2)
        );
        save_overrides(&dir, "123", "Alice", "u2", &Overrides::default()).unwrap();
        let text = fs::read_to_string(path(&dir, "123", "Alice")).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::json!({"version": 1, "pack": "auto"})
        );
    }

    #[test]
    fn concurrent_saves_lose_nothing() {
        let dir = temp_dir("threads");
        std::thread::scope(|s| {
            for t in 0..2 {
                let dir = &dir;
                s.spawn(move || {
                    for i in 0..50 {
                        let uid = format!("u{t}-{i}");
                        save_overrides(dir, "123", "Alice", &uid, &overrides("a", i)).unwrap();
                        if t == 0 {
                            save(dir, "123", "Alice", &PackChoice::None).unwrap();
                            save_prefs(dir, "123", "Alice", |p| p.muted = true).unwrap();
                        } else {
                            save_prefs(dir, "123", "Alice", |p| p.goal = Some(i)).unwrap();
                        }
                    }
                });
            }
        });
        assert_eq!(load(&dir, "123", "Alice"), PackChoice::None);
        let prefs = SlotPrefs {
            muted: true,
            goal: Some(49),
        };
        assert_eq!(load_prefs(&dir, "123", "Alice"), prefs);
        for t in 0..2 {
            for i in 0..50 {
                let uid = format!("u{t}-{i}");
                assert_eq!(
                    load_overrides(&dir, "123", "Alice", &uid),
                    overrides("a", i),
                    "{uid}"
                );
            }
        }
    }

    #[test]
    fn corrupt_file_reads_with_no_overrides() {
        let dir = temp_dir("corrupt-overrides");
        let file = path(&dir, "123", "Alice");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        for text in [
            "{not json",
            r#"{"version": 1, "pack": "none", "overrides": {"u": {"items": {"a": 3}}}}"#,
            r#"{"version": 2, "pack": "none", "overrides": {"u": {"sections": {"x": 1}}}}"#,
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(
                load_overrides(&dir, "123", "Alice", "u"),
                Overrides::default(),
                "{text}"
            );
        }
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
