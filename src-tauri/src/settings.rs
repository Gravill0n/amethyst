//! App-wide settings: `settings.json` (in the app config dir), beside `rooms.json`. For now, which
//! types of notification are on.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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
}

fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

/// The saved types. A missing file reads as defaults; an unreadable, corrupt or unknown-version one
/// is logged and read as defaults too (the next save replaces it), like a slot's file.
pub fn load(config_dir: &Path) -> NotifyTypes {
    let path = path(config_dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return NotifyTypes::default(),
        Err(e) => {
            eprintln!("could not read {}: {e}", path.display());
            return NotifyTypes::default();
        }
    };
    let why = match serde_json::from_str::<SettingsFile>(&text) {
        Ok(file) if file.version == VERSION => return file.notify,
        Ok(file) => format!("unknown version {}", file.version),
        Err(e) => e.to_string(),
    };
    eprintln!("ignoring {} ({why})", path.display());
    NotifyTypes::default()
}

/// Saves `types` (atomic).
pub fn save(config_dir: &Path, types: NotifyTypes) -> io::Result<()> {
    let file = SettingsFile {
        version: VERSION,
        notify: types,
    };
    let text = serde_json::to_string_pretty(&file).expect("SettingsFile always serialises");
    crate::write_atomic(&path(config_dir), text.as_bytes())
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
            json!({"version": 1, "notify": {"unlocked": true, "unstuck": true, "hint": false,
                "goal_achievable": true, "goal_reached": true}})
        );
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
}
