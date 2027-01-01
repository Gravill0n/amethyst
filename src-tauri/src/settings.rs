//! App-wide settings: `settings.json` (in the app config dir), beside `rooms.json`. Which types of
//! notification are on, whether the system shows them too, and the user's Archipelago.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

/// Which types of notification are on, for every slot. A field missing from the file is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifyTypes {
    /// New checks in logic.
    pub unlocked: bool,
    /// A slot no longer stuck.
    pub unstuck: bool,
    pub hint: bool,
    /// A slot's goal comes into logic.
    pub goal_achievable: bool,
    /// Any player's goal.
    pub goal_reached: bool,
}

impl Default for NotifyTypes {
    fn default() -> Self {
        NotifyTypes {
            unlocked: true,
            unstuck: true,
            hint: true,
            goal_achievable: true,
            goal_reached: true,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SettingsFile {
    version: u32,
    #[serde(default)]
    notify: NotifyTypes,
    /// Whether the system shows the notifications too.
    #[serde(default)]
    system: bool,
    /// The Archipelago the user chose or set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archipelago: Option<PathBuf>,
}

impl Default for SettingsFile {
    fn default() -> Self {
        SettingsFile {
            version: VERSION,
            notify: NotifyTypes::default(),
            system: false,
            archipelago: None,
        }
    }
}

/// Every write is a read-modify-write of the whole file under this lock, so no part drops another's
/// change.
static WRITE: Mutex<()> = Mutex::new(());

fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

/// The saved settings. A missing file reads as defaults; an unreadable, corrupt or unknown-version
/// one is logged and read as defaults too (the next save replaces it), like a slot's file.
fn read(config_dir: &Path) -> SettingsFile {
    let path = path(config_dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return SettingsFile::default(),
        Err(e) => {
            eprintln!("could not read {}: {e}", path.display());
            return SettingsFile::default();
        }
    };
    let why = match serde_json::from_str::<SettingsFile>(&text) {
        Ok(file) if file.version == VERSION => return file,
        Ok(file) => format!("unknown version {}", file.version),
        Err(e) => e.to_string(),
    };
    eprintln!("ignoring {} ({why})", path.display());
    SettingsFile::default()
}

/// Applies `change` to the saved settings (atomic).
fn update(config_dir: &Path, change: impl FnOnce(&mut SettingsFile)) -> io::Result<()> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = read(config_dir);
    change(&mut file);
    let text = serde_json::to_string_pretty(&file)?;
    crate::write_atomic(&path(config_dir), text.as_bytes())
}

/// The saved types of notification.
pub fn load(config_dir: &Path) -> NotifyTypes {
    read(config_dir).notify
}

/// Saves `types`.
pub fn save(config_dir: &Path, types: NotifyTypes) -> io::Result<()> {
    update(config_dir, |file| file.notify = types)
}

/// Whether the system shows the notifications too.
pub fn system(config_dir: &Path) -> bool {
    read(config_dir).system
}

/// Saves whether the system shows the notifications too.
pub fn save_system(config_dir: &Path, on: bool) -> io::Result<()> {
    update(config_dir, |file| file.system = on)
}

/// The Archipelago the user chose or set up. It may be gone since.
pub fn archipelago(config_dir: &Path) -> Option<PathBuf> {
    read(config_dir).archipelago
}

/// Saves the user's Archipelago.
pub fn save_archipelago(config_dir: &Path, path: &Path) -> io::Result<()> {
    update(config_dir, |file| file.archipelago = Some(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("amethyst-settings-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const NO_HINT: NotifyTypes = NotifyTypes {
        unlocked: true,
        unstuck: true,
        hint: false,
        goal_achievable: true,
        goal_reached: true,
    };

    #[test]
    fn every_type_is_on_without_a_file() {
        let on = serde_json::to_value(load(&temp_dir("missing"))).unwrap();
        assert_eq!(
            on,
            json!({"unlocked": true, "unstuck": true, "hint": true,
                "goal_achievable": true, "goal_reached": true})
        );
    }

    #[test]
    fn saved_types_are_read_back_from_a_versioned_file() {
        let dir = temp_dir("roundtrip");
        save(&dir, NO_HINT).unwrap();
        assert_eq!(load(&dir), NO_HINT);
        let text = fs::read_to_string(dir.join("settings.json")).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            json!({"version": 1, "system": false, "notify": {"unlocked": true, "unstuck": true,
                "hint": false, "goal_achievable": true, "goal_reached": true}})
        );
    }

    #[test]
    fn nothing_goes_to_the_system_until_it_is_switched_on() {
        let dir = temp_dir("system");
        assert!(!system(&dir), "no file");
        fs::write(path(&dir), r#"{"version": 1, "notify": {"hint": false}}"#).unwrap();
        assert!(!system(&dir), "a file from before the switch");
        for on in [true, false] {
            save_system(&dir, on).unwrap();
            assert_eq!(system(&dir), on);
        }
    }

    #[test]
    fn a_field_missing_from_the_file_is_on() {
        let dir = temp_dir("partial");
        for (text, want) in [
            (r#"{"version": 1}"#, NotifyTypes::default()),
            (r#"{"version": 1, "notify": {"hint": false}}"#, NO_HINT),
        ] {
            fs::write(path(&dir), text).unwrap();
            assert_eq!(load(&dir), want, "{text}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_gives_defaults_and_the_next_save_replaces_it() {
        let dir = temp_dir("bad");
        for text in [
            "{",
            "",
            r#"{"notify": {"hint": false}}"#,
            r#"{"version": 2, "notify": {"hint": false}}"#,
            r#"{"version": 1, "notify": {"hint": "no"}}"#,
        ] {
            fs::write(path(&dir), text).unwrap();
            assert_eq!(load(&dir), NotifyTypes::default(), "{text}");
            assert_eq!(fs::read_to_string(path(&dir)).unwrap(), text, "untouched");
            save(&dir, NO_HINT).unwrap();
            assert_eq!(load(&dir), NO_HINT);
        }
    }

    #[test]
    fn saving_a_part_keeps_the_others() {
        let dir = temp_dir("parts");
        // As M5 wrote it, with a field of a later version.
        let old = r#"{"version": 1, "notify": {"hint": false}, "later": 1}"#;
        fs::write(path(&dir), old).unwrap();
        assert_eq!(archipelago(&dir), None);
        save_archipelago(&dir, Path::new("/a/ArchipelagoLauncher")).unwrap();
        assert_eq!(load(&dir), NO_HINT);
        for i in 0..20 {
            let on = i % 2 == 0;
            std::thread::scope(|s| {
                s.spawn(|| save(&dir, NotifyTypes::default()).unwrap());
                s.spawn(|| save_system(&dir, on).unwrap());
                s.spawn(|| save_archipelago(&dir, Path::new("/b/ArchipelagoLauncher")).unwrap());
            });
            assert_eq!(load(&dir), NotifyTypes::default());
            assert_eq!(system(&dir), on);
            assert_eq!(
                archipelago(&dir).unwrap(),
                Path::new("/b/ArchipelagoLauncher")
            );
            save(&dir, NO_HINT).unwrap();
            save_archipelago(&dir, Path::new("/a/ArchipelagoLauncher")).unwrap();
        }
    }
}
