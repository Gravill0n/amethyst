//! Tauri glue: builds the app, holds its state and exposes the IPC commands (see `src/ipc.ts`).
//! Command logic lives in plain functions so it is testable without Tauri.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use tauri::Manager;

use crate::room::RoomRunner;
use crate::rooms::{self, RoomId, RoomSummary, RoomsFile};
use crate::secrets::{KeyringStore, SecretStore};

/// Shared app state. `secrets` must only be used from blocking threads (sync commands or
/// `spawn_blocking`), never inside an async task: see `KeyringStore`.
pub struct AppState {
    /// Holds `rooms.json`.
    pub config_dir: PathBuf,
    /// Holds the data package cache.
    pub cache_dir: PathBuf,
    pub secrets: KeyringStore,
    /// `rooms.json` as last loaded or saved.
    pub rooms: Mutex<RoomsFile>,
    /// The active room's connections, if any.
    pub runner: Mutex<Option<RoomRunner>>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct RoomsState {
    pub rooms: Vec<RoomSummary>,
    pub active: Option<RoomId>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct DeleteResult {
    /// The room is gone but its keyring entry couldn't be removed.
    pub keyring_unavailable: bool,
}

pub fn rooms_path(config_dir: &Path) -> PathBuf {
    config_dir.join("rooms.json")
}

pub fn rooms_state(file: &RoomsFile) -> RoomsState {
    RoomsState {
        rooms: file.rooms.iter().map(RoomSummary::from).collect(),
        active: file.active.clone(),
    }
}

/// Removes room `id`'s keyring entry, then the room itself (clearing `active` if it was).
/// An unavailable keyring still removes the room and reports it. An unknown id is a no-op.
/// `file` only changes once `rooms.json` is written.
pub fn remove_room(
    config_dir: &Path,
    file: &mut RoomsFile,
    secrets: &dyn SecretStore,
    id: &str,
) -> io::Result<DeleteResult> {
    let Some(room) = file.rooms.iter().find(|r| r.id == id) else {
        return Ok(DeleteResult {
            keyring_unavailable: false,
        });
    };
    // Passwordless rooms never had an entry, so an unavailable keyring doesn't matter to them.
    let keyring_unavailable = room.has_password && secrets.delete(id).is_err();
    let mut next = file.clone();
    next.rooms.retain(|r| r.id != id);
    if next.active.as_deref() == Some(id) {
        next.active = None;
    }
    rooms::save(&rooms_path(config_dir), &next)?;
    *file = next;
    Ok(DeleteResult {
        keyring_unavailable,
    })
}

#[tauri::command]
fn list_rooms(state: tauri::State<AppState>) -> RoomsState {
    rooms_state(&state.rooms.lock().unwrap())
}

/// Sync command: runs on a blocking thread, as the keyring needs.
#[tauri::command]
fn delete_room(state: tauri::State<AppState>, id: String) -> Result<DeleteResult, String> {
    let mut file = state.rooms.lock().unwrap();
    if file.active.as_deref() == Some(id.as_str()) {
        // Dropping the runner closes its connections.
        state.runner.lock().unwrap().take();
    }
    remove_room(&state.config_dir, &mut file, &state.secrets, &id).map_err(|e| {
        eprintln!("could not delete room {id}: {e}");
        "could not save rooms.json".to_owned()
    })
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let path = app.path();
            let config_dir = path.app_config_dir()?;
            let rooms = Mutex::new(rooms::load(&rooms_path(&config_dir)));
            app.manage(AppState {
                config_dir,
                cache_dir: path.app_cache_dir()?,
                secrets: KeyringStore,
                rooms,
                runner: Mutex::new(None),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![list_rooms, delete_room])
        .run(tauri::generate_context!())
        .expect("error while running the Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rooms::Room;
    use crate::secrets::MemoryStore;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amethyst-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn room(id: &str, has_password: bool) -> Room {
        Room {
            id: id.into(),
            name: format!("Room {id}"),
            server: "localhost:38281".into(),
            has_password,
            known_slot: "Alice".into(),
            seed_name: "SEED".into(),
            my_slots: vec!["Alice".into()],
            slots: vec![],
        }
    }

    fn two_rooms() -> RoomsFile {
        RoomsFile {
            active: Some("a".into()),
            rooms: vec![room("a", true), room("b", false)],
            ..Default::default()
        }
    }

    #[test]
    fn list_has_summaries_and_active_without_password() {
        let state = rooms_state(&two_rooms());
        assert_eq!(state.active.as_deref(), Some("a"));
        assert_eq!(state.rooms.len(), 2);
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains("\"password\""), "{json}");
        assert!(json.contains("\"has_password\":true"), "{json}");
    }

    #[test]
    fn delete_removes_room_file_entry_and_keyring_entry() {
        let dir = temp_dir("delete");
        let secrets = MemoryStore::default();
        secrets.set("a", "pw-a").unwrap();
        secrets.set("b", "pw-b").unwrap();
        let mut file = two_rooms();
        rooms::save(&rooms_path(&dir), &file).unwrap();

        let res = remove_room(&dir, &mut file, &secrets, "a").unwrap();

        assert_eq!(
            res,
            DeleteResult {
                keyring_unavailable: false
            }
        );
        assert_eq!(secrets.get("a").unwrap(), None);
        assert_eq!(secrets.get("b").unwrap().as_deref(), Some("pw-b"));
        let on_disk = rooms::load(&rooms_path(&dir));
        assert_eq!(on_disk, file);
        assert_eq!(on_disk.active, None);
        assert_eq!(on_disk.rooms, vec![room("b", false)]);
    }

    #[test]
    fn delete_with_unavailable_keyring_still_removes_room_and_warns() {
        let dir = temp_dir("nokeyring");
        let mut secrets = MemoryStore::default();
        secrets.unavailable = true;
        let mut file = two_rooms();

        let res = remove_room(&dir, &mut file, &secrets, "a").unwrap();
        assert!(res.keyring_unavailable);
        assert_eq!(rooms::load(&rooms_path(&dir)).rooms, vec![room("b", false)]);

        // A passwordless room has no entry to lose: no warning.
        let res = remove_room(&dir, &mut file, &secrets, "b").unwrap();
        assert!(!res.keyring_unavailable);
        assert!(file.rooms.is_empty());
    }

    #[test]
    fn delete_of_unknown_id_changes_nothing() {
        let dir = temp_dir("unknown");
        let secrets = MemoryStore::default();
        secrets.set("zzz", "other").unwrap();
        let mut file = two_rooms();
        let res = remove_room(&dir, &mut file, &secrets, "zzz").unwrap();
        assert!(!res.keyring_unavailable);
        assert_eq!(file, two_rooms());
        assert_eq!(secrets.get("zzz").unwrap().as_deref(), Some("other"));
        assert!(!rooms_path(&dir).exists());
    }

    #[test]
    fn failed_save_keeps_the_room_in_memory() {
        let dir = temp_dir("blocked");
        std::fs::create_dir_all(rooms_path(&dir)).unwrap(); // rooms.json is a directory
        let mut file = two_rooms();
        assert!(remove_room(&dir, &mut file, &MemoryStore::default(), "b").is_err());
        assert_eq!(file, two_rooms());
    }
}
