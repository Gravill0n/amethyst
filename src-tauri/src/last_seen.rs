//! What each room's notifications last reported: `last_seen/<room id>.json` (in the app config
//! dir), for the next run to sum up what changed since. The seed and the team are inside, because
//! the id alone doesn't tell a room that was generated again. `app::watch_notes` decides who may
//! touch a room's file, and when.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::notify::RoomBaseline;
use crate::rooms::Room;
use crate::slots::component;

const VERSION: u32 = 1;

/// A server decides how much there is to save (hints, names), so a larger file is neither written nor
/// read.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// `B`: a [`RoomBaseline`], or a reference to one.
#[derive(Serialize, Deserialize)]
struct LastSeenFile<B> {
    version: u32,
    seed: String,
    team: i64,
    #[serde(flatten)]
    baseline: B,
}

fn check_size(bytes: u64) -> io::Result<()> {
    if bytes > MAX_BYTES as u64 {
        return Err(io::Error::other(format!("too large ({bytes} bytes)")));
    }
    Ok(())
}

/// Always directly in `last_seen`: `rooms.json` can be edited by hand, so the id is escaped.
fn path(config_dir: &Path, room_id: &str) -> PathBuf {
    config_dir
        .join("last_seen")
        .join(format!("{}.json", component(room_id)))
}

/// What was saved for `room`, if it still has the same seed and team. A file that can't be used is
/// logged, unless it is missing, and the next save replaces it.
pub fn load(config_dir: &Path, room: &Room) -> Option<RoomBaseline> {
    let path = path(config_dir, &room.id);
    let read = fs::metadata(&path).and_then(|file| {
        check_size(file.len())?;
        fs::read_to_string(&path)
    });
    let text = match read {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!("could not read {}: {e}", path.display());
            return None;
        }
    };
    let why = match serde_json::from_str::<LastSeenFile<RoomBaseline>>(&text) {
        Ok(file) if file.version != VERSION => format!("unknown version {}", file.version),
        Ok(file) if (&file.seed, file.team) != (&room.seed_name, room.team) => {
            "another seed or team".to_owned()
        }
        Ok(file) => return Some(file.baseline),
        Err(e) => e.to_string(),
    };
    eprintln!("ignoring {} ({why})", path.display());
    None
}

/// Saves `baseline` for `room` (atomic). One over [`MAX_BYTES`] is refused, and the older file is
/// removed: the next run would report again what was reported since.
pub fn save(config_dir: &Path, room: &Room, baseline: &RoomBaseline) -> io::Result<()> {
    let file = LastSeenFile {
        version: VERSION,
        seed: room.seed_name.clone(),
        team: room.team,
        baseline,
    };
    let text = serde_json::to_string(&file).expect("LastSeenFile always serialises");
    if let Err(e) = check_size(text.len() as u64) {
        remove(config_dir, &room.id)?;
        return Err(e);
    }
    crate::write_atomic(&path(config_dir, &room.id), text.as_bytes())
}

/// Removes the file of room `room_id`, if there is one.
pub fn remove(config_dir: &Path, room_id: &str) -> io::Result<()> {
    match fs::remove_file(path(config_dir, room_id)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::tests::{cache_dir, room};
    use serde_json::{Value, json};

    fn baseline() -> RoomBaseline {
        serde_json::from_value(json!({
            "goals": {"P1": 20, "P2": 30},
            "slots": {"P1": {
                "hints": [{"receiving": "P1", "item": "Potion", "finding": "P2", "location": "Cave"}],
                "apworld": {
                    "id": {
                        "archipelago": "0.6.8", "tracker": "0.3.9", "world": "1.0", "yaml": "d1",
                    },
                    "in_logic": [2, 7],
                    "items": 2,
                    "checked": 10,
                    "stuck": false,
                    "goal": true,
                },
            }},
        }))
        .unwrap()
    }

    #[test]
    fn a_saved_state_is_read_back_from_a_versioned_file() {
        let dir = cache_dir("last-seen-roundtrip");
        let room = Room {
            has_password: true,
            team: 2,
            ..room("wss://ap.example:38281", &["P1"])
        };
        assert_eq!(load(&dir, &room), None, "missing");
        save(&dir, &room, &baseline()).unwrap();
        assert_eq!(load(&dir, &room), Some(baseline()));

        let text = fs::read_to_string(dir.join("last_seen/r1.json")).unwrap();
        let mut want = json!({"version": 1, "seed": "1", "team": 2});
        let Value::Object(state) = serde_json::to_value(baseline()).unwrap() else {
            panic!("not an object");
        };
        want.as_object_mut().unwrap().extend(state);
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), want);
        assert!(!text.contains('\n'), "compact");
        assert!(!text.contains("example"), "no server address");
    }

    #[test]
    fn a_file_that_cannot_be_used_gives_nothing_and_the_next_save_replaces_it() {
        let dir = cache_dir("last-seen-bad");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        save(&dir, &room, &baseline()).unwrap();
        let path = dir.join("last_seen/r1.json");
        let good: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let with = |key: &str, value: Value| {
            let mut file = good.clone();
            file[key] = value;
            file.to_string()
        };
        let without = |key: &str| {
            let mut file = good.clone();
            file.as_object_mut().unwrap().shift_remove(key);
            file.to_string()
        };
        let text = good.to_string();
        for bad in [
            String::new(),
            "{".to_owned(),
            text[..text.len() / 2].to_owned(),
            with("version", json!(2)),
            with("seed", json!("another seed")),
            with("team", json!(1)),
            with("slots", json!({"P1": {"apworld": {"items": -1}}})),
            without("version"),
            without("seed"),
            without("team"),
            without("goals"),
            without("slots"),
        ] {
            fs::write(&path, &bad).unwrap();
            assert_eq!(load(&dir, &room), None, "{bad}");
            save(&dir, &room, &baseline()).unwrap();
            assert_eq!(load(&dir, &room), Some(baseline()));
        }
    }

    /// Up to M5, a slot's logic came from a pack.
    #[test]
    fn an_m5_file_gives_its_goals_and_hints_without_its_logic() {
        let dir = cache_dir("last-seen-m5");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        save(&dir, &room, &baseline()).unwrap();
        let path = dir.join("last_seen/r1.json");
        let mut file: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let slot = file["slots"]["P1"].as_object_mut().unwrap();
        slot.shift_remove("apworld").unwrap();
        let want = serde_json::from_value(file.clone()).unwrap();
        file["slots"]["P1"]["logic"] = json!({
            "pack": {"uid": "pack", "variant": "standard", "version": "1.0"},
            "overrides": {
                "items": {"key": {"active": true, "stage": 0, "count": 1}},
                "sections": {"Cave/A": 1},
            },
            "in_logic": [2, 7],
            "items": 2,
            "checked": 10,
            "stuck": false,
            "goal": {"location": 7, "in_logic": true},
        });
        fs::write(&path, file.to_string()).unwrap();
        assert_eq!(load(&dir, &room), Some(want));
        assert_ne!(load(&dir, &room), Some(baseline()));
    }

    #[test]
    fn a_hand_edited_room_id_stays_in_the_folder() {
        let dir = cache_dir("last-seen-escape");
        let ids = ["../../x", "..", "/etc/x", "a/b", "C:\\x", ""];
        for id in ids {
            let room = Room {
                id: id.into(),
                ..room("ws://127.0.0.1:1", &["P1"])
            };
            save(&dir, &room, &baseline()).unwrap();
            assert_eq!(load(&dir, &room), Some(baseline()), "{id:?}");
        }
        let files = |dir: &Path| fs::read_dir(dir).unwrap().count();
        assert_eq!((files(&dir), files(&dir.join("last_seen"))), (1, ids.len()));
        for id in ids {
            remove(&dir, id).unwrap();
        }
        assert_eq!((files(&dir), files(&dir.join("last_seen"))), (1, 0));
    }

    #[test]
    fn a_state_over_4_mib_is_refused_and_leaves_no_older_one() {
        let dir = cache_dir("last-seen-large");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        let path = dir.join("last_seen/r1.json");
        let of = |name: usize| -> RoomBaseline {
            serde_json::from_value(json!({"goals": {"x".repeat(name): 20}, "slots": {}})).unwrap()
        };
        save(&dir, &room, &of(0)).unwrap();
        let most = MAX_BYTES - fs::read(&path).unwrap().len();
        save(&dir, &room, &of(most)).unwrap();
        assert_eq!(fs::read(&path).unwrap().len(), MAX_BYTES);
        assert_eq!(load(&dir, &room), Some(of(most)));

        // The older state would be old news at the next launch.
        save(&dir, &room, &of(most + 1)).unwrap_err();
        assert!(!path.exists());
        save(&dir, &room, &of(most + 1)).unwrap_err();
        assert_eq!(load(&dir, &room), None);
    }

    #[test]
    fn a_file_over_4_mib_is_not_read() {
        let dir = cache_dir("last-seen-large-file");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        save(&dir, &room, &baseline()).unwrap();
        let path = dir.join("last_seen/r1.json");
        let text = fs::read_to_string(&path).unwrap();
        for (len, want) in [(MAX_BYTES, Some(baseline())), (MAX_BYTES + 1, None)] {
            fs::write(&path, text.clone() + &" ".repeat(len - text.len())).unwrap();
            assert_eq!(load(&dir, &room), want, "{len}");
        }
    }

    #[test]
    fn removing_a_missing_file_is_not_an_error() {
        let dir = cache_dir("last-seen-remove");
        remove(&dir, "r1").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_file_has_the_permissions_of_the_other_ones() {
        use std::os::unix::fs::PermissionsExt;
        let dir = cache_dir("last-seen-mode");
        save(&dir, &room("ws://127.0.0.1:1", &["P1"]), &baseline()).unwrap();
        crate::settings::save(&dir, Default::default()).unwrap();
        let mode = |file: &str| fs::metadata(dir.join(file)).unwrap().permissions().mode();
        assert_eq!(mode("last_seen/r1.json"), mode("settings.json"));
    }
}
