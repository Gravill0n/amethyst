//! Tauri glue: builds the app, holds its state and exposes the IPC commands (see `src/ipc.ts`).
//! Command logic lives in plain functions so it is testable without Tauri.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

use crate::ap::slot::{ChatBuffer, ChatEntry};
use crate::room::{self, Overview, ProbeError, RoomBanner, RoomProbe, RoomRunner, SayError};
use crate::rooms::{self, ProbeSlot, Room, RoomId, RoomSummary, RoomsFile};
use crate::secrets::{KeyringStore, SecretStore};
use crate::webtracker::{self, RoomPage, WebTracker, WebTrackerError};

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

/// `save_room` input. No `Debug`: it holds the password.
#[derive(Deserialize)]
pub struct SaveRoomInput {
    pub name: String,
    pub server: String,
    /// `None` or empty: no password.
    pub password: Option<String>,
    pub known_slot: String,
    pub seed_name: String,
    pub my_slots: Vec<String>,
    pub slots: Vec<ProbeSlot>,
    /// Hosted rooms: the tracker resolved from the room page. Absent: none.
    #[serde(default)]
    pub web_tracker: Option<WebTracker>,
    /// The team of `slots`. Absent: 0.
    #[serde(default)]
    pub team: i64,
}

/// Serialised as `{"kind": "SecretStoreUnavailable"}` or `{"kind": "Other", "detail": "…"}`.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum SaveError {
    SecretStoreUnavailable,
    Other(String),
}

/// Adds room `id` and makes it active. The password goes to the keyring before `rooms.json` is
/// written; if the keyring fails nothing is saved. `file` only changes once `rooms.json` is written.
pub fn add_room(
    config_dir: &Path,
    file: &mut RoomsFile,
    secrets: &dyn SecretStore,
    input: SaveRoomInput,
    id: RoomId,
) -> Result<RoomId, SaveError> {
    if input.my_slots.is_empty() {
        return Err(SaveError::Other("no slot ticked".into()));
    }
    let password = input.password.filter(|p| !p.is_empty());
    if let Some(pw) = &password {
        secrets
            .set(&id, pw)
            .map_err(|_| SaveError::SecretStoreUnavailable)?;
    }
    let mut next = file.clone();
    next.rooms.push(Room {
        id: id.clone(),
        name: input.name,
        server: input.server,
        has_password: password.is_some(),
        known_slot: input.known_slot,
        seed_name: input.seed_name,
        my_slots: input.my_slots,
        slots: input.slots,
        web_tracker: input.web_tracker,
        team: input.team,
    });
    next.active = Some(id.clone());
    if let Err(e) = rooms::save(&rooms_path(config_dir), &next) {
        eprintln!("could not save room {id}: {e}");
        if password.is_some() {
            // Don't leave an orphan secret behind.
            let _ = secrets.delete(&id);
        }
        return Err(SaveError::Other("could not save rooms.json".into()));
    }
    *file = next;
    Ok(id)
}

/// Makes room `id` active (persisted) and starts it with `start(room, password)`. Returns `None`
/// without calling `start` when the room has a password that can't be read: nothing connects and
/// `current_overview` reports `PasswordUnavailable`. The caller stops any previous runner first.
pub fn activate(
    config_dir: &Path,
    file: &mut RoomsFile,
    secrets: &dyn SecretStore,
    id: &str,
    start: impl FnOnce(&Room, &str) -> RoomRunner,
) -> Result<Option<RoomRunner>, String> {
    let room = file
        .rooms
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("unknown room {id}"))?
        .clone();
    set_active(config_dir, file, Some(id.to_owned()))?;
    let password = if room.has_password {
        // `NoEntry` and `Unavailable` both mean we can't connect.
        match secrets.get(id) {
            Ok(Some(pw)) => pw,
            _ => return Ok(None),
        }
    } else {
        String::new()
    };
    Ok(Some(start(&room, &password)))
}

/// Persists `active`. `file` only changes once `rooms.json` is written.
pub fn set_active(
    config_dir: &Path,
    file: &mut RoomsFile,
    active: Option<RoomId>,
) -> Result<(), String> {
    let mut next = file.clone();
    next.active = active;
    rooms::save(&rooms_path(config_dir), &next).map_err(|e| {
        eprintln!("could not save rooms.json: {e}");
        "could not save rooms.json".to_owned()
    })?;
    *file = next;
    Ok(())
}

/// The active room's overview: live from its runner, or (an active room with no runner) the
/// password-unavailable state, with no rows since nothing is connected. `None` when no room is
/// active. Holds because every path that sets `active` also activates (`activate`).
pub fn current_overview(file: &RoomsFile, runner: Option<&RoomRunner>) -> Option<Overview> {
    let id = file.active.as_deref()?;
    if let Some(r) = runner {
        return Some(r.snapshot());
    }
    let room = file.rooms.iter().find(|r| r.id == id)?;
    Some(Overview {
        room_id: room.id.clone(),
        seed_name: room.seed_name.clone(),
        banner: Some(RoomBanner::PasswordUnavailable),
        chat_slot: None,
        slots: vec![],
    })
}

/// Sends `text` on the active room's chat slot. No active room (or no runner): `NotConnected`.
pub fn say(runner: Option<&RoomRunner>, text: &str) -> Result<(), SayError> {
    runner.map_or(Err(SayError::NotConnected), |r| r.say(text))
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

/// Async: the probe is network I/O and never touches the keyring.
#[tauri::command]
async fn probe_room(
    server: String,
    password: String,
    slot: String,
) -> Result<RoomProbe, ProbeError> {
    room::probe(&server, &password, &slot).await
}

/// Sync command: runs on a blocking thread, as the keyring needs. The new room becomes active, so
/// it is started too.
#[tauri::command]
fn save_room(
    app: AppHandle,
    state: tauri::State<AppState>,
    input: SaveRoomInput,
) -> Result<RoomId, SaveError> {
    let mut file = state.rooms.lock().unwrap();
    let id = add_room(
        &state.config_dir,
        &mut file,
        &state.secrets,
        input,
        crate::ap::run_uuid(),
    )?;
    start_room(&app, &state, &mut file, &id).map_err(SaveError::Other)?;
    Ok(id)
}

/// Stops any runner, then activates room `id` and streams its overview. Called with `state.rooms`
/// locked (lock order: rooms, then runner). Must run on a blocking thread: it reads the keyring.
fn start_room(
    app: &AppHandle,
    state: &AppState,
    file: &mut RoomsFile,
    id: &str,
) -> Result<(), String> {
    let mut runner = state.runner.lock().unwrap();
    runner.take(); // dropping it closes its connections
    let next = activate(&state.config_dir, file, &state.secrets, id, |room, pw| {
        // `start` spawns tokio tasks, so it needs the runtime's context.
        tauri::async_runtime::block_on(async { RoomRunner::start(room, pw, &state.cache_dir) })
    })?;
    if let Some(r) = &next {
        emit_overviews(app.clone(), r.subscribe());
        emit_chat(app.clone(), r.subscribe_chat());
    }
    *runner = next;
    Ok(())
}

/// Emits the full overview on every change, at most 4 times a second. Ends once the runner's slot
/// tasks are gone (the watch channel closes).
fn emit_overviews(app: AppHandle, mut changed: watch::Receiver<()>) {
    tauri::async_runtime::spawn(async move {
        while changed.changed().await.is_ok() {
            let state = app.state::<AppState>();
            let snapshot = state
                .runner
                .lock()
                .unwrap()
                .as_ref()
                .map(RoomRunner::snapshot);
            if let Some(o) = snapshot
                && let Err(e) = app.emit("overview", o)
            {
                eprintln!("could not emit overview: {e}");
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
}

/// Emits the chat lines added since the last emit (ids above the last one sent), at most 4
/// times a second. Ids restart at 0 per runner: the frontend reloads with `get_chat` when the
/// active room changes. Ends once the runner's slot tasks are gone (the watch channel closes).
fn emit_chat(app: AppHandle, mut chat: watch::Receiver<ChatBuffer>) {
    tauri::async_runtime::spawn(async move {
        let mut next_id = 0;
        while chat.changed().await.is_ok() {
            let new: Vec<ChatEntry> = chat
                .borrow_and_update()
                .lines
                .iter()
                .filter(|e| e.id >= next_id)
                .cloned()
                .collect();
            // A replaced runner may still wake once: only emit for the current one.
            let current = app
                .state::<AppState>()
                .runner
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|r| r.subscribe_chat().same_channel(&chat));
            if let Some(last) = new.last() {
                next_id = last.id + 1;
                if current && let Err(e) = app.emit("chat", &new) {
                    eprintln!("could not emit chat: {e}");
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
}

/// Sync command: runs on a blocking thread, as the keyring needs.
#[tauri::command]
fn activate_room(app: AppHandle, state: tauri::State<AppState>, id: String) -> Result<(), String> {
    let mut file = state.rooms.lock().unwrap();
    start_room(&app, &state, &mut file, &id)
}

/// Closes every connection and clears the active room, so the next launch doesn't reconnect.
#[tauri::command]
fn disconnect_room(state: tauri::State<AppState>) -> Result<(), String> {
    let mut file = state.rooms.lock().unwrap();
    state.runner.lock().unwrap().take();
    set_active(&state.config_dir, &mut file, None)
}

#[tauri::command]
fn get_overview(state: tauri::State<AppState>) -> Option<Overview> {
    let file = state.rooms.lock().unwrap();
    current_overview(&file, state.runner.lock().unwrap().as_ref())
}

/// The active room's chat buffer, oldest first; empty with no active room.
#[tauri::command]
fn get_chat(state: tauri::State<AppState>) -> Vec<ChatEntry> {
    state
        .runner
        .lock()
        .unwrap()
        .as_ref()
        .map(RoomRunner::chat)
        .unwrap_or_default()
}

#[tauri::command]
fn send_chat(state: tauri::State<AppState>, text: String) -> Result<(), SayError> {
    say(state.runner.lock().unwrap().as_ref(), &text)
}

/// Async: network I/O only, never the keyring.
#[tauri::command]
async fn resolve_room_page(url: String) -> Result<RoomPage, WebTrackerError> {
    webtracker::resolve_room_page(&url).await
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
            // Auto-connect the persisted active room.
            let state = app.state::<AppState>();
            let mut file = state.rooms.lock().unwrap();
            if let Some(id) = file.active.clone()
                && let Err(e) = start_room(app.handle(), &state, &mut file, &id)
            {
                eprintln!("could not reconnect room {id}: {e}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_rooms,
            delete_room,
            probe_room,
            save_room,
            activate_room,
            disconnect_room,
            get_overview,
            get_chat,
            send_chat,
            resolve_room_page
        ])
        .run(tauri::generate_context!())
        .expect("error while running the Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rooms::{ProbeSlot, Room};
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
            web_tracker: None,
            team: 0,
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

    fn input(password: Option<&str>) -> SaveRoomInput {
        SaveRoomInput {
            name: "My room".into(),
            server: "localhost:38281".into(),
            password: password.map(Into::into),
            known_slot: "Alice".into(),
            seed_name: "SEED".into(),
            my_slots: vec!["Alice".into(), "Bob".into()],
            slots: vec![ProbeSlot {
                slot: 1,
                name: "Alice".into(),
                game: "G".into(),
            }],
            web_tracker: None,
            team: 0,
        }
    }

    #[test]
    fn save_puts_password_in_keyring_not_rooms_json_and_activates() {
        let dir = temp_dir("save");
        let secrets = MemoryStore::default();
        let mut file = two_rooms();
        let pw = "s3ntinel-hunter2-pw";

        let id = add_room(&dir, &mut file, &secrets, input(Some(pw)), "new".into()).unwrap();

        assert_eq!(id, "new");
        assert_eq!(secrets.get("new").unwrap().as_deref(), Some(pw));
        let text = std::fs::read_to_string(rooms_path(&dir)).unwrap();
        assert!(!text.contains(pw), "{text}");
        let on_disk = rooms::load(&rooms_path(&dir));
        assert_eq!(on_disk, file);
        assert_eq!(on_disk.active.as_deref(), Some("new"));
        let saved = on_disk.rooms.last().unwrap();
        assert!(saved.has_password);
        assert_eq!(saved.my_slots, vec!["Alice", "Bob"]);
        assert_eq!(saved.slots.len(), 1);
        assert_eq!(saved.known_slot, "Alice");
    }

    #[test]
    fn save_without_password_writes_no_secret() {
        let dir = temp_dir("save-nopw");
        let mut secrets = MemoryStore::default();
        secrets.unavailable = true; // must not matter without a password
        let mut file = RoomsFile::default();
        for pw in [None, Some("")] {
            add_room(&dir, &mut file, &secrets, input(pw), "x".into()).unwrap();
            assert!(!file.rooms.last().unwrap().has_password);
        }
        secrets.unavailable = false;
        assert_eq!(secrets.get("x").unwrap(), None);
    }

    #[test]
    fn save_persists_web_tracker_and_team() {
        let dir = temp_dir("save-webtracker");
        let secrets = MemoryStore::default();
        let mut file = RoomsFile::default();
        let wt = WebTracker {
            base: "https://tracker.example".into(),
            room_id: Some("ROOM".into()),
            tracker_id: "TRACKER".into(),
        };
        let mut i = input(None);
        i.web_tracker = Some(wt.clone());
        i.team = 1;
        add_room(&dir, &mut file, &secrets, i, "new".into()).unwrap();
        let saved = rooms::load(&rooms_path(&dir)).rooms.pop().unwrap();
        assert_eq!((saved.web_tracker, saved.team), (Some(wt), 1));

        // Absent from the JSON input: none and team 0.
        let old: SaveRoomInput = serde_json::from_value(serde_json::json!({
            "name": "n", "server": "h:1", "known_slot": "A", "seed_name": "s",
            "my_slots": ["A"], "slots": []
        }))
        .unwrap();
        assert_eq!((old.web_tracker, old.team), (None, 0));
    }

    #[test]
    fn send_chat_without_an_active_room_is_not_connected() {
        assert_eq!(say(None, "hello"), Err(SayError::NotConnected));
    }

    #[test]
    fn save_with_unavailable_keyring_saves_nothing() {
        let dir = temp_dir("save-nokeyring");
        let mut secrets = MemoryStore::default();
        secrets.unavailable = true;
        let mut file = two_rooms();
        let err = add_room(&dir, &mut file, &secrets, input(Some("pw")), "new".into());
        assert_eq!(err, Err(SaveError::SecretStoreUnavailable));
        assert_eq!(file, two_rooms());
        assert!(!rooms_path(&dir).exists());
    }

    #[test]
    fn save_with_no_ticked_slot_is_refused() {
        let dir = temp_dir("save-noslot");
        let secrets = MemoryStore::default();
        let mut file = RoomsFile::default();
        let mut bad = input(Some("pw"));
        bad.my_slots.clear();
        assert!(matches!(
            add_room(&dir, &mut file, &secrets, bad, "new".into()),
            Err(SaveError::Other(_))
        ));
        assert_eq!(secrets.get("new").unwrap(), None);
    }

    #[test]
    fn failed_rooms_json_write_removes_the_new_secret() {
        let dir = temp_dir("save-blocked");
        std::fs::create_dir_all(rooms_path(&dir)).unwrap(); // rooms.json is a directory
        let secrets = MemoryStore::default();
        let mut file = two_rooms();
        let res = add_room(&dir, &mut file, &secrets, input(Some("pw")), "new".into());
        assert!(matches!(res, Err(SaveError::Other(_))));
        assert_eq!(file, two_rooms());
        assert_eq!(secrets.get("new").unwrap(), None);
    }

    #[test]
    fn save_errors_serialise_as_tagged_kinds() {
        assert_eq!(
            serde_json::to_string(&SaveError::SecretStoreUnavailable).unwrap(),
            r#"{"kind":"SecretStoreUnavailable"}"#
        );
        assert_eq!(
            serde_json::to_string(&SaveError::Other("x".into())).unwrap(),
            r#"{"kind":"Other","detail":"x"}"#
        );
    }

    fn no_runner(_: &Room, _: &str) -> RoomRunner {
        panic!("must not connect")
    }

    #[test]
    fn activate_with_missing_or_unreadable_secret_connects_nothing() {
        let dir = temp_dir("activate-nopw");
        let mut secrets = MemoryStore::default();
        for unavailable in [false, true] {
            secrets.unavailable = unavailable;
            let mut file = two_rooms();
            file.active = None;
            let runner = activate(&dir, &mut file, &secrets, "a", no_runner).unwrap();
            assert!(runner.is_none());
            assert_eq!(rooms::load(&rooms_path(&dir)).active.as_deref(), Some("a"));
            let o = current_overview(&file, None).unwrap();
            assert_eq!(o.room_id, "a");
            assert_eq!(o.banner, Some(RoomBanner::PasswordUnavailable));
            assert!(o.slots.is_empty());
        }
    }

    #[test]
    fn activate_starts_the_room_with_its_password() {
        let dir = temp_dir("activate");
        let secrets = MemoryStore::default();
        secrets.set("a", "pw-a").unwrap();
        let cache = temp_dir("activate-cache");
        let mut file = two_rooms();
        for (id, want) in [("a", "pw-a"), ("b", "")] {
            let mut got = None;
            let runner = activate(&dir, &mut file, &secrets, id, |room, pw| {
                got = Some((room.id.clone(), pw.to_owned()));
                // No slots: nothing is spawned, so no runtime is needed.
                RoomRunner::start(room, pw, &cache)
            })
            .unwrap()
            .unwrap();
            assert_eq!(got, Some((id.to_owned(), want.to_owned())));
            assert_eq!(file.active.as_deref(), Some(id));
            let o = current_overview(&file, Some(&runner)).unwrap();
            assert_eq!((o.room_id.as_str(), o.banner), (id, None));
        }
    }

    #[test]
    fn activate_of_unknown_room_fails_and_keeps_active() {
        let dir = temp_dir("activate-unknown");
        let mut file = two_rooms();
        assert!(activate(&dir, &mut file, &MemoryStore::default(), "zzz", no_runner).is_err());
        assert_eq!(file, two_rooms());
    }

    #[test]
    fn disconnect_clears_active_and_overview() {
        let dir = temp_dir("disconnect");
        let mut file = two_rooms();
        set_active(&dir, &mut file, None).unwrap();
        assert_eq!(rooms::load(&rooms_path(&dir)).active, None);
        assert_eq!(current_overview(&file, None), None);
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
