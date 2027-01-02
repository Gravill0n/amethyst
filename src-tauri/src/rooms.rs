//! Saved rooms: `rooms.json` (in the app config dir), holding every room's connection details and
//! which one is active. Room passwords never go here: a room only records `has_password`, and the
//! password itself lives in the OS keyring.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::webtracker::WebTracker;

pub type RoomId = String;

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomsFile {
    pub version: u32,
    pub active: Option<RoomId>,
    pub rooms: Vec<Room>,
}

impl Default for RoomsFile {
    fn default() -> Self {
        RoomsFile {
            version: VERSION,
            active: None,
            rooms: Vec::new(),
        }
    }
}

/// One saved room. There is deliberately no password field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub id: RoomId,
    pub name: String,
    pub server: String,
    pub has_password: bool,
    pub known_slot: String,
    pub seed_name: String,
    pub my_slots: Vec<String>,
    /// Every player slot of the room's team, from the setup probe.
    pub slots: Vec<ProbeSlot>,
    /// Hosted rooms: the WebHost tracker other players' rows are read from. Absent in M1 files.
    #[serde(default)]
    pub web_tracker: Option<WebTracker>,
    /// The team of `slots`. Absent (0) in M1 files.
    #[serde(default)]
    pub team: i64,
}

/// The host of a server address (`[ws[s]://]host[:port]`), lowercased.
pub fn server_host(server: &str) -> String {
    let rest = server
        .strip_prefix("wss://")
        .or_else(|| server.strip_prefix("ws://"))
        .unwrap_or(server);
    let host = match rest.find(']') {
        Some(end) if rest.starts_with('[') => &rest[..=end],
        _ => rest.split(':').next().unwrap_or(rest),
    };
    host.to_ascii_lowercase()
}

impl Room {
    /// Whether its host closes it when nobody plays, as archipelago.gg does, until someone opens its
    /// page again.
    pub fn sleeps(&self) -> bool {
        self.web_tracker.is_some() || server_host(&self.server) == "archipelago.gg"
    }
}

/// One player slot of a room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProbeSlot {
    pub slot: i64,
    pub name: String,
    pub game: String,
}

/// A room as the web UI sees it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoomSummary {
    pub id: RoomId,
    pub name: String,
    pub server: String,
    pub has_password: bool,
    pub seed_name: String,
    pub my_slots: Vec<String>,
}

impl From<&Room> for RoomSummary {
    fn from(r: &Room) -> Self {
        RoomSummary {
            id: r.id.clone(),
            name: r.name.clone(),
            server: r.server.clone(),
            has_password: r.has_password,
            seed_name: r.seed_name.clone(),
            my_slots: r.my_slots.clone(),
        }
    }
}

/// A room as the edit screen sees it: everything but the password, which never leaves the keyring.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoomEdit {
    pub id: RoomId,
    pub name: String,
    pub server: String,
    pub has_password: bool,
    pub known_slot: String,
    pub seed_name: String,
    pub team: i64,
    pub my_slots: Vec<String>,
    pub slots: Vec<ProbeSlot>,
    pub web_tracker: Option<WebTracker>,
}

impl From<&Room> for RoomEdit {
    fn from(r: &Room) -> Self {
        RoomEdit {
            id: r.id.clone(),
            name: r.name.clone(),
            server: r.server.clone(),
            has_password: r.has_password,
            known_slot: r.known_slot.clone(),
            seed_name: r.seed_name.clone(),
            team: r.team,
            my_slots: r.my_slots.clone(),
            slots: r.slots.clone(),
            web_tracker: r.web_tracker.clone(),
        }
    }
}

/// Reads `path`. A missing or unreadable file gives no rooms. A corrupt or unknown-version file is
/// set aside as `<path>.bad-<unix secs>` (so the next save can't destroy it) and gives no rooms.
pub fn load(path: &Path) -> RoomsFile {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return RoomsFile::default(),
        Err(e) => {
            eprintln!("could not read {}: {e}", path.display());
            return RoomsFile::default();
        }
    };
    let why = match serde_json::from_str::<RoomsFile>(&text) {
        Ok(file) if file.version == VERSION => return file,
        Ok(file) => format!("unknown version {}", file.version),
        Err(e) => e.to_string(),
    };
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut bad = path.as_os_str().to_owned();
    bad.push(format!(".bad-{secs}"));
    let bad = PathBuf::from(bad);
    match fs::rename(path, &bad) {
        Ok(()) => eprintln!(
            "ignoring {} ({why}): kept as {}",
            path.display(),
            bad.display()
        ),
        Err(e) => eprintln!(
            "ignoring {} ({why}); could not set it aside: {e}",
            path.display()
        ),
    }
    RoomsFile::default()
}

/// Writes `file` to `path` through a temp file and a rename, so `path` is never left truncated.
pub fn save(path: &Path, file: &RoomsFile) -> io::Result<()> {
    let text = serde_json::to_string_pretty(file).expect("RoomsFile always serialises");
    crate::write_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("amethyst-rooms-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn room(name: &str, has_password: bool) -> Room {
        Room {
            id: crate::ap::run_uuid(),
            name: name.into(),
            server: "localhost:38281".into(),
            has_password,
            known_slot: "Alice".into(),
            seed_name: "12345678901234567890".into(),
            my_slots: vec!["Alice".into(), "Bob".into()],
            slots: vec![
                ProbeSlot {
                    slot: 1,
                    name: "Alice".into(),
                    game: "Pokemon Emerald".into(),
                },
                ProbeSlot {
                    slot: 2,
                    name: "Bob".into(),
                    game: "A Link to the Past".into(),
                },
            ],
            web_tracker: None,
            team: 0,
        }
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn missing_file_loads_empty() {
        let dir = temp_dir("missing");
        assert_eq!(load(&dir.join("rooms.json")), RoomsFile::default());
        assert!(files_in(&dir).is_empty());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("nested").join("rooms.json");
        let a = room("Weekly", true);
        let file = RoomsFile {
            version: 1,
            active: Some(a.id.clone()),
            rooms: vec![a, room("Async", false)],
        };
        save(&path, &file).unwrap();
        assert_eq!(load(&path), file);
    }

    #[test]
    fn m1_file_loads_without_tracker_and_round_trips_with_the_new_keys() {
        let dir = temp_dir("m1");
        let path = dir.join("rooms.json");
        let m1 = r#"{"version": 1, "active": "a", "rooms": [{"id": "a", "name": "Weekly",
            "server": "localhost:38281", "has_password": false, "known_slot": "Alice",
            "seed_name": "1", "my_slots": ["Alice"],
            "slots": [{"slot": 1, "name": "Alice", "game": "Pokemon Emerald"}]}]}"#;
        fs::write(&path, m1).unwrap();
        let mut file = load(&path);
        assert_eq!(file.rooms.len(), 1);
        assert_eq!((&file.rooms[0].web_tracker, file.rooms[0].team), (&None, 0));
        save(&path, &file).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("\"web_tracker\": null") && text.contains("\"team\": 0"),
            "{text}"
        );
        assert_eq!(load(&path), file);

        file.rooms[0].web_tracker = Some(WebTracker {
            base: "https://webhost.invalid".into(),
            room_id: None,
            tracker_id: "FakeTracker".into(),
        });
        file.rooms[0].team = 1;
        save(&path, &file).unwrap();
        assert_eq!(load(&path), file);
    }

    #[test]
    fn save_replaces_whole_file_and_leaves_no_temp() {
        let dir = temp_dir("replace");
        let path = dir.join("rooms.json");
        let big = RoomsFile {
            rooms: (0..20).map(|i| room(&format!("Room {i}"), false)).collect(),
            ..Default::default()
        };
        save(&path, &big).unwrap();
        let small = RoomsFile {
            rooms: vec![room("Only", false)],
            ..Default::default()
        };
        save(&path, &small).unwrap();
        assert_eq!(files_in(&dir), vec!["rooms.json"]);
        assert_eq!(load(&path), small);
    }

    #[test]
    fn interrupted_save_keeps_previous_file() {
        let dir = temp_dir("interrupted");
        let path = dir.join("rooms.json");
        let file = RoomsFile {
            rooms: vec![room("Kept", false)],
            ..Default::default()
        };
        save(&path, &file).unwrap();
        // A crash between writing the temp file and the rename leaves a partial temp file behind.
        fs::write(dir.join("rooms.123.0.tmp"), "{\"version\":1,\"ro").unwrap();
        assert_eq!(load(&path), file);
        // A save that can't complete (its target is a directory) leaves no temp file behind.
        let blocked = dir.join("blocked");
        fs::create_dir_all(blocked.join("rooms.json")).unwrap();
        assert!(save(&blocked.join("rooms.json"), &file).is_err());
        assert_eq!(files_in(&blocked), vec!["rooms.json"]);
    }

    #[test]
    fn corrupt_file_is_set_aside_and_loads_empty() {
        let dir = temp_dir("corrupt");
        let path = dir.join("rooms.json");
        fs::write(&path, "{\"version\":1,\"rooms\":[{\"id\"").unwrap();
        assert_eq!(load(&path), RoomsFile::default());
        let files = files_in(&dir);
        assert_eq!(files.len(), 1);
        assert!(files[0].starts_with("rooms.json.bad-"), "{files:?}");
        let kept = fs::read_to_string(dir.join(&files[0])).unwrap();
        assert_eq!(kept, "{\"version\":1,\"rooms\":[{\"id\"");
    }

    #[test]
    fn unknown_version_is_set_aside_and_loads_empty() {
        let dir = temp_dir("version");
        let path = dir.join("rooms.json");
        let future = RoomsFile {
            version: 2,
            rooms: vec![room("Future", false)],
            ..Default::default()
        };
        fs::write(&path, serde_json::to_string(&future).unwrap()).unwrap();
        assert_eq!(load(&path), RoomsFile::default());
        let files = files_in(&dir);
        assert_eq!(files.len(), 1);
        assert!(files[0].starts_with("rooms.json.bad-"), "{files:?}");
    }

    #[test]
    fn no_password_key_in_file_or_summary() {
        let dir = temp_dir("nopassword");
        let path = dir.join("rooms.json");
        let r = room("Locked", true);
        let file = RoomsFile {
            active: Some(r.id.clone()),
            rooms: vec![r.clone()],
            ..Default::default()
        };
        save(&path, &file).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("\"password\""), "{text}");

        let summary = serde_json::to_value(RoomSummary::from(&r)).unwrap();
        let keys: Vec<_> = summary.as_object().unwrap().keys().cloned().collect();
        assert!(!keys.iter().any(|k| k == "password"), "{keys:?}");
        assert_eq!(summary["has_password"], true);

        let edit = serde_json::to_value(RoomEdit::from(&r)).unwrap();
        let mut keys: Vec<_> = edit.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "has_password",
                "id",
                "known_slot",
                "my_slots",
                "name",
                "seed_name",
                "server",
                "slots",
                "team",
                "web_tracker"
            ]
        );
    }
}
