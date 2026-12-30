//! Tauri glue: builds the app, holds its state and exposes the IPC commands (see `src/ipc.ts`).
//! Command logic lives in plain functions so it is testable without Tauri.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tokio::sync::watch;

use crate::ap::slot::{ChatBuffer, ChatEntry};
use crate::archipelago::{self, Places, Setup, SetupError};
use crate::last_seen;
use crate::logic::SlotPack;
use crate::notify::{Locale, Note, Notifier, RoomBaseline};
use crate::pack::Pack;
use crate::pack::catalog::{self, PackInfo};
use crate::packui::{PackState, PackUi};
use crate::room::{
    self, HintError, HintKind, HintNames, HintRequest, ItemButton, Overview, ProbeError,
    RoomBanner, RoomNotice, RoomProbe, RoomRunner, SayError, SectionButton, SlotChoice, SlotDetail,
};
use crate::rooms::{self, ProbeSlot, Room, RoomEdit, RoomId, RoomSummary, RoomsFile};
use crate::secrets::{KeyringStore, SecretStore};
use crate::settings::{self, NotifyTypes};
use crate::slots::{self, PackChoice, SlotPrefs};
use crate::webtracker::{self, RoomPage, WebTracker, WebTrackerError};

/// Shared app state. `secrets` must only be used on tokio's blocking pool (`blocking` or
/// `spawn_blocking`): never on the main thread nor inside an async task, see `KeyringStore`.
pub struct AppState {
    /// Holds `rooms.json`.
    pub config_dir: PathBuf,
    /// Holds the data package cache.
    pub cache_dir: PathBuf,
    /// Where Archipelago and its data may be.
    pub places: Places,
    pub secrets: KeyringStore,
    /// `rooms.json` as last loaded or saved.
    pub rooms: Mutex<RoomsFile>,
    /// The active room's connections, if any.
    pub runner: Mutex<Option<RoomRunner>>,
    /// When each hosted room's port was last looked up (see `refresh_port`).
    pub port_checked: Mutex<HashMap<RoomId, Instant>>,
    /// The app's language, for notifications: the page sends it at every load (`set_locale`).
    pub locale: Mutex<Locale>,
    /// Which types of notification are on, as in `settings.json`. Changing it wakes [`watch_notes`].
    pub notify_types: watch::Sender<NotifyTypes>,
    /// Who may touch each room's `last_seen` file (see [`watch_notes`]).
    pub last_seen: Mutex<HashMap<RoomId, Arc<tokio::sync::Mutex<()>>>>,
}

impl AppState {
    /// As the app starts: what is saved in `config_dir`, and nothing connected.
    fn load(config_dir: PathBuf, cache_dir: PathBuf, places: Places) -> AppState {
        AppState {
            cache_dir,
            places,
            secrets: KeyringStore,
            rooms: Mutex::new(rooms::load(&rooms_path(&config_dir))),
            runner: Mutex::new(None),
            port_checked: Mutex::default(),
            locale: Mutex::default(),
            notify_types: watch::Sender::new(settings::load(&config_dir)),
            last_seen: Mutex::default(),
            config_dir,
        }
    }
}

/// Least time between two port lookups of one room.
const PORT_CHECK_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Serialize)]
pub struct RoomsState {
    pub rooms: Vec<RoomSummary>,
    pub active: Option<RoomId>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct DeleteResult {
    /// `delete_room` / `update_room` with `Clear`: saved, but the keyring entry couldn't be removed.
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
    /// `update_room`: the edit's seed differs from the saved one (the server now hosts another game).
    SeedChanged,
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
    let web_tracker = checked_tracker(input.web_tracker)?;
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
        web_tracker,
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

/// How `update_room` changes the password. No `Debug`: `Set` holds it.
/// Serialised as `{"kind": "Keep"}`, `{"kind": "Set", "detail": "…"}` or `{"kind": "Clear"}`.
#[derive(Deserialize)]
#[serde(tag = "kind", content = "detail")]
pub enum PasswordChange {
    Keep,
    Set(String),
    Clear,
}

/// `update_room` input: `SaveRoomInput` with a `PasswordChange`. No `Debug`: it may hold the password.
#[derive(Deserialize)]
pub struct UpdateRoomInput {
    pub name: String,
    pub server: String,
    pub password: PasswordChange,
    pub known_slot: String,
    pub seed_name: String,
    pub my_slots: Vec<String>,
    pub slots: Vec<ProbeSlot>,
    #[serde(default)]
    pub web_tracker: Option<WebTracker>,
    #[serde(default)]
    pub team: i64,
}

/// Room `id` for the edit screen, without its password.
pub fn room_edit(file: &RoomsFile, id: &str) -> Result<RoomEdit, String> {
    file.rooms
        .iter()
        .find(|r| r.id == id)
        .map(RoomEdit::from)
        .ok_or_else(|| format!("unknown room {id}"))
}

/// Saves an edit of room `id`; `active` is left as it is. Rejections (unknown room, no ticked
/// slot, a ticked slot not in `slots`, `SeedChanged`, an empty `Set`) change nothing.
/// - `Keep`: the keyring is not touched.
/// - `Set`: the old secret is read first (unreadable: `SecretStoreUnavailable`, nothing changes),
///   the new one is written, then `rooms.json`. If `rooms.json` fails the old secret is put back,
///   or the entry deleted if there was none; if that fails too, the error says the keyring may
///   hold the new password.
/// - `Clear`: `rooms.json` is written with `has_password: false`, then the entry deleted. A failed
///   delete still saves and reports `keyring_unavailable`; the stale entry is never read again.
///
/// `file` only changes once `rooms.json` is written.
pub fn edit_room(
    config_dir: &Path,
    file: &mut RoomsFile,
    secrets: &dyn SecretStore,
    id: &str,
    input: UpdateRoomInput,
) -> Result<DeleteResult, SaveError> {
    let i = file
        .rooms
        .iter()
        .position(|r| r.id == id)
        .ok_or_else(|| SaveError::Other(format!("unknown room {id}")))?;
    let old = &file.rooms[i];
    if input.my_slots.is_empty() {
        return Err(SaveError::Other("no slot ticked".into()));
    }
    if !input
        .my_slots
        .iter()
        .all(|m| input.slots.iter().any(|s| &s.name == m))
    {
        return Err(SaveError::Other("ticked slot is not in the room".into()));
    }
    if input.seed_name != old.seed_name {
        return Err(SaveError::SeedChanged);
    }
    let web_tracker = checked_tracker(input.web_tracker)?;
    let has_password = match &input.password {
        PasswordChange::Keep => old.has_password,
        PasswordChange::Set(pw) if pw.is_empty() => {
            return Err(SaveError::Other("empty password".into()));
        }
        PasswordChange::Set(_) => true,
        PasswordChange::Clear => false,
    };
    let had_password = old.has_password;
    let mut next = file.clone();
    next.rooms[i] = Room {
        id: id.to_owned(),
        name: input.name,
        server: input.server,
        has_password,
        known_slot: input.known_slot,
        seed_name: input.seed_name,
        my_slots: input.my_slots,
        slots: input.slots,
        web_tracker,
        team: input.team,
    };
    let save = || {
        rooms::save(&rooms_path(config_dir), &next).map_err(|e| {
            eprintln!("could not save room {id}: {e}");
            SaveError::Other("could not save rooms.json".into())
        })
    };
    let mut keyring_unavailable = false;
    match input.password {
        PasswordChange::Keep => save()?,
        PasswordChange::Set(pw) => {
            let unavailable = |_| SaveError::SecretStoreUnavailable;
            let previous = secrets.get(id).map_err(unavailable)?;
            secrets.set(id, &pw).map_err(unavailable)?;
            if let Err(e) = save() {
                // Leave the keyring as rooms.json still describes it.
                let restored = match previous {
                    Some(old) => secrets.set(id, &old),
                    None => secrets.delete(id),
                };
                if restored.is_err() {
                    eprintln!("could not restore room {id}'s keyring entry");
                    return Err(SaveError::Other(
                        "could not save rooms.json, and the keyring may now hold the new password"
                            .into(),
                    ));
                }
                return Err(e);
            }
        }
        PasswordChange::Clear => {
            save()?;
            // Passwordless rooms never had an entry.
            keyring_unavailable = had_password && secrets.delete(id).is_err();
        }
    }
    *file = next;
    Ok(DeleteResult {
        keyring_unavailable,
    })
}

/// `wt` with its base normalised to an origin; a base that is not one is refused.
fn checked_tracker(wt: Option<WebTracker>) -> Result<Option<WebTracker>, SaveError> {
    wt.map(|mut t| {
        t.base = webtracker::normalize_base(&t.base)
            .ok_or_else(|| SaveError::Other("invalid web tracker address".into()))?;
        Ok(t)
    })
    .transpose()
}

/// The host of a server address (`[ws[s]://]host[:port]`), lowercased.
fn server_host(server: &str) -> String {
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

/// The password to probe `server` for room `room_id` with when none was typed: its saved one, if
/// it has one, `server` is on the room's saved host (any port or scheme) and the keyring can read
/// it (else empty, which the server refuses as a wrong password).
pub fn saved_password(
    file: &RoomsFile,
    secrets: &dyn SecretStore,
    room_id: &str,
    server: &str,
) -> String {
    let has_password = file.rooms.iter().any(|r| {
        r.id == room_id && r.has_password && server_host(&r.server) == server_host(server)
    });
    if !has_password {
        return String::new();
    }
    secrets.get(room_id).ok().flatten().unwrap_or_default()
}

/// Makes room `id` active (persisted), then [`connect`]s it. An unknown room or a failed write
/// changes nothing and starts nothing, so the caller keeps its current runner until this is `Ok`.
pub fn activate(
    config_dir: &Path,
    file: &mut RoomsFile,
    secrets: &dyn SecretStore,
    id: &str,
    start: impl FnOnce(&Room, &str) -> RoomRunner,
) -> Result<Option<RoomRunner>, String> {
    if !file.rooms.iter().any(|r| r.id == id) {
        return Err(format!("unknown room {id}"));
    }
    set_active(config_dir, file, Some(id.to_owned()))?;
    connect(file, secrets, id, start)
}

/// Starts room `id` with `start(room, password)`; writes nothing. Returns `None` without calling
/// `start` when the room has a password that can't be read: nothing connects and
/// `current_overview` reports `PasswordUnavailable`.
pub fn connect(
    file: &RoomsFile,
    secrets: &dyn SecretStore,
    id: &str,
    start: impl FnOnce(&Room, &str) -> RoomRunner,
) -> Result<Option<RoomRunner>, String> {
    let room = file
        .rooms
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("unknown room {id}"))?;
    let password = if room.has_password {
        // `NoEntry` and `Unavailable` both mean we can't connect.
        match secrets.get(id) {
            Ok(Some(pw)) => pw,
            _ => return Ok(None),
        }
    } else {
        String::new()
    };
    Ok(Some(start(room, &password)))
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
        runner: 0,
        seed_name: room.seed_name.clone(),
        banner: Some(RoomBanner::PasswordUnavailable),
        notice: None,
        chat_slot: None,
        slots: vec![],
        hints: vec![],
    })
}

/// Your slot `name` of the running room, with its saved pack choice and the `pack_dirs` searched;
/// None with no runner or for a slot that isn't yours.
pub fn slot_detail(
    config_dir: &Path,
    runner: Option<&RoomRunner>,
    name: &str,
    pack_dirs: &[PathBuf],
) -> Option<SlotDetail> {
    let r = runner?;
    let choice = slots::load(config_dir, r.seed_name(), name);
    let dirs = pack_dirs
        .iter()
        .map(|d| d.to_string_lossy().into_owned())
        .collect();
    r.slot_detail(name, choice.into(), dirs)
}

/// The active room, refused if slot `name` isn't one of yours in it.
fn active_room<'a>(file: &'a RoomsFile, name: &str) -> Result<&'a Room, String> {
    let room = file
        .active
        .as_deref()
        .and_then(|id| file.rooms.iter().find(|r| r.id == id))
        .ok_or("no active room")?;
    if !room.my_slots.iter().any(|s| s == name) {
        return Err(format!("unknown slot {name}"));
    }
    Ok(room)
}

/// Saves `choice` for your slot `name` of the active room (`slots/<seed>/<slot>.json`); the caller
/// then restarts the room so the choice applies. Refuses with no active room or a slot that isn't
/// yours.
pub fn save_slot_pack(
    config_dir: &Path,
    file: &RoomsFile,
    name: &str,
    choice: &PackChoice,
) -> Result<(), String> {
    let room = active_room(file, name)?;
    slots::save(config_dir, &room.seed_name, name, choice).map_err(|e| {
        eprintln!("could not save the pack choice of {name}: {e}");
        "could not save the pack choice".to_owned()
    })
}

/// Silences your slot `name` of the active room, or not: saved, then applied to the running room.
pub fn set_muted(state: &AppState, name: &str, muted: bool) -> Result<(), String> {
    let file = state.rooms.lock().unwrap();
    let room = active_room(&file, name)?;
    change_prefs(state, room, name, |p| p.muted = muted)
}

/// Picks `location` as the goal of your slot `name` of the active room, or clears the pick: saved,
/// then applied to the running room. Refuses anything but an exact location name of the slot's game,
/// so any location before the slot first connects.
pub fn set_goal(state: &AppState, name: &str, location: Option<&str>) -> Result<(), String> {
    let file = state.rooms.lock().unwrap();
    let room = active_room(&file, name)?;
    let goal = match location {
        None => None,
        Some(location) => {
            let runner = state.runner.lock().unwrap();
            let names = runner.as_ref().and_then(|r| r.loaded_names(name));
            let names =
                names.ok_or_else(|| format!("the location names of {name} are not loaded yet"))?;
            let id = names.location_id(location);
            Some(id.ok_or_else(|| format!("unknown location {location}"))?)
        }
    };
    change_prefs(state, room, name, |p| p.goal = goal)
}

/// Saves `change` to the prefs of slot `name` of the active `room`, then applies them to its
/// runner, if any. `room` borrows the locked `state.rooms`, which every runner swap takes first, so
/// the runner is still `room`'s after the write. Its own lock isn't held while writing: async tasks
/// take it.
fn change_prefs(
    state: &AppState,
    room: &Room,
    name: &str,
    change: impl FnOnce(&mut SlotPrefs),
) -> Result<(), String> {
    let prefs =
        slots::save_prefs(&state.config_dir, &room.seed_name, name, change).map_err(|e| {
            eprintln!("could not save the notification settings of {name}: {e}");
            "could not save the notification settings".to_owned()
        })?;
    if let Some(r) = state.runner.lock().unwrap().as_ref() {
        r.set_slot_prefs(name, prefs);
    }
    Ok(())
}

/// Turns each type of notification on or off, for every slot: saved, then applied from the next
/// toast on. A failed save changes nothing.
pub fn set_types(state: &AppState, types: NotifyTypes) -> Result<(), String> {
    // Held until applied, so that the file and the state end on the same change. The watcher reads
    // the state from an async task, so it must not wait for the write.
    static SAVE: Mutex<()> = Mutex::new(());
    let _guard = SAVE.lock().unwrap_or_else(|e| e.into_inner());
    settings::save(&state.config_dir, types).map_err(|e| {
        eprintln!("could not save the notification settings: {e}");
        "could not save the notification settings".to_owned()
    })?;
    state.notify_types.send_replace(types);
    Ok(())
}

/// The user's Archipelago, or the one proposed, and what it still needs. `None`: none was found.
pub fn logic_setup(state: &AppState) -> Option<Setup> {
    let saved = settings::archipelago(&state.config_dir);
    archipelago::setup(saved.as_deref(), &state.places)
}

/// Makes the file `path` the user's Archipelago: saved, nothing else. A refused file changes nothing.
pub fn choose(state: &AppState, path: &Path) -> Result<Option<Setup>, SetupError> {
    archipelago::check(path)?;
    settings::save_archipelago(&state.config_dir, path)
        .map_err(|e| SetupError::SaveFailed(e.to_string()))?;
    Ok(logic_setup(state))
}

/// Installs the helper file for the Archipelago at `shown`, then makes it the user's. `shown` must
/// still be what [`logic_setup`] says: a program that appeared since was never agreed to, and the
/// page can't name one of its own.
pub fn set_up(state: &AppState, shown: &Path) -> Result<Option<Setup>, SetupError> {
    let setup = logic_setup(state).filter(|s| s.path == shown);
    let setup = setup.ok_or(SetupError::Changed)?;
    archipelago::install(&setup.worlds).map_err(|e| SetupError::WriteFailed(e.to_string()))?;
    choose(state, &setup.path)
}

/// A new runner of `room`, with the saved prefs of your slots.
fn start_runner(
    state: &AppState,
    room: &Room,
    password: &str,
    packs: BTreeMap<String, SlotPack>,
) -> RoomRunner {
    let runner = RoomRunner::start(room, password, &state.cache_dir, packs);
    for name in &room.my_slots {
        let prefs = slots::load_prefs(&state.config_dir, &room.seed_name, name);
        runner.set_slot_prefs(name, prefs);
    }
    runner
}

/// What a room page's server `page` means for a runner on `running`, with `saved` in `rooms.json`.
#[derive(Debug, PartialEq)]
pub enum PortAction {
    /// The runner is already there.
    Keep,
    /// `rooms.json` already has it (an earlier refresh): restart only.
    Restart,
    SaveAndRestart,
}

pub fn port_action(page: &str, running: &str, saved: &str) -> PortAction {
    if page == running {
        PortAction::Keep
    } else if page == saved {
        PortAction::Restart
    } else {
        PortAction::SaveAndRestart
    }
}

/// Reads room `id`'s port from its room page (`<base>/room/<room_id>`), at most once per `gap`
/// (`checked` holds each room's last lookup), for a runner on `running`. A server different from
/// `running` is returned (to restart there), after writing it to `rooms.json` unless it is already
/// saved. Everything else returns `None` and changes nothing: no `room_id`, too soon, a failed
/// lookup, the runner's server, the room edited meanwhile, or a failed write. `rooms` is never
/// locked across the lookup.
pub async fn refresh_port(
    config_dir: &Path,
    rooms: &Mutex<RoomsFile>,
    checked: &Mutex<HashMap<RoomId, Instant>>,
    id: &str,
    gap: Duration,
    running: &str,
) -> Option<String> {
    let (old, url) = {
        let file = rooms.lock().unwrap();
        let room = file.rooms.iter().find(|r| r.id == id)?;
        let t = room.web_tracker.as_ref()?;
        let room_id = t.room_id.as_ref()?;
        let base = t.base.trim_end_matches('/');
        (room.server.clone(), format!("{base}/room/{room_id}"))
    };
    {
        let mut checked = checked.lock().unwrap();
        if checked.get(id).is_some_and(|t| t.elapsed() < gap) {
            return None;
        }
        checked.insert(id.to_owned(), Instant::now());
    }
    let server = webtracker::resolve_room_page(&url).await.ok()?.server?;
    let mut file = rooms.lock().unwrap();
    let mut next = file.clone();
    // Edited meanwhile (or deleted): the edit's restart wins.
    let room = next
        .rooms
        .iter_mut()
        .find(|r| r.id == id && r.server == old)?;
    match port_action(&server, running, &old) {
        PortAction::Keep => return None,
        PortAction::Restart => return Some(server),
        PortAction::SaveAndRestart => room.server = server.clone(),
    }
    if let Err(e) = rooms::save(&rooms_path(config_dir), &next) {
        eprintln!("could not save room {id}'s new port: {e}");
        return None;
    }
    *file = next;
    Some(server)
}

/// Calls `refresh` now (activation), then on every `changed` ping while `stuck()`, until it gives a
/// server (returned) or `changed` closes with its runner (`None`). Rate limiting is `refresh`'s.
pub async fn watch_port<F: Future<Output = Option<String>>>(
    mut changed: watch::Receiver<()>,
    stuck: impl Fn() -> bool,
    mut refresh: impl FnMut() -> F,
) -> Option<String> {
    let mut check = true;
    loop {
        if check && let Some(server) = refresh().await {
            return Some(server);
        }
        changed.changed().await.ok()?;
        check = stuck();
    }
}

/// Sends `text` on the active room's chat slot. No active room (or no runner): `NotConnected`.
pub fn say(runner: Option<&RoomRunner>, text: &str) -> Result<(), SayError> {
    runner.map_or(Err(SayError::NotConnected), |r| r.say(text))
}

/// Requests a hint for your slot `slot` in the active room. No active room: `NotConnected`.
pub fn hint(runner: Option<&RoomRunner>, slot: &str, req: &HintRequest) -> Result<(), HintError> {
    runner.map_or(Err(HintError::NotConnected), |r| r.request_hint(slot, req))
}

/// Runs `f` on tokio's blocking pool and awaits it. Every command touching `rooms`, `runner` or
/// the keyring goes through here: a plain sync `#[tauri::command]` runs on the main (UI) thread,
/// and `#[tauri::command(async)]` runs its sync body on an async worker, where the blocking
/// keyring must not run either (see `KeyringStore`). The `rooms`/`runner` locks are taken here too,
/// since a blocking-pool thread may hold them across keyring calls.
async fn blocking<T: Send + 'static>(
    app: AppHandle,
    f: impl FnOnce(&AppHandle, &AppState) -> T + Send + 'static,
) -> T {
    tauri::async_runtime::spawn_blocking(move || f(&app, &app.state::<AppState>()))
        .await
        .expect("blocking command panicked")
}

#[tauri::command]
async fn list_rooms(app: AppHandle) -> RoomsState {
    blocking(app, |_, state| rooms_state(&state.rooms.lock().unwrap())).await
}

#[tauri::command]
async fn delete_room(app: AppHandle, id: String) -> Result<DeleteResult, String> {
    blocking(app, move |_, state| delete_now(state, &id)).await
}

/// [`delete_room`]'s body, on a blocking-pool thread. The runner is only dropped once the room is
/// gone from `rooms.json`, and its `last_seen` file is removed last.
fn delete_now(state: &AppState, id: &str) -> Result<DeleteResult, String> {
    let mut file = state.rooms.lock().unwrap();
    let was_active = file.active.as_deref() == Some(id);
    let res = remove_room(&state.config_dir, &mut file, &state.secrets, id).map_err(|e| {
        eprintln!("could not delete room {id}: {e}");
        "could not save rooms.json".to_owned()
    })?;
    if was_active {
        // Dropping the runner closes its connections.
        state.runner.lock().unwrap().take();
    }
    // Not held while waiting for the runner's watcher.
    drop(file);
    tauri::async_runtime::block_on(forget_room(state, id));
    Ok(res)
}

/// Async: the probe is network I/O. With no typed password and a `room_id`, that room's saved
/// password is read on a blocking thread (the keyring can't run inside an async task) and only
/// used for the probe. Args are snake_case (`room_id`), like the rest of the IPC contract.
#[tauri::command(rename_all = "snake_case")]
async fn probe_room(
    app: AppHandle,
    server: String,
    password: String,
    slot: String,
    room_id: Option<String>,
) -> Result<RoomProbe, ProbeError> {
    let password = match room_id {
        Some(id) if password.is_empty() => {
            let server = server.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<AppState>();
                let file = state.rooms.lock().unwrap();
                saved_password(&file, &state.secrets, &id, &server)
            })
            .await
            .unwrap_or_default()
        }
        _ => password,
    };
    room::probe(&server, &password, &slot).await
}

#[tauri::command]
async fn get_room(app: AppHandle, id: String) -> Result<RoomEdit, String> {
    blocking(app, move |_, state| {
        room_edit(&state.rooms.lock().unwrap(), &id)
    })
    .await
}

/// The active room is restarted with the edit (new server, slots or password); an inactive room
/// stays inactive. The edit is saved even if the restart fails (the overview shows it).
#[tauri::command]
async fn update_room(
    app: AppHandle,
    id: String,
    input: UpdateRoomInput,
) -> Result<DeleteResult, SaveError> {
    blocking(app, move |app, state| {
        let mut file = state.rooms.lock().unwrap();
        let res = edit_room(&state.config_dir, &mut file, &state.secrets, &id, input)?;
        if file.active.as_deref() == Some(id.as_str()) {
            run_room(app, state, &file, &id);
        }
        Ok(res)
    })
    .await
}

/// `add_room` already made the new room active, so it is only started. A failed start still
/// returns the saved room's id (the overview shows the connection state).
#[tauri::command]
async fn save_room(app: AppHandle, input: SaveRoomInput) -> Result<RoomId, SaveError> {
    blocking(app, move |app, state| {
        let mut file = state.rooms.lock().unwrap();
        let id = add_room(
            &state.config_dir,
            &mut file,
            &state.secrets,
            input,
            crate::ap::run_uuid(),
        )?;
        run_room(app, state, &file, &id);
        Ok(id)
    })
    .await
}

/// Your slots of `room` and their pack with its saved overrides, by slot name, from each slot's saved choice: `Auto` takes
/// the first pack of `catalog` matching the slot's game, `Pack` that uid and variant, `None`
/// nothing. Slots left out (no match, a missing pack or variant, or `None`) show `NoPack`. Logs
/// each of your slots' outcome. Opens pack manifests (zips): call on the blocking pool only.
pub fn slot_packs(
    config_dir: &Path,
    room: &Room,
    catalog: &[PackInfo],
) -> BTreeMap<String, SlotPack> {
    let mut packs = BTreeMap::new();
    for s in room
        .slots
        .iter()
        .filter(|s| room.my_slots.contains(&s.name))
    {
        let pick = match slots::load(config_dir, &room.seed_name, &s.name) {
            PackChoice::None => None,
            PackChoice::Auto => catalog::for_game(catalog, &s.game).map(|p| (p, None)),
            PackChoice::Pack { uid, variant } => {
                let found = catalog.iter().find(|p| p.uid == uid);
                if found.is_none() {
                    eprintln!("slot {}: chosen pack {uid} is not installed", s.name);
                }
                found.map(|p| (p, Some(variant)))
            }
        };
        let pack = pick.and_then(|(info, variant)| {
            let opened = Pack::open(&info.path).and_then(|p| match &variant {
                Some(v) => p.with_variant(v),
                None => Ok(p),
            });
            opened
                .map_err(|e| eprintln!("slot {}: pack {}: {e}", s.name, info.path.display()))
                .ok()
        });
        match pack {
            Some(p) => {
                eprintln!(
                    "slot {} ({}): pack {} {} ({})",
                    s.name, s.game, p.manifest.name, p.manifest.version, p.variant
                );
                let uid = p.manifest.package_uid.clone();
                let (dir, seed, slot) = (
                    config_dir.to_owned(),
                    room.seed_name.clone(),
                    s.name.clone(),
                );
                let overrides = slots::load_overrides(&dir, &seed, &slot, &uid);
                let save = Box::new(move |o: &slots::Overrides| {
                    if let Err(e) = slots::save_overrides(&dir, &seed, &slot, &uid, o) {
                        eprintln!("slot {slot}: saving overrides: {e}");
                    }
                });
                packs.insert(
                    s.name.clone(),
                    SlotPack {
                        pack: p,
                        overrides,
                        save,
                    },
                );
            }
            None => eprintln!("slot {} ({}): no pack", s.name, s.game),
        }
    }
    packs
}

/// Scans the packs folders and resolves your slots' packs (`slot_packs`), then starts the room
/// with your slots' saved prefs.
/// Called on a blocking-pool thread (like the keyring work around it), so neither the scan nor the
/// pack opening blocks the UI or the reactor. `RoomRunner::start` spawns tokio tasks, so it needs
/// the runtime's context.
fn spawn_runner(app: &AppHandle, state: &AppState, room: &Room, password: &str) -> RoomRunner {
    // ponytail: rescans on every (re)start; cache the catalog if large folders make starts slow.
    let catalog = catalog::scan(&slots::pack_dirs(app.path().document_dir().ok()));
    let packs = slot_packs(&state.config_dir, room, &catalog);
    tauri::async_runtime::block_on(async { start_runner(state, room, password, packs) })
}

/// Activates room `id` and streams its overview, replacing the current runner only once
/// `rooms.json` is written (a failed write keeps the old runner, matching the unchanged `active`).
/// Called with `state.rooms` locked (lock order: rooms, then runner), on a blocking-pool thread: it
/// reads the keyring.
fn start_room(
    app: &AppHandle,
    state: &AppState,
    file: &mut RoomsFile,
    id: &str,
) -> Result<(), String> {
    let next = activate(&state.config_dir, file, &state.secrets, id, |room, pw| {
        spawn_runner(app, state, room, pw)
    })?;
    install_runner(app, state, file, id, next);
    Ok(())
}

/// [`start_room`] for a room that is already active in `rooms.json`: nothing is written. Errors
/// (an unknown room) are only logged.
fn run_room(app: &AppHandle, state: &AppState, file: &RoomsFile, id: &str) {
    match connect(file, &state.secrets, id, |room, pw| {
        spawn_runner(app, state, room, pw)
    }) {
        Ok(next) => install_runner(app, state, file, id, next),
        Err(e) => eprintln!("could not start room {id}: {e}"),
    }
}

/// Makes `next` the current runner (dropping the old one closes its connections), then streams it.
fn install_runner(
    app: &AppHandle,
    state: &AppState,
    file: &RoomsFile,
    id: &str,
    next: Option<RoomRunner>,
) {
    let mut runner = state.runner.lock().unwrap();
    *runner = next;
    let Some(r) = runner.as_ref() else { return };
    emit_overviews(app.clone(), r.subscribe());
    emit_chat(app.clone(), r.id(), r.subscribe_chat());
    let Some(room) = file.rooms.iter().find(|room| room.id == id) else {
        return;
    };
    show_notes(app.clone(), room.clone(), r.subscribe());
    let refreshable = |t: &WebTracker| t.room_id.is_some();
    if room.web_tracker.as_ref().is_some_and(refreshable) {
        spawn_port_watch(
            app.clone(),
            id.to_owned(),
            r.server().to_owned(),
            r.subscribe(),
        );
    }
}

/// `read` of the current runner, None unless it is the one behind `changed`.
fn current_runner<T>(
    state: &AppState,
    changed: &watch::Receiver<()>,
    read: impl Fn(&RoomRunner) -> T,
) -> Option<T> {
    let runner = state.runner.lock().unwrap();
    runner
        .as_ref()
        .filter(|r| r.subscribe().same_channel(changed))
        .map(read)
}

/// Tauri glue (untested; its parts are `watch_port`, `refresh_port` and `start_room`): while the
/// runner behind `changed` (connected to `running`) is current, refreshes room `id`'s port on
/// activation and when it is stuck. A new port restarts the room through `start_room` on a
/// blocking thread (it reads the keyring) and sets the `PortChanged` notice on the new runner,
/// whose own watch then starts rate-limited.
fn spawn_port_watch(app: AppHandle, id: RoomId, running: String, changed: watch::Receiver<()>) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let stuck = || current_runner(&state, &changed, RoomRunner::stuck) == Some(true);
        let refresh = || {
            refresh_port(
                &state.config_dir,
                &state.rooms,
                &state.port_checked,
                &id,
                PORT_CHECK_EVERY,
                &running,
            )
        };
        let Some(server) = watch_port(changed.clone(), stuck, refresh).await else {
            return;
        };
        let app = app.clone();
        let restart = tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<AppState>();
            let mut file = state.rooms.lock().unwrap();
            if file.active.as_deref() != Some(id.as_str())
                || current_runner(&state, &changed, |_| ()).is_none()
            {
                return; // replaced or disconnected meanwhile: the saved port applies next time
            }
            if let Err(e) = start_room(&app, &state, &mut file, &id) {
                eprintln!("could not restart room {id} on its new port: {e}");
            } else if let Some(r) = state.runner.lock().unwrap().as_ref() {
                r.set_notice(RoomNotice::PortChanged { server });
            }
        });
        let _ = restart.await;
    });
}

/// Emits the full overview on every change, at most 4 times a second. Ends once the runner and
/// its slot tasks are gone (the watch channel closes).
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

/// Shows a desktop notification for what changes in the room (see [`watch_notes`]).
fn show_notes(app: AppHandle, room: Room, changed: watch::Receiver<()>) {
    tauri::async_runtime::spawn(async move {
        let show = |note: Note| {
            let toast = app.notification().builder();
            if let Err(e) = toast.title(note.title).body(note.body).show() {
                eprintln!("could not show a notification: {e}");
            }
        };
        watch_notes(&app.state::<AppState>(), room.into(), changed, show).await;
    });
}

/// How often [`watch_notes`] looks at pending notes when nothing else changes.
const NOTES_EVERY: Duration = Duration::from_millis(500);

/// Least time between two saves of changes that can wait (see [`watch_notes`]).
const SAVE_EVERY: Duration = Duration::from_secs(30);

/// `show`s the notes of the runner behind `changed`, compared with what the last run of `room`
/// reported. Ends once that runner is gone or is no longer the current one, so its baseline is never
/// compared with another room.
///
/// It is the only one to touch the room's file from before it reads it until its last save is done.
/// So the next runner's watcher reads everything this one reported, and is never overwritten by it.
async fn watch_notes(
    state: &AppState,
    room: Arc<Room>,
    changed: watch::Receiver<()>,
    show: impl Fn(Note),
) {
    let turn = last_seen_turn(state, &room.id);
    let _turn = turn.lock().await;
    let saved = {
        let (dir, room) = (state.config_dir.clone(), room.clone());
        tokio::task::spawn_blocking(move || last_seen::load(&dir, &room)).await
    };
    let notifier = Notifier::new(saved.unwrap_or_default());
    let on_disk = Arc::new(notifier.baseline());
    let (save, to_save) = watch::channel(on_disk.clone());
    // Side by side, so that a slow disk delays no note.
    tokio::join!(
        feed_notifier(state, changed, show, notifier, save),
        save_last_seen(&state.config_dir, room, on_disk, to_save),
    );
}

/// The lock on what is saved of room `id`. Entries stay: they are few and small, and a new one
/// would let two owners in.
fn last_seen_turn(state: &AppState, id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut turns = state.last_seen.lock().unwrap();
    turns.entry(id.to_owned()).or_default().clone()
}

/// Feeds `notifier` at most 4 times a second and `show`s its notes. Wakes on a change, of the room
/// or of the types that are on, every [`NOTES_EVERY`] only while a note is pending, and once when a
/// save is due.
///
/// `save` gets its baseline right after the notes when it is urgent (see [`Notifier::take_urgent`])
/// or the types changed, else [`SAVE_EVERY`] after the last time at the earliest, and at the end.
async fn feed_notifier(
    state: &AppState,
    mut changed: watch::Receiver<()>,
    show: impl Fn(Note),
    mut notifier: Notifier,
    save: watch::Sender<Arc<RoomBaseline>>,
) {
    // tokio's clock, which the tests pause.
    use tokio::time::Instant;
    let mut types_changed = state.notify_types.subscribe();
    let mut types = *types_changed.borrow_and_update();
    let mut saved_at = Instant::now();
    let mut save_due = None;
    loop {
        let change = async {
            tokio::select! {
                open = changed.changed() => open,
                open = types_changed.changed() => open,
            }
        };
        let note_due = notifier.is_pending().then(|| Instant::now() + NOTES_EVERY);
        let open = match note_due.into_iter().chain(save_due).min() {
            Some(at) => (tokio::time::timeout_at(at, change).await).unwrap_or(Ok(())),
            None => change.await,
        };
        if open.is_err() {
            break;
        }
        let Some(views) = current_runner(state, &changed, RoomRunner::views) else {
            break;
        };
        let locale = *state.locale.lock().unwrap();
        let types_before = std::mem::replace(&mut types, *types_changed.borrow_and_update());
        let now = Instant::now();
        notifier
            .update(now.into_std(), locale, types, &views)
            .into_iter()
            .for_each(&show);
        // Something may have changed silently: comparing is left to the save.
        let due = *save_due.get_or_insert(saved_at + SAVE_EVERY);
        // Saving a switch at once keeps the next run from reporting what the type silenced.
        if notifier.take_urgent() || types != types_before || now >= due {
            save.send_replace(Arc::new(notifier.baseline()));
            saved_at = now;
            save_due = None;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    save.send_replace(Arc::new(notifier.baseline()));
}

/// Saves the latest of `baselines` whenever it differs from the file's (`on_disk`), one write at a
/// time, until its sender is gone and the last one is saved. A failed write is logged and tried
/// again with the next baseline.
async fn save_last_seen(
    config_dir: &Path,
    room: Arc<Room>,
    on_disk: Arc<RoomBaseline>,
    mut baselines: watch::Receiver<Arc<RoomBaseline>>,
) {
    // None after a failed write, which may have removed the file.
    let mut on_disk = Some(on_disk);
    while baselines.changed().await.is_ok() {
        let next = baselines.borrow_and_update().clone();
        if on_disk.as_ref() == Some(&next) {
            continue;
        }
        let write = {
            let (dir, room, next) = (config_dir.to_owned(), room.clone(), next.clone());
            move || last_seen::save(&dir, &room, &next)
        };
        let saved = tokio::task::spawn_blocking(write).await;
        match saved.unwrap_or_else(|e| Err(e.into())) {
            Ok(()) => on_disk = Some(next),
            Err(e) => {
                on_disk = None;
                eprintln!("could not save what room {} last reported: {e}", room.id);
            }
        }
    }
}

/// Removes what was saved of room `id`, once its runner is dropped: this waits for the last save of
/// its watcher.
async fn forget_room(state: &AppState, id: &str) {
    let turn = last_seen_turn(state, id);
    let _turn = turn.lock().await;
    let (dir, room) = (state.config_dir.clone(), id.to_owned());
    let removed = tokio::task::spawn_blocking(move || last_seen::remove(&dir, &room)).await;
    if let Err(e) = removed.unwrap_or_else(|e| Err(e.into())) {
        eprintln!("could not remove what room {id} last reported: {e}");
    }
}

/// The `chat` event's payload: `runner` is [`Overview::runner`], whose ids `lines` follow.
#[derive(Clone, Serialize)]
pub struct ChatEvent<'a> {
    pub runner: u64,
    pub lines: &'a [ChatEntry],
}

/// Emits the chat lines added since the last emit (ids above the last one sent), at most 4
/// times a second. Ids restart at 0 per runner: the frontend reloads with `get_chat` when
/// `Overview::runner` changes and ignores events of another runner. Ends once the runner's slot
/// tasks are gone (the watch channel closes).
fn emit_chat(app: AppHandle, runner: u64, mut chat: watch::Receiver<ChatBuffer>) {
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
                let event = ChatEvent {
                    runner,
                    lines: &new,
                };
                if current && let Err(e) = app.emit("chat", event) {
                    eprintln!("could not emit chat: {e}");
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
}

#[tauri::command]
async fn activate_room(app: AppHandle, id: String) -> Result<(), String> {
    blocking(app, move |app, state| {
        let mut file = state.rooms.lock().unwrap();
        start_room(app, state, &mut file, &id)
    })
    .await
}

/// Closes every connection and clears the active room, so the next launch doesn't reconnect.
/// The runner is only dropped once `rooms.json` is written.
#[tauri::command]
async fn disconnect_room(app: AppHandle) -> Result<(), String> {
    blocking(app, |_, state| {
        let mut file = state.rooms.lock().unwrap();
        set_active(&state.config_dir, &mut file, None)?;
        state.runner.lock().unwrap().take();
        Ok(())
    })
    .await
}

#[tauri::command]
async fn get_overview(app: AppHandle) -> Option<Overview> {
    blocking(app, |_, state| {
        let file = state.rooms.lock().unwrap();
        current_overview(&file, state.runner.lock().unwrap().as_ref())
    })
    .await
}

/// One slot's detail page in the active room; `None` with no active room or no such slot.
#[tauri::command]
async fn get_slot(app: AppHandle, name: String) -> Option<SlotDetail> {
    blocking(app, move |app, state| {
        let dirs = slots::pack_dirs(app.path().document_dir().ok());
        slot_detail(
            &state.config_dir,
            state.runner.lock().unwrap().as_ref(),
            &name,
            &dirs,
        )
    })
    .await
}

/// Every installed pack (scanned now, in catalog order: the first match is the `Auto` one).
#[tauri::command]
async fn list_packs(app: AppHandle) -> Vec<PackInfo> {
    blocking(app, |app, _| {
        catalog::scan(&slots::pack_dirs(app.path().document_dir().ok()))
    })
    .await
}

/// Saves your slot's pack choice, then restarts the active room so it applies.
#[tauri::command]
async fn set_slot_pack(app: AppHandle, name: String, choice: SlotChoice) -> Result<(), String> {
    blocking(app, move |app, state| {
        let file = state.rooms.lock().unwrap();
        save_slot_pack(&state.config_dir, &file, &name, &choice.into())?;
        if let Some(id) = file.active.clone() {
            run_room(app, state, &file, &id);
        }
        Ok(())
    })
    .await
}

/// Silences your slot's notifications, or not, without a restart.
#[tauri::command]
async fn set_slot_muted(app: AppHandle, name: String, muted: bool) -> Result<(), String> {
    blocking(app, move |_, state| set_muted(state, &name, muted)).await
}

/// Picks your slot's goal by its exact location name, without a restart; `null` goes back to the
/// known goal.
#[tauri::command]
async fn set_slot_goal(
    app: AppHandle,
    name: String,
    location: Option<String>,
) -> Result<(), String> {
    blocking(app, move |_, state| {
        set_goal(state, &name, location.as_deref())
    })
    .await
}

/// The active room's chat buffer, oldest first; empty with no active room.
#[tauri::command]
async fn get_chat(app: AppHandle) -> Vec<ChatEntry> {
    blocking(app, |_, state| {
        state
            .runner
            .lock()
            .unwrap()
            .as_ref()
            .map(RoomRunner::chat)
            .unwrap_or_default()
    })
    .await
}

#[tauri::command]
async fn send_chat(app: AppHandle, text: String) -> Result<(), SayError> {
    blocking(app, move |_, state| {
        say(state.runner.lock().unwrap().as_ref(), &text)
    })
    .await
}

/// Your slot's game's item and location names; null with no active room or for others' slots.
#[tauri::command]
async fn get_hint_names(app: AppHandle, name: String) -> Option<HintNames> {
    blocking(app, move |_, state| {
        state
            .runner
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|r| r.hint_names(&name))
    })
    .await
}

/// Sends `!hint <target>` (Item) or `!hint_location <target>` (Location) on your slot `name`'s
/// own connection.
#[tauri::command]
async fn request_hint(
    app: AppHandle,
    name: String,
    kind: HintKind,
    target: String,
) -> Result<(), HintError> {
    blocking(app, move |_, state| {
        let req = HintRequest { kind, name: target };
        hint(state.runner.lock().unwrap().as_ref(), &name, &req)
    })
    .await
}

/// `f` on the active room's runner; `Err` with no active room.
async fn on_runner<T: Send + 'static>(
    app: AppHandle,
    f: impl FnOnce(&RoomRunner) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    blocking(app, |_, state| {
        state
            .runner
            .lock()
            .unwrap()
            .as_ref()
            .map_or_else(|| Err("no active room".into()), f)
    })
    .await
}

/// Your slot's pack UI; `null` until its pack has evaluated once.
#[tauri::command]
async fn get_pack_ui(app: AppHandle, name: String) -> Result<Option<Arc<PackUi>>, String> {
    on_runner(app, move |r| r.pack_ui(&name)).await
}

/// Your slot's pack state; `null` while its `rev` is still `since`.
#[tauri::command]
async fn get_pack_state(
    app: AppHandle,
    name: String,
    since: Option<u64>,
) -> Result<Option<Arc<PackState>>, String> {
    on_runner(app, move |r| r.pack_state(&name, since)).await
}

#[tauri::command]
async fn click_item(
    app: AppHandle,
    name: String,
    code: String,
    button: ItemButton,
) -> Result<(), String> {
    on_runner(app, move |r| r.click_item(&name, &code, button)).await
}

#[tauri::command]
async fn click_section(
    app: AppHandle,
    name: String,
    location: String,
    section: usize,
    button: SectionButton,
) -> Result<(), String> {
    on_runner(app, move |r| {
        r.click_section(&name, &location, section, button)
    })
    .await
}

#[tauri::command]
async fn reset_overrides(app: AppHandle, name: String) -> Result<(), String> {
    on_runner(app, move |r| r.reset_overrides(&name)).await
}

/// Image types the `pack:` scheme serves (the target packs only use png and jpg).
const PACK_IMAGE_TYPES: [(&str, &str); 4] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
];

/// Serves a `pack:` URL's path, `/<runner>/<slot>/<file>` percent-encoded as a whole by
/// `convertFileSrc`, with `<slot>` percent-encoded once more (`packImageUrl` in `src/ipc.ts`),
/// since slot names may hold `/`. Only image `file`s of your slot `slot`'s pack in the current
/// runner `runner`, through the pack's trust boundary (`Pack::read_bytes`). Malformed → 400,
/// anything else refused → 404; callers send only the status, never why. Blocking (file reads).
pub fn pack_file(
    runner: &Mutex<Option<RoomRunner>>,
    uri_path: &str,
) -> Result<(Vec<u8>, &'static str), tauri::http::StatusCode> {
    use tauri::http::StatusCode;
    let bad = StatusCode::BAD_REQUEST;
    let path = uri_path
        .strip_prefix('/')
        .and_then(percent_decode)
        .ok_or(bad)?;
    let (id, rest) = path.split_once('/').ok_or(bad)?;
    let (slot, file) = rest.split_once('/').ok_or(bad)?;
    let id: u64 = id.parse().map_err(|_| bad)?;
    let slot = percent_decode(slot).ok_or(bad)?;
    let ext = Path::new(file)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let mime = PACK_IMAGE_TYPES
        .iter()
        .find(|(e, _)| ext.as_deref() == Some(*e))
        .map(|(_, mime)| *mime)
        .ok_or(StatusCode::NOT_FOUND)?;
    let pack = runner
        .lock()
        .unwrap()
        .as_ref()
        .filter(|r| r.id() == id)
        .and_then(|r| r.pack(&slot).ok())
        .ok_or(StatusCode::NOT_FOUND)?;
    let bytes = pack.read_bytes(file).map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((bytes, mime))
}

/// `%XX` decoded (nothing else), as UTF-8; None on a bad escape or bytes.
fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            let mut hex = || char::from(bytes.next()?).to_digit(16);
            (hex()? * 16 + hex()?) as u8
        } else {
            b
        });
    }
    String::from_utf8(out).ok()
}

/// The response to a `pack:` request (see [`pack_file`]): cached for good, since a URL names one
/// runner's pack; errors carry only their status.
fn pack_response(
    file: Result<(Vec<u8>, &'static str), tauri::http::StatusCode>,
) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{Response, header};
    let builder = Response::builder().header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    match file {
        Ok((body, mime)) => builder
            .header(header::CONTENT_TYPE, mime)
            .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
            .body(body),
        Err(status) => builder
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain")
            .body(status.canonical_reason().unwrap_or_default().into()),
    }
    .expect("static headers are valid")
}

/// Async: network I/O only, never the keyring.
#[tauri::command]
async fn resolve_room_page(url: String) -> Result<RoomPage, WebTrackerError> {
    webtracker::resolve_room_page(&url).await
}

/// Which types of notification are on. Sync: it only takes a short lock.
#[tauri::command]
fn get_notify_types(state: tauri::State<'_, AppState>) -> NotifyTypes {
    *state.notify_types.borrow()
}

/// Replaces the types of notification that are on (all of them, not only what changed), without a
/// restart.
#[tauri::command]
async fn set_notify_types(app: AppHandle, types: NotifyTypes) -> Result<(), String> {
    blocking(app, move |_, state| set_types(state, types)).await
}

/// See [`logic_setup`].
#[tauri::command]
async fn get_logic_setup(app: AppHandle) -> Option<Setup> {
    blocking(app, |_, state| logic_setup(state)).await
}

/// Asks for the user's Archipelago with a native dialog, then [`choose`]s it. Cancelled: nothing
/// changes. Opened from here, so the page needs no permission for dialogs or files.
#[tauri::command]
async fn choose_archipelago(window: tauri::WebviewWindow) -> Result<Option<Setup>, SetupError> {
    blocking(window.app_handle().clone(), move |app, state| {
        // Waits for the user with no lock held.
        let picked = app.dialog().file().set_parent(&window).blocking_pick_file();
        let Some(picked) = picked else {
            return Ok(logic_setup(state));
        };
        let path = picked.into_path().map_err(|_| SetupError::NotArchipelago)?;
        choose(state, &path)
    })
    .await
}

/// See [`set_up`]. `path`: the Archipelago the page shows.
#[tauri::command]
async fn set_up_helper(app: AppHandle, path: PathBuf) -> Result<Option<Setup>, SetupError> {
    blocking(app, move |_, state| set_up(state, &path)).await
}

/// The language of the next notifications. Sync: it only takes the short `locale` lock.
#[tauri::command]
fn set_locale(state: tauri::State<'_, AppState>, locale: Locale) {
    *state.locale.lock().unwrap() = locale;
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let path = app.path();
            app.manage(AppState::load(
                path.app_config_dir()?,
                path.app_cache_dir()?,
                Places::new(path.home_dir()?, path.data_dir()?, path.download_dir().ok()),
            ));
            // Auto-connect the persisted active room, off the main thread (keyring, fsync).
            tauri::async_runtime::spawn(blocking(app.handle().clone(), |app, state| {
                let mut file = state.rooms.lock().unwrap();
                if let Some(id) = file.active.clone()
                    && let Err(e) = start_room(app, state, &mut file, &id)
                {
                    eprintln!("could not reconnect room {id}: {e}");
                }
            }));
            Ok(())
        })
        // Pack images (`packImageUrl` in `src/ipc.ts`), read on the blocking pool.
        .register_asynchronous_uri_scheme_protocol("pack", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let path = request.uri().path().to_owned();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<AppState>();
                responder.respond(pack_response(pack_file(&state.runner, &path)));
            });
        })
        .invoke_handler(tauri::generate_handler![
            list_rooms,
            delete_room,
            probe_room,
            save_room,
            get_room,
            update_room,
            activate_room,
            disconnect_room,
            get_overview,
            get_slot,
            list_packs,
            set_slot_pack,
            set_slot_muted,
            set_slot_goal,
            get_chat,
            send_chat,
            get_hint_names,
            request_hint,
            get_pack_ui,
            get_pack_state,
            click_item,
            click_section,
            reset_overrides,
            resolve_room_page,
            set_locale,
            get_notify_types,
            set_notify_types,
            get_logic_setup,
            choose_archipelago,
            set_up_helper
        ])
        .run(tauri::generate_context!())
        .expect("error while running the Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archipelago::HelperState;
    use crate::archipelago::tests::{Computer, nowhere};
    use crate::room::tests::{set_goal_status, set_hints};
    use crate::rooms::{ProbeSlot, Room};
    use crate::secrets::MemoryStore;

    fn temp_dir(name: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("amethyst-app-{}-{n}-{name}", std::process::id()));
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
    fn request_hint_without_an_active_room_is_not_connected() {
        let req: HintRequest =
            serde_json::from_value(serde_json::json!({"kind": "Location", "name": "Cave"}))
                .unwrap();
        assert_eq!(req.kind, HintKind::Location);
        let err = hint(None, "P1", &req).unwrap_err();
        assert_eq!(err, HintError::NotConnected);
        assert_eq!(serde_json::to_value(err).unwrap(), "NotConnected");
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
        let mut runners = vec![];
        for (id, want) in [("a", "pw-a"), ("b", "")] {
            let mut got = None;
            let runner = activate(&dir, &mut file, &secrets, id, |room, pw| {
                got = Some((room.id.clone(), pw.to_owned()));
                // No slots: nothing is spawned, so no runtime is needed.
                RoomRunner::start(room, pw, &cache, Default::default())
            })
            .unwrap()
            .unwrap();
            assert_eq!(got, Some((id.to_owned(), want.to_owned())));
            assert_eq!(file.active.as_deref(), Some(id));
            let o = current_overview(&file, Some(&runner)).unwrap();
            assert_eq!((o.room_id.as_str(), o.banner), (id, None));
            runners.push(o.runner);
        }
        // Each (re)start gets a new id, so the chat panel knows the ids restarted.
        assert!(runners[0] != 0 && runners[0] != runners[1], "{runners:?}");
        assert_eq!(current_overview(&file, None).unwrap().runner, 0);
    }

    fn app_state(dir: &Path) -> AppState {
        AppState::load(dir.into(), dir.into(), nowhere())
    }

    #[tokio::test(start_paused = true)]
    async fn a_replaced_runners_watcher_ends_and_the_next_one_starts_from_its_state() {
        use crate::room::tests::{room, set_goal_status, wait_until};
        let dir = temp_dir("notes");
        let room = Arc::new(room("ws://127.0.0.1:1", &["P1"]));
        let start = |goals: [i64; 2]| {
            let r = RoomRunner::start(&room, "", &dir, BTreeMap::new());
            set_goal_status(&r, "P2", Some(goals[0]));
            set_goal_status(&r, "P3", Some(goals[1]));
            r
        };
        let first = start([20, 20]);
        let state = Arc::new(app_state(&dir));
        let shown = Arc::new(Mutex::new(Vec::<String>::new()));
        let watch = |r: &RoomRunner| {
            let (state, room) = (state.clone(), room.clone());
            let (shown, changed) = (shown.clone(), r.subscribe());
            tokio::spawn(async move {
                watch_notes(&state, room, changed, |n| {
                    shown.lock().unwrap().push(n.body)
                })
                .await
            })
        };
        // The test's runtime has one thread, so this lets a new watcher adopt its first state.
        let adopt = || tokio::time::sleep(Duration::from_millis(20));

        let old = watch(&first);
        *state.runner.lock().unwrap() = Some(first);
        adopt().await;
        set_goal_status(
            state.runner.lock().unwrap().as_ref().unwrap(),
            "P2",
            Some(30),
        );
        wait_until("P2's toast", || *shown.lock().unwrap() == ["P2"]).await;

        // Replaced but still alive: only the "is it current" check can end its watcher.
        let second = start([30, 20]);
        let new = watch(&second);
        let first = state.runner.lock().unwrap().replace(second).unwrap();
        set_goal_status(&first, "P3", Some(30));
        tokio::time::timeout(Duration::from_secs(5), old)
            .await
            .expect("the old watcher ends")
            .unwrap();
        // Longer than anything stays pending.
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert_eq!(*shown.lock().unwrap(), ["P2"], "P2's goal is not new");

        set_goal_status(
            state.runner.lock().unwrap().as_ref().unwrap(),
            "P3",
            Some(30),
        );
        wait_until("P3's toast", || *shown.lock().unwrap() == ["P2", "P3"]).await;

        drop(state.runner.lock().unwrap().take());
        tokio::time::timeout(Duration::from_secs(5), new)
            .await
            .expect("a disconnected room's watcher ends")
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_pending_note_dies_with_its_runner() {
        use crate::room::tests::{room, set_goal_status};
        let dir = temp_dir("notes-pending");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        let runner = RoomRunner::start(&room, "", &dir, BTreeMap::new());
        runner.stop(); // so that only this test changes it
        set_goal_status(&runner, "P2", Some(20));
        let changed = runner.subscribe();
        let state = app_state(&dir);
        *state.runner.lock().unwrap() = Some(runner);
        let replace = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            set_goal_status(
                state.runner.lock().unwrap().as_ref().unwrap(),
                "P2",
                Some(30),
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
            // Kept alive and silent: the watcher finds out by itself.
            state.runner.lock().unwrap().take()
        };
        let watch = watch_notes(&state, room.into(), changed, |n| panic!("shown: {n:?}"));
        let both = async { tokio::join!(watch, replace) };
        tokio::time::timeout(Duration::from_secs(5), both)
            .await
            .expect("the watcher ends");
    }

    #[tokio::test(start_paused = true)]
    async fn the_watcher_sleeps_unless_a_note_or_a_save_is_pending() {
        use crate::room::tests::{room, set_goal_status};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = temp_dir("notes-sleep");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        let runner = RoomRunner::start(&room, "", &dir, BTreeMap::new());
        runner.stop(); // so that only this test changes it
        let changed = runner.subscribe();
        let state = Arc::new(app_state(&dir));
        *state.runner.lock().unwrap() = Some(runner);
        let set = |status| {
            let runner = state.runner.lock().unwrap();
            set_goal_status(runner.as_ref().unwrap(), "P2", Some(status));
        };
        let shown = Arc::new(Mutex::new(Vec::<String>::new()));
        let wakes = Arc::new(AtomicUsize::new(0));
        // Its own task, so only its own wake-ups are counted.
        let watcher = {
            let (state, shown, wakes) = (state.clone(), shown.clone(), wakes.clone());
            tokio::spawn(async move {
                let show = |n: Note| shown.lock().unwrap().push(n.body);
                let mut watch = std::pin::pin!(watch_notes(&state, room.into(), changed, show));
                std::future::poll_fn(|cx| {
                    wakes.fetch_add(1, Ordering::Relaxed);
                    watch.as_mut().poll(cx)
                })
                .await
            })
        };
        // Once what changed is saved, which can wait 30 s.
        let sleeps_for_an_hour = async || {
            tokio::time::sleep(Duration::from_secs(31)).await;
            let before = wakes.load(Ordering::Relaxed);
            tokio::time::sleep(Duration::from_secs(3600)).await;
            assert_eq!(wakes.load(Ordering::Relaxed), before);
        };

        set(20);
        tokio::time::sleep(Duration::from_secs(1)).await;
        sleeps_for_an_hour().await;

        // No other change arrives, yet the toast comes.
        set(30);
        tokio::time::sleep(Duration::from_millis(1900)).await;
        assert!(shown.lock().unwrap().is_empty(), "too early");
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert_eq!(*shown.lock().unwrap(), ["P2"]);
        tokio::time::sleep(Duration::from_secs(1)).await;
        sleeps_for_an_hour().await;
        assert_eq!(*shown.lock().unwrap(), ["P2"]);
        watcher.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_language_switch_applies_to_the_next_toast() {
        use crate::room::tests::{room, set_goal_status, wait_until};
        let dir = temp_dir("locale");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        let runner = RoomRunner::start(&room, "", &dir, BTreeMap::new());
        set_goal_status(&runner, "P2", Some(20));
        set_goal_status(&runner, "P3", Some(20));
        let changed = runner.subscribe();
        let state = app_state(&dir);
        *state.runner.lock().unwrap() = Some(runner);
        let reach_goal = |player| {
            let runner = state.runner.lock().unwrap();
            set_goal_status(runner.as_ref().unwrap(), player, Some(30));
        };
        let titles = Mutex::new(Vec::<String>::new());
        let switch = async {
            // Lets the watcher adopt its first state.
            tokio::time::sleep(Duration::from_millis(20)).await;
            reach_goal("P2");
            wait_until("P2's toast", || *titles.lock().unwrap() == ["Goal reached"]).await;
            *state.locale.lock().unwrap() = Locale::Fr;
            reach_goal("P3");
            wait_until("P3's toast", || {
                *titles.lock().unwrap() == ["Goal reached", "Objectif atteint"]
            })
            .await;
        };
        tokio::select! {
            () = watch_notes(&state, room.into(), changed, |n| titles.lock().unwrap().push(n.title)) => {
                panic!("the watcher ended")
            }
            () = switch => {}
        }
    }

    const NO_GOALS: NotifyTypes = NotifyTypes {
        unlocked: true,
        unstuck: true,
        hint: true,
        goal_achievable: true,
        goal_reached: false,
    };

    #[tokio::test(start_paused = true)]
    async fn a_type_switch_applies_to_the_next_toast() {
        use crate::room::tests::{room, set_goal_status, wait_until};
        let dir = temp_dir("types");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        let runner = RoomRunner::start(&room, "", &dir, BTreeMap::new());
        runner.stop(); // so that only this test changes it
        for player in ["P2", "P3", "P4"] {
            set_goal_status(&runner, player, Some(20));
        }
        let changed = runner.subscribe();
        let state = app_state(&dir);
        set_types(&state, NO_GOALS).unwrap();
        *state.runner.lock().unwrap() = Some(runner);
        let reach_goal = |player| {
            let runner = state.runner.lock().unwrap();
            set_goal_status(runner.as_ref().unwrap(), player, Some(30));
        };
        let shown = Mutex::new(Vec::<String>::new());
        let switch = async {
            let a_minute = || tokio::time::sleep(Duration::from_secs(60));
            state
                .runner
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .set_slot_prefs("P1", Default::default());
            a_minute().await;
            reach_goal("P2");
            a_minute().await;
            set_types(&state, NotifyTypes::default()).unwrap();
            // Nothing else changes in between: the switch itself must wake the watcher, or it
            // would take P3's goal for one from before.
            a_minute().await;
            assert!(
                shown.lock().unwrap().is_empty(),
                "P2's goal is not replayed"
            );
            reach_goal("P3");
            wait_until("P3's toast", || *shown.lock().unwrap() == ["P3"]).await;
            set_types(&state, NO_GOALS).unwrap();
            reach_goal("P4");
            a_minute().await;
            assert_eq!(*shown.lock().unwrap(), ["P3"]);
        };
        tokio::select! {
            () = watch_notes(&state, room.into(), changed, |n| shown.lock().unwrap().push(n.body)) => {
                panic!("the watcher ended")
            }
            () = switch => {}
        }
    }

    /// The toasts of a room that only the test changes: nothing connects.
    #[derive(Clone)]
    struct Toasts {
        state: Arc<AppState>,
        /// Title and body.
        shown: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl Toasts {
        /// As after an app start, with the files in `dir`.
        fn new(dir: &Path) -> Toasts {
            Toasts {
                state: Arc::new(app_state(dir)),
                shown: Arc::default(),
            }
        }

        /// Makes a new runner of `room` the current one, as `install_runner` does. Its players have
        /// these goal statuses, and your slot P1 these hints.
        fn start(
            &self,
            room: &Room,
            goals: &[(&str, i64)],
            hints: &[&str],
        ) -> tokio::task::JoinHandle<()> {
            let runner = RoomRunner::start(room, "", &self.state.cache_dir, BTreeMap::new());
            runner.stop();
            let changed = runner.subscribe();
            for (player, status) in goals {
                set_goal_status(&runner, player, Some(*status));
            }
            set_hints(&runner, "P1", hints);
            *self.state.runner.lock().unwrap() = Some(runner);
            let (toasts, room) = (self.clone(), Arc::new(room.clone()));
            tokio::spawn(async move {
                let show = |n: Note| toasts.shown.lock().unwrap().push((n.title, n.body));
                watch_notes(&toasts.state, room, changed, show).await
            })
        }

        fn set_goal(&self, player: &str, status: i64) {
            let runner = self.state.runner.lock().unwrap();
            set_goal_status(runner.as_ref().unwrap(), player, Some(status));
        }

        fn take(&self) -> Vec<(String, String)> {
            std::mem::take(&mut self.shown.lock().unwrap())
        }
    }

    fn toast(title: &str, body: &str) -> (String, String) {
        (title.to_owned(), body.to_owned())
    }

    async fn secs(n: u64) {
        tokio::time::sleep(Duration::from_secs(n)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_next_run_of_a_room_sums_up_what_changed_since_the_last_one() {
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let other = Room {
            id: "r2".into(),
            ..room.clone()
        };
        // A room edit and a port refresh replace the runner the same way.
        let moved = Room {
            name: "Renamed".into(),
            server: "ws://127.0.0.1:2".into(),
            ..room.clone()
        };
        for way in ["app restart", "room switch and back", "room edit"] {
            let dir = temp_dir("last-seen");
            let mut toasts = Toasts::new(&dir);
            let mut watcher = toasts.start(&room, &[("P2", 20), ("P3", 20)], &["Cave"]);
            // Even when it runs for a short time.
            secs(5).await;
            assert_eq!(toasts.take(), [], "{way}: the first state");
            let changes = [
                toast(
                    "P1 · since last time",
                    "New hint: P1's Potion is at Lake in P5's world",
                ),
                toast("Goal reached · since last time", "P2"),
            ];
            for want in [&changes[..], &[]] {
                let mut next = &room;
                match way {
                    "app restart" => {
                        watcher.abort();
                        toasts = Toasts::new(&dir);
                    }
                    "room switch and back" => {
                        toasts.start(&other, &[("P2", 30), ("P3", 20)], &[]);
                        secs(5).await;
                        assert_eq!(toasts.take(), [], "nothing is known of the other room");
                    }
                    _ => next = &moved,
                }
                watcher = toasts.start(next, &[("P2", 30), ("P3", 20)], &["Cave", "Lake"]);
                secs(5).await;
                assert_eq!(toasts.take(), want, "{way}");
            }
            assert!(!dir.join("slots").exists(), "slot files are left alone");
        }
    }

    /// The narrowest case: the next runner is installed after the toast, but before its save.
    #[tokio::test(start_paused = true)]
    async fn a_runner_replaced_as_its_toast_shows_leaves_nothing_to_report_again() {
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let toasts = Toasts::new(&temp_dir("last-seen-replaced"));
        toasts.start(&room, &[("P2", 20), ("P3", 20)], &[]).abort();
        let changed = (toasts.state.runner.lock().unwrap().as_ref().unwrap()).subscribe();
        let next = Mutex::new(None);
        let show = |n: Note| {
            toasts.shown.lock().unwrap().push((n.title, n.body));
            // P3 reaches its goal too, before the old runner is gone: it is the next one's news.
            toasts.set_goal("P3", 30);
            *next.lock().unwrap() = Some(toasts.start(&room, &[("P2", 30), ("P3", 30)], &[]));
        };
        let change = async {
            secs(5).await;
            toasts.set_goal("P2", 30);
        };
        tokio::join!(
            watch_notes(&toasts.state, room.clone().into(), changed, show),
            change
        );
        secs(60).await;
        assert_eq!(
            toasts.take(),
            [
                toast("Goal reached", "P2"),
                toast("Goal reached · since last time", "P3"),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn silent_changes_are_saved_every_30_s_at_most_and_only_if_there_are_any() {
        let dir = temp_dir("last-seen-rate");
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let file = dir.join("last_seen/r1.json");
        let toasts = Toasts::new(&dir);
        toasts.start(&room, &[], &[]);
        secs(5).await;
        let mut saved = vec![std::fs::read_to_string(&file).unwrap()];
        // Another status every second, so that no two saves are the same.
        for status in 1000..1300 {
            toasts.set_goal("P2", status);
            secs(1).await;
            let text = std::fs::read_to_string(&file).unwrap();
            if saved.last() != Some(&text) {
                saved.push(text);
            }
        }
        assert!((10..=11).contains(&saved.len()), "{}", saved.len());
        secs(31).await;
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("1299"), "the last one is saved too: {text}");

        // Woken, but nothing changed.
        std::fs::remove_file(&file).unwrap();
        for _ in 0..100 {
            toasts.set_goal("P2", 1299);
            secs(1).await;
        }
        assert!(!file.exists());
        assert_eq!(toasts.take(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_disk_stops_no_toast_and_is_tried_again() {
        let dir = temp_dir("last-seen-failing");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("last_seen"), "in the way of the folder").unwrap();
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 20), ("P3", 20)], &[]);
        for player in ["P2", "P3"] {
            secs(10).await;
            toasts.set_goal(player, 30);
        }
        secs(5).await;
        let reached = |player| toast("Goal reached", player);
        assert_eq!(toasts.take(), [reached("P2"), reached("P3")]);

        std::fs::remove_file(dir.join("last_seen")).unwrap();
        // Wakes the watcher, with nothing new to save.
        toasts.set_goal("P3", 30);
        secs(31).await;
        assert!(dir.join("last_seen/r1.json").exists(), "tried again");
        let mut toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 30), ("P3", 30)], &[]);
        secs(5).await;
        assert_eq!(toasts.take(), []);

        // A file that can't be used is a silent start.
        std::fs::write(dir.join("last_seen/r1.json"), "{").unwrap();
        toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 20), ("P3", 30)], &["Cave"]);
        secs(5).await;
        toasts.start(&room, &[("P2", 30), ("P3", 30)], &["Cave"]);
        secs(5).await;
        assert_eq!(
            toasts.take(),
            [toast("Goal reached · since last time", "P2")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_state_too_large_to_save_makes_the_next_run_start_silently() {
        let dir = temp_dir("last-seen-large");
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let file = dir.join("last_seen/r1.json");
        let toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 20)], &[]);
        secs(5).await;
        assert!(file.exists());
        let set_hints = |hints: &[&str]| {
            let runner = toasts.state.runner.lock().unwrap();
            set_hints(runner.as_ref().unwrap(), "P1", hints);
        };
        let large = "x".repeat(5 * 1024 * 1024);
        set_hints(&[&large]);
        secs(5).await;
        assert_eq!(toasts.take().len(), 1);
        assert!(!file.exists(), "it would report that hint again");
        let next = Toasts::new(&dir);
        next.start(&room, &[("P2", 20)], &[&large]);
        secs(5).await;
        assert_eq!(next.take(), []);

        // Back to what was saved before.
        set_hints(&[]);
        secs(31).await;
        assert!(file.exists(), "saved again");
    }

    #[tokio::test(start_paused = true)]
    async fn what_a_type_silenced_is_not_reported_by_the_next_run() {
        let dir = temp_dir("last-seen-types");
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 20)], &[]);
        secs(60).await;
        set_types(&toasts.state, NO_GOALS).unwrap();
        secs(1).await;
        toasts.set_goal("P2", 30);
        secs(1).await;
        set_types(&toasts.state, NotifyTypes::default()).unwrap();
        secs(1).await;
        // The app closes before a save that can wait.
        let toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 30)], &[]);
        secs(60).await;
        assert_eq!(toasts.take(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_deleted_rooms_file_does_not_come_back() {
        let dir = temp_dir("last-seen-delete");
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let other = Room {
            id: "r2".into(),
            ..room.clone()
        };
        let files = [&room, &other].map(|r| dir.join(format!("last_seen/{}.json", r.id)));
        let toasts = Toasts::new(&dir);
        toasts.start(&other, &[("P2", 20)], &[]);
        secs(5).await;
        toasts.set_goal("P2", 12345);
        secs(1).await;
        toasts.start(&room, &[("P2", 20)], &[]);
        secs(5).await;
        let text = std::fs::read_to_string(&files[1]).unwrap();
        assert!(text.contains("12345"), "saved as its runner ends: {text}");
        assert_eq!(files.each_ref().map(|f| f.exists()), [true, true]);

        // Not the active one.
        forget_room(&toasts.state, &other.id).await;
        assert_eq!(files.each_ref().map(|f| f.exists()), [true, false]);

        // The active one, with a change its watcher still has to save.
        toasts.set_goal("P2", 10);
        tokio::time::sleep(Duration::from_millis(10)).await;
        drop(toasts.state.runner.lock().unwrap().take());
        forget_room(&toasts.state, &room.id).await;
        secs(60).await;
        assert_eq!(files.each_ref().map(|f| f.exists()), [false, false]);
        forget_room(&toasts.state, &room.id).await;
    }

    #[tokio::test]
    async fn deleting_a_room_ends_its_runner_and_removes_what_it_reported() {
        use crate::room::tests::wait_until;
        let dir = temp_dir("delete-room");
        let active = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let other = Room {
            id: "r2".into(),
            ..active.clone()
        };
        let saved = RoomsFile {
            active: Some(active.id.clone()),
            rooms: vec![active.clone(), other.clone()],
            ..Default::default()
        };
        rooms::save(&rooms_path(&dir), &saved).unwrap();
        last_seen::save(&dir, &other, &RoomBaseline::default()).unwrap();
        let files = [&active, &other].map(|r| dir.join(format!("last_seen/{}.json", r.id)));
        let exist = || files.each_ref().map(|f| f.exists());
        let toasts = Toasts::new(&dir);
        let watcher = toasts.start(&active, &[("P2", 20)], &[]);
        wait_until("the active room's file", || exist() == [true, true]).await;
        // Its own thread, as the runner's watcher needs this one. A deadlock fails the test.
        let delete = async |id: &'static str| {
            let state = toasts.state.clone();
            let deleting = std::thread::spawn(move || delete_now(&state, id));
            wait_until("the room is deleted", || deleting.is_finished()).await;
            let res = deleting.join().unwrap().unwrap();
            assert!(!res.keyring_unavailable);
        };
        let left = || rooms_state(&rooms::load(&rooms_path(&dir)));

        delete("r2").await;
        assert_eq!(exist(), [true, false]);
        assert_eq!(left().active.as_deref(), Some("r1"));
        assert!(toasts.state.runner.lock().unwrap().is_some());

        // With a change its watcher still has to save.
        toasts.set_goal("P2", 10);
        delete("r1").await;
        assert_eq!(exist(), [false, false]);
        assert_eq!((left().active, left().rooms.len()), (None, 0));
        assert!(toasts.state.runner.lock().unwrap().is_none());
        wait_until("its watcher ends", || watcher.is_finished()).await;
        assert_eq!(exist(), [false, false], "it does not come back");
    }

    #[test]
    fn a_failed_types_write_changes_neither_the_file_nor_the_state() {
        let dir = temp_dir("types-failed");
        let state = app_state(&dir);
        set_types(&state, NO_GOALS).unwrap();
        assert_eq!(
            *app_state(&dir).notify_types.borrow(),
            NO_GOALS,
            "restarted"
        );

        std::fs::rename(dir.join("settings.json"), dir.join("kept")).unwrap();
        std::fs::create_dir(dir.join("settings.json")).unwrap(); // so that no file can replace it
        assert_eq!(
            set_types(&state, NotifyTypes::default()),
            Err("could not save the notification settings".to_owned())
        );
        assert_eq!(*state.notify_types.borrow(), NO_GOALS);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 2, "no temp file is left: {names:?}");
    }

    #[test]
    fn concurrent_type_changes_leave_the_file_and_the_state_equal() {
        let dir = temp_dir("types-concurrent");
        let state = app_state(&dir);
        for _ in 0..20 {
            std::thread::scope(|s| {
                for types in [NO_GOALS, NotifyTypes::default()] {
                    let state = &state;
                    s.spawn(move || set_types(state, types).unwrap());
                }
            });
            assert_eq!(*state.notify_types.borrow(), settings::load(&dir));
        }
    }

    #[test]
    fn set_locale_takes_only_en_and_fr() {
        let parse = |s: &str| serde_json::from_value::<Locale>(s.into()).ok();
        assert_eq!(parse("en"), Some(Locale::En));
        assert_eq!(parse("fr"), Some(Locale::Fr));
        for bad in ["", "de", "En", "fr-FR"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn chat_event_carries_its_runner() {
        let lines = [ChatEntry {
            id: 4,
            time: 9,
            line: crate::ap::print::ChatLine {
                kind: "Chat".into(),
                parts: vec![],
                item_send: None,
            },
        }];
        let v = serde_json::to_value(ChatEvent {
            runner: 2,
            lines: &lines,
        })
        .unwrap();
        assert_eq!(v["runner"], 2);
        assert_eq!(v["lines"][0]["id"], 4);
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

    fn edit(password: PasswordChange) -> UpdateRoomInput {
        UpdateRoomInput {
            name: "Edited".into(),
            server: "otherhost:1".into(),
            password,
            known_slot: "Alice".into(),
            seed_name: "SEED".into(),
            my_slots: vec!["Alice".into()],
            slots: vec![ProbeSlot {
                slot: 1,
                name: "Alice".into(),
                game: "G".into(),
            }],
            web_tracker: None,
            team: 2,
        }
    }

    /// Records each keyring call with the room's name in `rooms.json` at that moment.
    struct Spy {
        inner: MemoryStore,
        path: PathBuf,
        log: Mutex<Vec<String>>,
    }

    impl Spy {
        fn record(&self, op: &str) {
            let on_disk = rooms::load(&self.path);
            let name = on_disk
                .rooms
                .first()
                .map_or("-", |r| r.name.as_str())
                .to_owned();
            self.log.lock().unwrap().push(format!("{op}:{name}"));
        }
    }

    impl SecretStore for Spy {
        fn set(&self, room: &str, pw: &str) -> Result<(), crate::secrets::SecretError> {
            self.record("set");
            self.inner.set(room, pw)
        }
        fn get(&self, room: &str) -> Result<Option<String>, crate::secrets::SecretError> {
            self.record("get");
            self.inner.get(room)
        }
        fn delete(&self, room: &str) -> Result<(), crate::secrets::SecretError> {
            self.record("delete");
            self.inner.delete(room)
        }
    }

    /// `Keep` must never reach the keyring.
    struct Untouchable;

    impl SecretStore for Untouchable {
        fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretError> {
            panic!("keyring touched")
        }
        fn get(&self, _: &str) -> Result<Option<String>, crate::secrets::SecretError> {
            panic!("keyring touched")
        }
        fn delete(&self, _: &str) -> Result<(), crate::secrets::SecretError> {
            panic!("keyring touched")
        }
    }

    #[test]
    fn get_room_has_everything_but_the_password() {
        let mut file = two_rooms();
        file.rooms[0].team = 3;
        let json = serde_json::to_value(room_edit(&file, "a").unwrap()).unwrap();
        assert!(json.get("password").is_none(), "{json}");
        assert_eq!(json["has_password"], true);
        assert_eq!(json["known_slot"], "Alice");
        assert_eq!(json["team"], 3);
        assert!(room_edit(&file, "zzz").is_err());
    }

    #[test]
    fn update_set_writes_the_keyring_before_rooms_json() {
        let dir = temp_dir("edit-set");
        let path = rooms_path(&dir);
        let mut file = two_rooms();
        rooms::save(&path, &file).unwrap();
        let spy = Spy {
            inner: MemoryStore::default(),
            path: path.clone(),
            log: Mutex::default(),
        };
        spy.inner.set("a", "old-pw").unwrap();
        let pw = "s3ntinel-hunter2-pw";

        let res = edit_room(
            &dir,
            &mut file,
            &spy,
            "a",
            edit(PasswordChange::Set(pw.into())),
        );

        assert_eq!(
            res,
            Ok(DeleteResult {
                keyring_unavailable: false
            })
        );
        // Both keyring calls happen while rooms.json still holds the old room.
        assert_eq!(*spy.log.lock().unwrap(), ["get:Room a", "set:Room a"]);
        assert_eq!(spy.inner.get("a").unwrap().as_deref(), Some(pw));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(pw), "{text}");
        let on_disk = rooms::load(&path);
        assert_eq!(on_disk, file);
        let saved = &on_disk.rooms[0];
        assert_eq!(
            (saved.name.as_str(), saved.server.as_str()),
            ("Edited", "otherhost:1")
        );
        assert_eq!((saved.has_password, saved.team), (true, 2));
        assert_eq!(on_disk.active.as_deref(), Some("a"));
    }

    #[test]
    fn update_set_with_failed_rooms_json_restores_the_old_secret() {
        let dir = temp_dir("edit-set-blocked");
        std::fs::create_dir_all(rooms_path(&dir)).unwrap(); // rooms.json is a directory
        let secrets = MemoryStore::default();
        secrets.set("a", "old-pw").unwrap();
        let mut file = two_rooms();
        let res = edit_room(
            &dir,
            &mut file,
            &secrets,
            "a",
            edit(PasswordChange::Set("new".into())),
        );
        assert!(matches!(res, Err(SaveError::Other(_))));
        assert_eq!(file, two_rooms());
        assert_eq!(secrets.get("a").unwrap().as_deref(), Some("old-pw"));

        // No old secret (room b had no password): the new entry is deleted again.
        let res = edit_room(
            &dir,
            &mut file,
            &secrets,
            "b",
            edit(PasswordChange::Set("new".into())),
        );
        assert!(matches!(res, Err(SaveError::Other(_))));
        assert_eq!(secrets.get("b").unwrap(), None);
        assert_eq!(file, two_rooms());
    }

    #[test]
    fn update_set_with_unavailable_keyring_changes_nothing() {
        let dir = temp_dir("edit-set-nokeyring");
        let mut secrets = MemoryStore::default();
        secrets.unavailable = true;
        let mut file = two_rooms();
        let res = edit_room(
            &dir,
            &mut file,
            &secrets,
            "a",
            edit(PasswordChange::Set("new".into())),
        );
        assert_eq!(res, Err(SaveError::SecretStoreUnavailable));
        assert_eq!(file, two_rooms());
        assert!(!rooms_path(&dir).exists());
    }

    #[test]
    fn update_clear_removes_the_entry_after_rooms_json() {
        let dir = temp_dir("edit-clear");
        let path = rooms_path(&dir);
        let mut file = two_rooms();
        rooms::save(&path, &file).unwrap();
        let spy = Spy {
            inner: MemoryStore::default(),
            path: path.clone(),
            log: Mutex::default(),
        };
        spy.inner.set("a", "old-pw").unwrap();

        let res = edit_room(&dir, &mut file, &spy, "a", edit(PasswordChange::Clear)).unwrap();

        assert!(!res.keyring_unavailable);
        assert_eq!(*spy.log.lock().unwrap(), ["delete:Edited"]);
        assert_eq!(spy.inner.get("a").unwrap(), None);
        assert!(!rooms::load(&path).rooms[0].has_password);
    }

    #[test]
    fn update_clear_with_unavailable_keyring_still_saves_and_warns() {
        let dir = temp_dir("edit-clear-nokeyring");
        let mut secrets = MemoryStore::default();
        secrets.unavailable = true;
        let mut file = two_rooms();
        let res = edit_room(&dir, &mut file, &secrets, "a", edit(PasswordChange::Clear)).unwrap();
        assert!(res.keyring_unavailable);
        assert!(!rooms::load(&rooms_path(&dir)).rooms[0].has_password);
        assert!(!file.rooms[0].has_password);

        // A passwordless room has no entry to lose: no warning.
        let res = edit_room(&dir, &mut file, &secrets, "b", edit(PasswordChange::Clear)).unwrap();
        assert!(!res.keyring_unavailable);
    }

    #[test]
    fn update_keep_never_touches_the_keyring() {
        let dir = temp_dir("edit-keep");
        let mut file = two_rooms();
        for id in ["a", "b"] {
            edit_room(
                &dir,
                &mut file,
                &Untouchable,
                id,
                edit(PasswordChange::Keep),
            )
            .unwrap();
        }
        let on_disk = rooms::load(&rooms_path(&dir));
        assert_eq!(on_disk, file);
        assert_eq!(
            on_disk
                .rooms
                .iter()
                .map(|r| r.has_password)
                .collect::<Vec<_>>(),
            [true, false]
        );
        assert!(on_disk.rooms.iter().all(|r| r.name == "Edited"));
    }

    #[test]
    fn update_rejections_leave_the_file_unchanged() {
        let dir = temp_dir("edit-reject");
        let path = rooms_path(&dir);
        let mut file = two_rooms();
        rooms::save(&path, &file).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let mut seed = edit(PasswordChange::Keep);
        seed.seed_name = "OTHER".into();
        let mut empty = edit(PasswordChange::Keep);
        empty.my_slots.clear();
        let mut stranger = edit(PasswordChange::Keep);
        stranger.my_slots = vec!["Mallory".into()];
        let cases = [
            ("a", seed, Some(SaveError::SeedChanged)),
            ("a", empty, None),
            ("a", stranger, None),
            ("a", edit(PasswordChange::Set(String::new())), None),
            ("zzz", edit(PasswordChange::Keep), None),
        ];
        for (id, input, want) in cases {
            let err = edit_room(&dir, &mut file, &Untouchable, id, input).unwrap_err();
            match want {
                Some(want) => assert_eq!(err, want),
                None => assert!(matches!(err, SaveError::Other(_)), "{err:?}"),
            }
            assert_eq!(file, two_rooms());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        }
    }

    #[test]
    fn update_keeps_active_and_the_active_room_restarts_with_the_edit() {
        let dir = temp_dir("edit-active");
        let secrets = MemoryStore::default();
        let cache = temp_dir("edit-active-cache");
        // Inactive room b: editing it leaves a active (update_room only restarts the active room).
        let mut file = two_rooms();
        edit_room(&dir, &mut file, &secrets, "b", edit(PasswordChange::Keep)).unwrap();
        assert_eq!(file.active.as_deref(), Some("a"));
        file.active = None;
        edit_room(&dir, &mut file, &secrets, "b", edit(PasswordChange::Keep)).unwrap();
        assert_eq!(rooms::load(&rooms_path(&dir)).active, None);

        // Active room a: the restart (`start_room` → `activate`) sees the new server and password.
        let mut file = two_rooms();
        edit_room(
            &dir,
            &mut file,
            &secrets,
            "a",
            edit(PasswordChange::Set("new".into())),
        )
        .unwrap();
        let mut got = None;
        activate(&dir, &mut file, &secrets, "a", |room, pw| {
            got = Some((room.server.clone(), pw.to_owned()));
            // Without slots nothing is spawned or dialled.
            let idle = Room {
                my_slots: vec![],
                slots: vec![],
                ..room.clone()
            };
            RoomRunner::start(&idle, pw, &cache, Default::default())
        })
        .unwrap()
        .unwrap();
        assert_eq!(got, Some(("otherhost:1".into(), "new".into())));
    }

    #[tokio::test]
    async fn slot_detail_carries_the_saved_choice_and_pack_dirs() {
        use crate::room::SlotChoice;
        use crate::room::tests::{cache_dir, mock, room};
        let dir = temp_dir("slot-detail");
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let room = room(&addr, &["P1"]);
        let choice = PackChoice::Pack {
            uid: "u".into(),
            variant: "v".into(),
        };
        slots::save(&dir, &room.seed_name, "P1", &choice).unwrap();
        let runner = RoomRunner::start(&room, "", &cache_dir("app-detail"), Default::default());
        let dirs = [PathBuf::from("/packs")];
        let d = slot_detail(&dir, Some(&runner), "P1", &dirs).unwrap();
        assert_eq!(
            (d.choice, d.pack_dirs),
            (
                SlotChoice::Pack {
                    uid: "u".into(),
                    variant: "v".into()
                },
                vec!["/packs".to_owned()]
            )
        );
        assert_eq!(slot_detail(&dir, Some(&runner), "P2", &dirs), None);
        assert_eq!(slot_detail(&dir, None, "P1", &dirs), None);
    }

    const ROOM_STATUS: &str = "/api/room_status/FakeRoom";

    fn room_status(port: u16) -> String {
        format!(r#"{{"tracker": "FakeTracker", "last_port": {port}}}"#)
    }

    /// Hosted room "a" on `server` whose room page is `base`/room/FakeRoom, saved and active.
    fn hosted_file(dir: &Path, server: &str, base: &str) -> RoomsFile {
        let mut room = crate::room::tests::hosted(server, base, &["P1", "P3"]);
        room.id = "a".into();
        room.web_tracker.as_mut().unwrap().room_id = Some("FakeRoom".into());
        let file = RoomsFile {
            active: Some("a".into()),
            rooms: vec![room],
            ..Default::default()
        };
        rooms::save(&rooms_path(dir), &file).unwrap();
        file
    }

    #[tokio::test]
    async fn stuck_slots_refresh_the_port_once_and_reconnect_there() {
        use crate::ap::slot::ConnState;
        use crate::room::PollEvery;
        use crate::room::tests::{cache_dir, mock, wait_until};
        let dir = temp_dir("port-refresh");
        let dead = crate::webtracker::tests::closed_port().await.port();
        let (live, stats) = mock(Duration::ZERO, |_| None).await;
        let live = live.trim_start_matches("ws://").to_owned();
        let live_port = live.rsplit(':').next().unwrap().parse().unwrap();
        let http =
            crate::webtracker::tests::mock(&[(ROOM_STATUS, &room_status(live_port))], false).await;
        let file = hosted_file(&dir, &format!("127.0.0.1:{dead}"), &http.base);
        let start = |room: &Room, pw: &str| {
            let every = PollEvery {
                ok: Duration::from_secs(60),
                err: Duration::from_secs(60),
            };
            RoomRunner::start_with(
                room,
                pw,
                &cache_dir("port"),
                Default::default(),
                every,
                |_| Duration::from_millis(40),
            )
        };
        let runner = start(&file.rooms[0], "");
        assert!(!runner.stuck(), "connecting is not stuck");
        let rooms = Mutex::new(file);
        // Activation was just checked: the next lookup waits for the gap, then for stuck slots.
        let checked = Mutex::new(HashMap::from([("a".to_owned(), Instant::now())]));
        let gap = Duration::from_millis(300);
        let lookups = std::sync::atomic::AtomicUsize::new(0);
        let watch = watch_port(
            runner.subscribe(),
            || runner.stuck(),
            || {
                lookups.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                refresh_port(&dir, &rooms, &checked, "a", gap, runner.server())
            },
        );
        let server = tokio::time::timeout(Duration::from_secs(10), watch)
            .await
            .expect("the watch gives a server");
        assert!(runner.stuck(), "every slot failed 3 times");
        let o = runner.snapshot();
        for r in o.slots.iter().filter(|r| r.mine) {
            assert!(
                matches!(
                    r.state,
                    ConnState::Reconnecting { .. } | ConnState::Connecting
                ),
                "{r:?}"
            );
        }
        assert!(lookups.into_inner() > 1, "activation, then stuck pings");
        assert_eq!(server.as_deref(), Some(live.as_str()));
        assert_eq!(
            http.seen().iter().filter(|p| *p == ROOM_STATUS).count(),
            1,
            "one room_status read"
        );
        let mut file = rooms.into_inner().unwrap();
        assert_eq!(file.rooms[0].server, live);
        assert_eq!(rooms::load(&rooms_path(&dir)), file);

        // The glue's restart: `start_room` → `activate`, then the notice.
        drop(runner);
        let runner = activate(&dir, &mut file, &MemoryStore::default(), "a", start)
            .unwrap()
            .unwrap();
        runner.set_notice(RoomNotice::PortChanged {
            server: live.clone(),
        });
        wait_until("yours reconnect on the new port", || {
            runner
                .snapshot()
                .slots
                .iter()
                .filter(|r| r.mine)
                .all(|r| r.state == ConnState::Connected)
        })
        .await;
        let mut connects = stats.lock().unwrap().connects.clone();
        connects.sort();
        assert_eq!(connects, [("P1".to_owned(), 7), ("P3".to_owned(), 7)]);
        assert_eq!(
            runner.snapshot().notice,
            Some(RoomNotice::PortChanged { server: live })
        );
    }

    #[tokio::test]
    async fn port_refresh_needs_a_room_id_waits_its_gap_and_keeps_failures_out() {
        let dir = temp_dir("port-rules");
        let http = crate::webtracker::tests::mock(&[], false).await;
        let checked = Mutex::default();
        let gap = Duration::from_secs(60);

        // A /tracker/ link (no room_id), or no tracker at all: never looked up.
        let mut file = hosted_file(&dir, "127.0.0.1:1", &http.base);
        file.rooms[0].web_tracker.as_mut().unwrap().room_id = None;
        let rooms = Mutex::new(file);
        assert_eq!(
            refresh_port(&dir, &rooms, &checked, "a", gap, "127.0.0.1:1").await,
            None
        );
        rooms.lock().unwrap().rooms[0].web_tracker = None;
        assert_eq!(
            refresh_port(&dir, &rooms, &checked, "a", gap, "127.0.0.1:1").await,
            None
        );
        assert!(http.seen().is_empty());

        // A failed lookup (404) changes nothing, on disk or in memory.
        let file = hosted_file(&dir, "127.0.0.1:1", &http.base);
        let before = std::fs::read_to_string(rooms_path(&dir)).unwrap();
        let rooms = Mutex::new(file.clone());
        assert_eq!(
            refresh_port(&dir, &rooms, &checked, "a", gap, "127.0.0.1:1").await,
            None
        );
        assert_eq!(http.seen(), [ROOM_STATUS]);
        assert_eq!(std::fs::read_to_string(rooms_path(&dir)).unwrap(), before);
        assert_eq!(*rooms.lock().unwrap(), file);

        // Within the gap: no lookup, even with a new port on the page.
        http.route(ROOM_STATUS, Some(&room_status(2)));
        assert_eq!(
            refresh_port(&dir, &rooms, &checked, "a", gap, "127.0.0.1:1").await,
            None
        );
        assert_eq!(http.seen().len(), 1);

        // After it: saved.
        checked.lock().unwrap().clear();
        let got = refresh_port(&dir, &rooms, &checked, "a", gap, "127.0.0.1:1").await;
        assert_eq!(got.as_deref(), Some("127.0.0.1:2"));
        assert_eq!(rooms.lock().unwrap().rooms[0].server, "127.0.0.1:2");
        assert_eq!(rooms::load(&rooms_path(&dir)), *rooms.lock().unwrap());

        // Saved already, but the runner is still on the old port: restart without a write.
        checked.lock().unwrap().clear();
        let before = std::fs::read_to_string(rooms_path(&dir)).unwrap();
        let got = refresh_port(&dir, &rooms, &checked, "a", gap, "127.0.0.1:1").await;
        assert_eq!(got.as_deref(), Some("127.0.0.1:2"));
        assert_eq!(std::fs::read_to_string(rooms_path(&dir)).unwrap(), before);

        // The runner's own port: nothing to do.
        checked.lock().unwrap().clear();
        let got = refresh_port(&dir, &rooms, &checked, "a", gap, "127.0.0.1:2").await;
        assert_eq!(got, None);
        assert_eq!(http.seen().len(), 4);
        assert_eq!(std::fs::read_to_string(rooms_path(&dir)).unwrap(), before);
    }

    #[test]
    fn port_action_compares_the_page_with_the_running_server() {
        assert_eq!(port_action("h:2", "h:2", "h:1"), PortAction::Keep);
        assert_eq!(port_action("h:2", "h:1", "h:2"), PortAction::Restart);
        assert_eq!(port_action("h:2", "h:1", "h:1"), PortAction::SaveAndRestart);
    }

    #[tokio::test]
    async fn watch_port_checks_on_start_then_only_when_stuck() {
        let (tx, rx) = watch::channel(());
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let stuck = std::sync::atomic::AtomicBool::new(false);
        // `stuck()` runs once per ping the watch takes: the driver waits for it before the next.
        let (ack, mut acked) = tokio::sync::mpsc::unbounded_channel();
        let watch = watch_port(
            rx,
            || {
                ack.send(()).unwrap();
                stuck.load(std::sync::atomic::Ordering::Relaxed)
            },
            || {
                let n = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                async move { (n == 2).then(|| "h:2".to_owned()) }
            },
        );
        let driver = async {
            for s in [false, false, true, false, true] {
                stuck.store(s, std::sync::atomic::Ordering::Relaxed);
                tx.send_replace(());
                acked.recv().await.unwrap();
            }
        };
        let (server, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(watch, driver)
        })
        .await
        .expect("every ping is taken");
        // Start, then the two stuck pings; the second gives a server.
        assert_eq!(server.as_deref(), Some("h:2"));
        assert_eq!(calls.into_inner(), 3);
        // A closed channel (runner gone) ends the watch.
        let (tx, rx) = watch::channel(());
        drop(tx);
        let gone = tokio::time::timeout(
            Duration::from_secs(10),
            watch_port(rx, || true, || async { None }),
        );
        assert_eq!(gone.await.unwrap(), None);
    }

    #[test]
    fn probe_uses_the_saved_password_only_for_password_rooms() {
        let secrets = MemoryStore::default();
        secrets.set("a", "pw-a").unwrap();
        secrets.set("b", "stale").unwrap(); // b has no password: a stale entry is ignored
        let file = two_rooms();
        let host = "localhost:38281";
        assert_eq!(saved_password(&file, &secrets, "a", host), "pw-a");
        assert_eq!(saved_password(&file, &secrets, "b", host), "");
        assert_eq!(saved_password(&file, &secrets, "zzz", host), "");
        let mut secrets = secrets;
        secrets.unavailable = true;
        assert_eq!(saved_password(&file, &secrets, "a", host), "");
    }

    #[test]
    fn probe_uses_the_saved_password_only_on_the_saved_host() {
        let secrets = MemoryStore::default();
        secrets.set("a", "pw-a").unwrap();
        let file = two_rooms(); // "a" is on localhost:38281
        for same in ["localhost:1", "wss://LocalHost:38281", "ws://localhost"] {
            assert_eq!(saved_password(&file, &secrets, "a", same), "pw-a", "{same}");
        }
        for other in [
            "evil.test:38281",
            "wss://evil.test",
            "localhost.evil.test:38281",
            "",
        ] {
            assert_eq!(saved_password(&file, &secrets, "a", other), "", "{other}");
        }
        assert_eq!(server_host("[::1]:38281"), server_host("ws://[::1]"));
    }

    #[test]
    fn save_and_update_refuse_a_web_tracker_base_that_is_not_an_origin() {
        let dir = temp_dir("save-badbase");
        let secrets = MemoryStore::default();
        let mut file = two_rooms();
        let wt = |base: &str| WebTracker {
            base: base.into(),
            room_id: None,
            tracker_id: "T".into(),
        };
        let mut i = input(Some("pw"));
        i.web_tracker = Some(wt("https://h.test/evil"));
        let res = add_room(&dir, &mut file, &secrets, i, "new".into());
        assert!(matches!(res, Err(SaveError::Other(_))));
        assert_eq!(secrets.get("new").unwrap(), None);

        let mut i = input(None);
        i.web_tracker = Some(wt("https://H.test/"));
        add_room(&dir, &mut file, &secrets, i, "new".into()).unwrap();
        let saved = file.rooms.last().unwrap();
        assert_eq!(saved.web_tracker.as_ref().unwrap().base, "https://h.test");

        let mut e = edit(PasswordChange::Keep);
        e.web_tracker = Some(wt("http://h.test"));
        let before = file.clone();
        let res = edit_room(&dir, &mut file, &secrets, "a", e);
        assert!(matches!(res, Err(SaveError::Other(_))));
        assert_eq!(file, before);
    }

    #[test]
    fn update_input_parses_password_changes() {
        let parse = |pw: serde_json::Value| {
            serde_json::from_value::<UpdateRoomInput>(serde_json::json!({
                "name": "n", "server": "h:1", "password": pw, "known_slot": "A",
                "seed_name": "s", "my_slots": ["A"], "slots": []
            }))
            .unwrap()
            .password
        };
        assert!(matches!(
            parse(serde_json::json!({"kind": "Keep"})),
            PasswordChange::Keep
        ));
        assert!(matches!(
            parse(serde_json::json!({"kind": "Clear"})),
            PasswordChange::Clear
        ));
        assert!(
            matches!(parse(serde_json::json!({"kind": "Set", "detail": "x"})), PasswordChange::Set(p) if p == "x")
        );
        assert_eq!(
            serde_json::to_string(&SaveError::SeedChanged).unwrap(),
            r#"{"kind":"SeedChanged"}"#
        );
    }

    #[test]
    fn activate_with_a_failed_write_starts_nothing() {
        let dir = temp_dir("activate-blocked");
        std::fs::create_dir_all(rooms_path(&dir)).unwrap(); // rooms.json is a directory
        let mut file = two_rooms();
        let res = activate(&dir, &mut file, &MemoryStore::default(), "b", no_runner);
        assert!(res.is_err());
        assert_eq!(file, two_rooms());
    }

    #[test]
    fn connect_starts_a_saved_room_without_writing() {
        let dir = temp_dir("connect-nowrite");
        let cache = temp_dir("connect-nowrite-cache");
        let secrets = MemoryStore::default();
        let mut file = RoomsFile::default();
        let mut i = input(None);
        i.slots.clear(); // nothing to dial
        add_room(&dir, &mut file, &secrets, i, "new".into()).unwrap();
        std::fs::remove_file(rooms_path(&dir)).unwrap();
        std::fs::create_dir_all(rooms_path(&dir)).unwrap(); // any write would now fail
        let runner = connect(&file, &secrets, "new", |room, pw| {
            RoomRunner::start(room, pw, &cache, Default::default())
        })
        .unwrap();
        assert!(runner.is_some());
        assert!(connect(&file, &secrets, "zzz", no_runner).is_err());
    }

    /// `MemoryStore` whose `fail_on`-th `set` (1-based) fails.
    struct FailOn {
        inner: MemoryStore,
        fail_on: usize,
        sets: Mutex<usize>,
    }

    impl FailOn {
        fn new(fail_on: usize) -> Self {
            let inner = MemoryStore::default();
            inner.set("a", "old-pw").unwrap();
            FailOn {
                inner,
                fail_on,
                sets: Mutex::default(),
            }
        }
    }

    impl SecretStore for FailOn {
        fn set(&self, room: &str, pw: &str) -> Result<(), crate::secrets::SecretError> {
            let mut n = self.sets.lock().unwrap();
            *n += 1;
            if *n == self.fail_on {
                return Err(crate::secrets::SecretError::Unavailable("simulated".into()));
            }
            self.inner.set(room, pw)
        }
        fn get(&self, room: &str) -> Result<Option<String>, crate::secrets::SecretError> {
            self.inner.get(room)
        }
        fn delete(&self, room: &str) -> Result<(), crate::secrets::SecretError> {
            self.inner.delete(room)
        }
    }

    #[test]
    fn update_set_with_a_failed_keyring_write_changes_nothing() {
        let dir = temp_dir("edit-set-failon");
        let path = rooms_path(&dir);
        let mut file = two_rooms();
        rooms::save(&path, &file).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let secrets = FailOn::new(1);
        let pw = "s3ntinel-hunter2-pw";
        let res = edit_room(
            &dir,
            &mut file,
            &secrets,
            "a",
            edit(PasswordChange::Set(pw.into())),
        );
        assert_eq!(res, Err(SaveError::SecretStoreUnavailable));
        assert_eq!(file, two_rooms());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(secrets.inner.get("a").unwrap().as_deref(), Some("old-pw"));
    }

    #[test]
    fn update_set_reports_a_failed_restore() {
        let dir = temp_dir("edit-set-norestore");
        std::fs::create_dir_all(rooms_path(&dir)).unwrap(); // rooms.json is a directory
        let secrets = FailOn::new(2); // the new password is set, putting the old one back fails
        let mut file = two_rooms();
        let pw = "s3ntinel-hunter2-pw";
        let res = edit_room(
            &dir,
            &mut file,
            &secrets,
            "a",
            edit(PasswordChange::Set(pw.into())),
        );
        let Err(SaveError::Other(msg)) = res else {
            panic!("{res:?}")
        };
        assert!(
            msg.contains("keyring may now hold the new password"),
            "{msg}"
        );
        assert!(!msg.contains(pw));
        assert_eq!(file, two_rooms());
    }

    #[test]
    fn your_slots_get_the_pack_matched_or_chosen() {
        use crate::pack::tests::{minipack_entries, temp_zip};
        use crate::slots::{self, PackChoice};
        let packs_dir = temp_dir("packs");
        std::fs::create_dir_all(&packs_dir).unwrap();
        let zip = temp_zip("slot-packs", &minipack_entries("Minipack-v1"));
        std::fs::rename(&zip, packs_dir.join("minipack.zip")).unwrap();
        let catalog = crate::pack::catalog::scan(std::slice::from_ref(&packs_dir));
        let config = temp_dir("slot-packs");
        let slot = |n: i64, name: &str, game: &str| ProbeSlot {
            slot: n,
            name: name.into(),
            game: game.into(),
        };
        let r = Room {
            my_slots: vec!["Alice".into(), "Bob".into()],
            // "Pokemon Minipack" matches the pack's "Pokémon Minipack".
            slots: vec![
                slot(1, "Alice", "Pokemon Minipack"),
                slot(2, "Bob", "Other Game"),
                slot(3, "Carol", "Pokemon Minipack"),
            ],
            ..room("a", false)
        };
        let resolve = || -> Vec<(String, String)> {
            slot_packs(&config, &r, &catalog)
                .into_iter()
                .map(|(name, p)| (name, p.pack.variant))
                .collect()
        };
        let got = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };

        // Auto: your matching slot gets the default variant; Bob (no match) and Carol (not
        // yours) get none.
        assert_eq!(resolve(), got(&[("Alice", "standard")]));

        // A saved {uid, variant} overrides auto, even for a game that doesn't match.
        let alt = PackChoice::Pack {
            uid: "minipack".into(),
            variant: "alt".into(),
        };
        slots::save(&config, "SEED", "Alice", &alt).unwrap();
        slots::save(&config, "SEED", "Bob", &alt).unwrap();
        assert_eq!(resolve(), got(&[("Alice", "alt"), ("Bob", "alt")]));

        // `none` disables the pack; a missing pack or variant is no pack.
        slots::save(&config, "SEED", "Alice", &PackChoice::None).unwrap();
        let gone = PackChoice::Pack {
            uid: "gone".into(),
            variant: "alt".into(),
        };
        slots::save(&config, "SEED", "Bob", &gone).unwrap();
        assert_eq!(resolve(), got(&[]));
        let bad_variant = PackChoice::Pack {
            uid: "minipack".into(),
            variant: "nope".into(),
        };
        slots::save(&config, "SEED", "Bob", &bad_variant).unwrap();
        assert_eq!(resolve(), got(&[]));

        std::fs::remove_dir_all(&packs_dir).unwrap();
        std::fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn set_slot_pack_saves_your_choice_for_the_restart_and_the_next_launch() {
        use crate::pack::tests::{minipack_entries, temp_zip};
        let packs_dir = temp_dir("set-pack-packs");
        std::fs::create_dir_all(&packs_dir).unwrap();
        let zip = temp_zip("set-pack", &minipack_entries("Minipack-v1"));
        std::fs::rename(&zip, packs_dir.join("minipack.zip")).unwrap();
        let catalog = catalog::scan(std::slice::from_ref(&packs_dir));
        let config = temp_dir("set-pack");
        let file = RoomsFile {
            active: Some("a".into()),
            rooms: vec![Room {
                slots: vec![ProbeSlot {
                    slot: 1,
                    name: "Alice".into(),
                    game: "Pokemon Minipack".into(),
                }],
                ..room("a", false)
            }],
            ..Default::default()
        };
        // The restart resolves packs with `slot_packs`, which reads the saved file.
        let variant = || {
            slot_packs(&config, &file.rooms[0], &catalog)
                .remove("Alice")
                .map(|p| p.pack.variant)
        };
        assert_eq!(variant().as_deref(), Some("standard"));

        // Overrides saved before a pack switch survive it.
        let pins = slots::Overrides {
            sections: [("Loc/Sec".to_owned(), 1)].into(),
            ..Default::default()
        };
        slots::save_overrides(&config, "SEED", "Alice", "minipack", &pins).unwrap();

        let alt = SlotChoice::Pack {
            uid: "minipack".into(),
            variant: "alt".into(),
        };
        save_slot_pack(&config, &file, "Alice", &alt.clone().into()).unwrap();
        assert_eq!(variant().as_deref(), Some("alt"));
        // The runner gets them, and its saves land in the same file.
        let slot = slot_packs(&config, &file.rooms[0], &catalog)
            .remove("Alice")
            .unwrap();
        assert_eq!(slot.overrides, pins);
        (slot.save)(&slots::Overrides::default());
        assert!(slots::load_overrides(&config, "SEED", "Alice", "minipack").is_empty());
        slots::save_overrides(&config, "SEED", "Alice", "minipack", &pins).unwrap();
        // A relaunch reads the same file.
        assert_eq!(slots::load(&config, "SEED", "Alice"), alt.into());
        assert_eq!(
            slots::load_overrides(&config, "SEED", "Alice", "minipack"),
            pins
        );

        save_slot_pack(&config, &file, "Alice", &PackChoice::None).unwrap();
        assert_eq!(variant(), None);
        save_slot_pack(&config, &file, "Alice", &PackChoice::Auto).unwrap();
        assert_eq!(variant().as_deref(), Some("standard"));

        // Not your slot, or no active room: nothing is written.
        assert!(save_slot_pack(&config, &file, "Bob", &PackChoice::None).is_err());
        let inactive = RoomsFile {
            active: None,
            ..file.clone()
        };
        assert!(save_slot_pack(&config, &inactive, "Alice", &PackChoice::None).is_err());
        assert!(!slots::path(&config, "SEED", "Bob").exists());
        assert_eq!(slots::load(&config, "SEED", "Alice"), PackChoice::Auto);

        std::fs::remove_dir_all(&packs_dir).unwrap();
        std::fs::remove_dir_all(&config).unwrap();
    }

    /// The restart `set_slot_pack` runs (`run_room`: `connect`, then `spawn_runner`'s
    /// `slot_packs` + `RoomRunner::start`) gives a new runner on the new pack and variant.
    #[tokio::test]
    async fn set_slot_pack_restarts_the_active_room_on_the_chosen_variant() {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let catalog = catalog::scan(std::slice::from_ref(&fixtures));
        let config = temp_dir("restart-pack");
        let cache = temp_dir("restart-pack-cache");
        let file = RoomsFile {
            active: Some("a".into()),
            rooms: vec![Room {
                server: "127.0.0.1:1".into(),
                slots: vec![ProbeSlot {
                    slot: 1,
                    name: "Alice".into(),
                    game: "Pokémon Minipack".into(),
                }],
                ..room("a", false)
            }],
            ..Default::default()
        };
        let secrets = MemoryStore::default();
        let restart = || {
            connect(&file, &secrets, "a", |room, pw| {
                RoomRunner::start(room, pw, &cache, slot_packs(&config, room, &catalog))
            })
            .unwrap()
            .unwrap()
        };
        let variant = |r: &RoomRunner| {
            r.slot_detail("Alice", SlotChoice::Auto, vec![])
                .and_then(|d| d.pack)
                .map(|p| (p.uid, p.variant))
        };
        let before = restart();
        assert_eq!(
            variant(&before),
            Some(("minipack".into(), "standard".into()))
        );

        let alt = PackChoice::Pack {
            uid: "minipack".into(),
            variant: "alt".into(),
        };
        save_slot_pack(&config, &file, "Alice", &alt).unwrap();
        let after = restart();
        assert!(after.id() > before.id());
        assert_eq!(variant(&after), Some(("minipack".into(), "alt".into())));

        drop((before, after));
        let _ = std::fs::remove_dir_all(&config);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn list_packs_and_set_slot_pack_match_the_ipc_shapes() {
        use serde_json::json;
        let catalog =
            catalog::scan(&[PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")]);
        let mini = catalog.iter().find(|p| p.uid == "minipack").unwrap();
        // No `path`; `ap` variants only, as {uid, display_name}.
        assert_eq!(
            serde_json::to_value(mini).unwrap(),
            json!({"uid": "minipack", "name": "Minipack Tracker",
                "game_name": "Pokémon Minipack", "version": "0.1.0",
                "variants": [{"uid": "standard", "display_name": "Map Tracker"},
                    {"uid": "alt", "display_name": "Alt Tracker"}]})
        );
        for (value, want) in [
            (json!({"kind": "Auto"}), PackChoice::Auto),
            (json!({"kind": "None"}), PackChoice::None),
            (
                json!({"kind": "Pack", "detail": {"uid": "u", "variant": "v"}}),
                PackChoice::Pack {
                    uid: "u".into(),
                    variant: "v".into(),
                },
            ),
        ] {
            let got: SlotChoice = serde_json::from_value(value).unwrap();
            assert_eq!(PackChoice::from(got), want);
        }
        assert!(serde_json::from_value::<SlotChoice>(json!("auto")).is_err());
    }

    /// [`app_state`] with `room` active, on a runner started as `spawn_runner` does.
    fn running(dir: &Path, room: Room) -> AppState {
        let state = app_state(dir);
        let runner = start_runner(&state, &room, "", BTreeMap::new());
        *state.runner.lock().unwrap() = Some(runner);
        *state.rooms.lock().unwrap() = RoomsFile {
            active: Some(room.id.clone()),
            rooms: vec![room],
            ..Default::default()
        };
        state
    }

    /// Slot `name`'s mute and goal (name, picked) in the running room.
    fn live_prefs(state: &AppState, name: &str) -> (bool, Option<(String, bool)>) {
        let runner = state.runner.lock().unwrap();
        let d = slot_detail(&state.config_dir, runner.as_ref(), name, &[]).unwrap();
        (d.muted, d.goal.map(|g| (g.location, g.picked)))
    }

    /// Waits until slot `name` has its game's names.
    async fn names_loaded(state: &AppState, name: &str) {
        crate::room::tests::wait_until("the location names", || {
            let runner = state.runner.lock().unwrap();
            let names = runner.as_ref().unwrap().hint_names(name).unwrap();
            !names.locations.is_empty()
        })
        .await;
    }

    #[tokio::test]
    async fn slot_mute_and_goal_apply_live_and_at_the_next_start() {
        use crate::room::tests::{mock, room};
        let dir = temp_dir("prefs");
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let room = room(&addr, &["P1", "P2"]);
        let state = running(&dir, room.clone());
        names_loaded(&state, "P1").await;
        let runner_id = || state.runner.lock().unwrap().as_ref().unwrap().id();
        let id = runner_id();
        assert_eq!(live_prefs(&state, "P1"), (false, None));

        set_muted(&state, "P1", true).unwrap();
        set_goal(&state, "P1", Some("Cave")).unwrap();
        let both = (true, Some(("Cave".to_owned(), true)));
        assert_eq!(live_prefs(&state, "P1"), both);
        assert_eq!(live_prefs(&state, "P2"), (false, None));
        assert_eq!(runner_id(), id, "no restart");

        let next = running(&dir, room);
        assert!(live_prefs(&next, "P1").0, "before it connects");
        names_loaded(&next, "P1").await;
        assert_eq!(live_prefs(&next, "P1"), both);

        // Clearing one keeps the other.
        set_goal(&next, "P1", None).unwrap();
        assert_eq!(live_prefs(&next, "P1"), (true, None));
        set_muted(&next, "P1", false).unwrap();
        assert_eq!(live_prefs(&next, "P1"), (false, None));
        assert_eq!(slots::load_prefs(&dir, "1", "P1"), Default::default());
    }

    #[tokio::test]
    async fn slot_mute_and_goal_refusals_save_nothing() {
        use crate::room::tests::{mock, room};
        let dir = temp_dir("prefs-refused");
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let state = running(&dir, room(&addr, &["P1"]));
        names_loaded(&state, "P1").await;

        // Someone else's slot, and no slot at all.
        for name in ["P2", "Nobody"] {
            let unknown = Err(format!("unknown slot {name}"));
            assert_eq!(set_muted(&state, name, true), unknown);
            assert_eq!(set_goal(&state, name, Some("Cave")), unknown);
            assert_eq!(set_goal(&state, name, None), unknown);
        }
        // Only an exact location name of the slot's game: no item, no case folding, no id.
        for location in ["cave", "Cave ", "Potion", "4", "Unknown", ""] {
            assert_eq!(
                set_goal(&state, "P1", Some(location)),
                Err(format!("unknown location {location}"))
            );
        }
        assert_eq!(live_prefs(&state, "P1"), (false, None));

        // Never connected: there is no name to check against.
        let offline = running(&dir, room("ws://127.0.0.1:1", &["P1"]));
        let not_loaded = Err("the location names of P1 are not loaded yet".to_owned());
        assert_eq!(set_goal(&offline, "P1", Some("Cave")), not_loaded);
        // No runner at all (the password can't be read).
        drop(offline.runner.lock().unwrap().take());
        assert_eq!(set_goal(&offline, "P1", Some("Cave")), not_loaded);

        state.rooms.lock().unwrap().active = None;
        let inactive = Err("no active room".to_owned());
        assert_eq!(set_muted(&state, "P1", true), inactive);
        assert_eq!(set_goal(&state, "P1", Some("Cave")), inactive);

        assert!(!dir.join("slots").exists());
    }

    #[tokio::test]
    async fn a_failed_slot_prefs_write_changes_neither_the_file_nor_the_runner() {
        use crate::room::tests::{mock, room};
        let dir = temp_dir("prefs-failed");
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let state = running(&dir, room(&addr, &["P1"]));
        names_loaded(&state, "P1").await;
        set_muted(&state, "P1", true).unwrap();
        let saved = slots::load_prefs(&dir, "1", "P1");

        // A file where the `slots` folder goes makes every write fail.
        std::fs::rename(dir.join("slots"), dir.join("moved")).unwrap();
        std::fs::write(dir.join("slots"), "").unwrap();
        let failed = Err("could not save the notification settings".to_owned());
        assert_eq!(set_muted(&state, "P1", false), failed);
        assert_eq!(set_goal(&state, "P1", Some("Cave")), failed);
        std::fs::remove_file(dir.join("slots")).unwrap();
        std::fs::rename(dir.join("moved"), dir.join("slots")).unwrap();

        assert_eq!(live_prefs(&state, "P1"), (true, None));
        assert_eq!(slots::load_prefs(&dir, "1", "P1"), saved);
    }

    /// What `packImageUrl` + `convertFileSrc` build: the slot encoded, then the whole path
    /// (both `encodeURIComponent`; encoding every non-alphanumeric byte decodes the same).
    fn pack_url(runner: u64, slot: &str, file: &str) -> String {
        let enc = |s: &str| {
            s.bytes()
                .map(|b| match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => char::from(b).to_string(),
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>()
        };
        format!("/{}", enc(&format!("{runner}/{}/{file}", enc(slot))))
    }

    #[tokio::test]
    async fn pack_scheme_serves_only_images_of_your_slots_in_the_current_runner() {
        use crate::pack::tests::{minipack_entries, temp_zip};
        use tauri::http::StatusCode;
        let png = b"\x89PNG fake".to_vec();
        let mut entries = minipack_entries("Minipack-v1");
        entries.push(("Minipack-v1/images/a b.png".into(), png.clone()));
        entries.push(("Minipack-v1/images/notes.txt".into(), b"text".to_vec()));
        let zip = temp_zip("pack-scheme", &entries);
        let pack = Pack::open(&zip).unwrap();
        let (me, other) = ("Al/ice é", "Bob");
        let room = Room {
            server: "127.0.0.1:1".into(),
            my_slots: vec![me.into()],
            slots: [me, other]
                .iter()
                .zip(1..)
                .map(|(name, slot)| ProbeSlot {
                    slot,
                    name: (*name).into(),
                    game: "Pokémon Minipack".into(),
                })
                .collect(),
            ..room("a", false)
        };
        let packs = [me, other]
            .map(|n| (n.to_owned(), SlotPack::from(pack.clone())))
            .into();
        let runner = RoomRunner::start(&room, "", &temp_dir("pack-scheme-cache"), packs);
        let id = runner.id();
        let state = Mutex::new(Some(runner));
        let get = |path: &str| pack_file(&state, path);

        let ok = Ok((png.clone(), "image/png"));
        assert_eq!(get(&pack_url(id, me, "images/a b.png")), ok);
        assert_eq!(
            get(&pack_url(id, me, "/images/A B.PNG")),
            ok,
            "zip case, leading /"
        );
        let not_found = Err(StatusCode::NOT_FOUND);
        for (runner, slot, file) in [
            (id + 1, me, "images/a b.png"),     // stale runner
            (id, other, "images/a b.png"),      // another player's slot
            (id, "Nobody", "images/a b.png"),   // not in the room
            (id, "Al", "ice é/images/a b.png"), // slot left unencoded is another slot
            (id, me, "images/notes.txt"),       // not an image
            (id, me, "manifest.json"),
            (id, me, "../images/a b.png"),
            (id, me, "//etc/passwd.png"),
            (id, me, "images/missing.png"),
        ] {
            assert_eq!(
                get(&pack_url(runner, slot, file)),
                not_found,
                "{slot} {file}"
            );
        }
        let bad = Err(StatusCode::BAD_REQUEST);
        for path in [
            "",
            "/",
            "/1%2",
            "/1%zz",
            "/%FF",
            "/x%2Fa%2Fb.png",
            "/1%2Fa.png",
        ] {
            assert_eq!(get(path), bad, "{path}");
        }
        assert_eq!(
            get(&format!("/{id}%2F%25ZZ%2Fa.png")),
            bad,
            "bad slot escape"
        );

        state.lock().unwrap().take();
        assert_eq!(
            get(&pack_url(id, me, "images/a b.png")),
            not_found,
            "no room"
        );
        std::fs::remove_file(&zip).unwrap();
    }

    #[test]
    fn pack_responses_say_nothing_but_their_status() {
        use tauri::http::{StatusCode, header};
        let ok = pack_response(Ok((vec![1, 2], "image/gif")));
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.headers()[header::CONTENT_TYPE], "image/gif");
        assert!(
            ok.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("immutable")
        );
        assert_eq!(ok.body(), &[1, 2]);
        let gone = pack_response(Err(StatusCode::NOT_FOUND));
        assert_eq!(gone.status(), StatusCode::NOT_FOUND);
        assert_eq!(gone.body(), b"Not Found");
        assert_eq!(gone.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn choosing_saves_and_only_set_up_writes_for_archipelago() {
        let pc = Computer::new();
        let config = temp_dir("logic-setup");
        let state = AppState::load(config.clone(), config.clone(), pc.places());
        let found = pc.appimage("home/Applications/Archipelago_0.6.8_linux-x86_64.AppImage");
        let other = pc.appimage("elsewhere/Archipelago_0.6.7.AppImage");
        let worlds = pc.0.join("home/.local/share/Archipelago/worlds");
        set_types(&state, NO_GOALS).unwrap();
        let before = pc.snapshot();

        // The page can't have another file set up than the one proposed.
        assert_eq!(set_up(&state, &other), Err(SetupError::Changed));
        let refused = choose(&state, &pc.0.join("home"));
        assert_eq!(refused, Err(SetupError::NotArchipelago));
        assert_eq!(settings::archipelago(&config), None);
        let chosen = choose(&state, &other).unwrap().unwrap();
        assert_eq!((&chosen.path, chosen.chosen), (&other, true));
        assert_eq!(chosen.helper, HelperState::Missing);
        assert_eq!(set_up(&state, &found), Err(SetupError::Changed));
        assert_eq!(pc.snapshot(), before);

        for older in [false, true] {
            if older {
                std::fs::write(worlds.join(archipelago::HELPER_FILE), "older").unwrap();
                assert_eq!(logic_setup(&state).unwrap().helper, HelperState::Outdated);
            }
            let ready = set_up(&state, &other).unwrap().unwrap();
            assert_eq!((ready.helper, &ready.worlds), (HelperState::Ready, &worlds));
            let new = pc
                .snapshot()
                .into_iter()
                .filter(|(path, ..)| path.is_file() && !before.iter().any(|(old, ..)| old == path));
            let new: Vec<_> = new.map(|(path, ..)| path).collect();
            assert_eq!(new, [worlds.join(archipelago::HELPER_FILE)]);
        }
        assert_eq!(settings::load(&config), NO_GOALS);
        let restarted = AppState::load(config.clone(), config, pc.places());
        assert_eq!(logic_setup(&restarted).unwrap().path, other);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_failed_set_up_leaves_the_archipelago_only_proposed() {
        let pc = Computer::new();
        let config = temp_dir("logic-setup-failed");
        let state = AppState::load(config.clone(), config.clone(), pc.places());
        assert_eq!(logic_setup(&state), None);
        let found = pc.appimage("home/Applications/Archipelago_0.6.8.AppImage");
        pc.file("home/.local/share/Archipelago", b"a file in the way");
        let error = set_up(&state, &found).unwrap_err();
        assert!(matches!(&error, SetupError::WriteFailed(why) if !why.is_empty()));
        assert_eq!(settings::archipelago(&config), None);
        assert!(!logic_setup(&state).unwrap().chosen);
    }

    #[test]
    fn setup_errors_serialise_as_tagged_kinds() {
        use serde_json::json;
        for (error, want) in [
            (
                SetupError::NotArchipelago,
                json!({"kind": "NotArchipelago"}),
            ),
            (SetupError::NotExecutable, json!({"kind": "NotExecutable"})),
            (SetupError::Changed, json!({"kind": "Changed"})),
            (
                SetupError::WriteFailed("why".into()),
                json!({"kind": "WriteFailed", "detail": "why"}),
            ),
            (
                SetupError::SaveFailed("why".into()),
                json!({"kind": "SaveFailed", "detail": "why"}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&error).unwrap(), want);
        }
    }
}
