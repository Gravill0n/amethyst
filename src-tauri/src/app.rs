//! Tauri glue: builds the app, holds its state and exposes the IPC commands (see `src/ipc.ts`).
//! Command logic lives in plain functions so it is testable without Tauri.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tokio::sync::{mpsc, watch};

use crate::ap::slot::{ChatBuffer, ChatEntry};
use crate::archipelago::{self, HelperState, Places, Setup, SetupError};
use crate::helper::{Why, YamlError};
use crate::history::{self, Entry};
use crate::last_seen;
use crate::logic;
use crate::notify::{self, Locale, Note, Notifier, RoomBaseline};
use crate::room::{
    self, HintError, HintKind, HintNames, HintRequest, Overview, ProbeError, RoomBanner,
    RoomNotice, RoomProbe, RoomRunner, SayError, SlotDetail,
};
use crate::rooms::{self, ProbeSlot, Room, RoomEdit, RoomId, RoomSummary, RoomsFile, server_host};
use crate::secrets::{KeyringStore, SecretStore};
use crate::settings::{self, NotifyTypes};
use crate::slots;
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
    /// Who may touch each room's `last_seen` file, and add to its `history` (see [`watch_notes`]).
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

/// Least time between two port lookups of one room. Short, as its slots soon give up (see
/// `SlotConfig::sleeps`).
const PORT_CHECK_EVERY: Duration = Duration::from_secs(5);

/// How long a room that was opened again may take to answer.
const WAKE_PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Serialize)]
pub struct RoomsState {
    pub rooms: Vec<RoomSummary>,
    pub active: Option<RoomId>,
}

/// The name of a room whose password should be gone, but couldn't be removed from the keyring: see
/// [`tell_password_left`].
type PasswordLeft = Option<String>;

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
/// An unavailable keyring still removes the room and gives its name. An unknown id is a no-op.
/// `file` only changes once `rooms.json` is written.
pub fn remove_room(
    config_dir: &Path,
    file: &mut RoomsFile,
    secrets: &dyn SecretStore,
    id: &str,
) -> io::Result<PasswordLeft> {
    let Some(room) = file.rooms.iter().find(|r| r.id == id) else {
        return Ok(None);
    };
    // Passwordless rooms never had an entry, so an unavailable keyring doesn't matter to them.
    let left = (room.has_password && secrets.delete(id).is_err()).then(|| room.name.clone());
    let mut next = file.clone();
    next.rooms.retain(|r| r.id != id);
    if next.active.as_deref() == Some(id) {
        next.active = None;
    }
    rooms::save(&rooms_path(config_dir), &next)?;
    *file = next;
    Ok(left)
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
///   delete still saves and gives the room's (new) name; the stale entry is never read again.
///
/// `file` only changes once `rooms.json` is written.
pub fn edit_room(
    config_dir: &Path,
    file: &mut RoomsFile,
    secrets: &dyn SecretStore,
    id: &str,
    input: UpdateRoomInput,
) -> Result<PasswordLeft, SaveError> {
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
        // The page asks for the password first.
        PasswordChange::Keep
            if old.has_password && server_host(&input.server) != server_host(&old.server) =>
        {
            return Err(SaveError::Other("the password is another server's".into()));
        }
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
    let mut left = None;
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
            if had_password && secrets.delete(id).is_err() {
                left = Some(next.rooms[i].name.clone());
            }
        }
    }
    *file = next;
    Ok(left)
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
        room_name: room.name.clone(),
        runner: 0,
        seed_name: room.seed_name.clone(),
        banner: Some(RoomBanner::PasswordUnavailable),
        notice: None,
        closed: false,
        chat_slot: None,
        slots: vec![],
        hints: vec![],
    })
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

/// Silences your slot `name` of the active room, or not: saved, then applied to the running room.
pub fn set_muted(state: &AppState, name: &str, muted: bool) -> Result<(), String> {
    // Held until applied. Every runner swap takes it first, so the runner is still `room`'s after
    // the write. The runner's own lock isn't held while writing: async tasks take it.
    let file = state.rooms.lock().unwrap();
    let room = active_room(&file, name)?;
    slots::save_muted(&state.config_dir, &room.seed_name, name, muted).map_err(|e| {
        eprintln!("could not save the notification settings of {name}: {e}");
        "could not save the notification settings".to_owned()
    })?;
    if let Some(r) = state.runner.lock().unwrap().as_ref() {
        r.set_muted(name, muted);
    }
    Ok(())
}

/// Turns each type of notification on or off, for every slot: saved, then applied from the next
/// notification on. A failed save changes nothing.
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
    saved_setup(&state.config_dir, &state.places).map(Setup::counted)
}

fn saved_setup(config_dir: &Path, places: &Places) -> Option<Setup> {
    let saved = settings::archipelago(config_dir);
    archipelago::setup(saved.as_deref(), places)
}

/// The command that starts the helper, or what the user must do first. Only an Archipelago they
/// chose is started, and only with our own helper file in it: else it might open its window.
pub(crate) fn helper_command(config_dir: &Path, places: &Places) -> Result<Command, Why> {
    let setup = saved_setup(config_dir, places).ok_or(Why::NoArchipelago)?;
    if !setup.chosen || setup.helper != HelperState::Ready {
        return Err(Why::NotSetUp);
    }
    // Without it, every slot would fail to load.
    if !setup.tracker {
        return Err(Why::NoTracker);
    }
    Ok(archipelago::command(&setup.path, std::env::vars_os()))
}

/// Makes the file `path` the user's Archipelago: saved, then used by the running room. A refused file
/// changes nothing.
pub fn choose(state: &AppState, path: &Path) -> Result<Option<Setup>, SetupError> {
    archipelago::check(path)?;
    settings::save_archipelago(&state.config_dir, path)
        .map_err(|e| SetupError::SaveFailed(e.to_string()))?;
    restart_logic(state);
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

/// Gives the running room's slots their logic again, from what is installed and set up now. Chat and
/// connections stay. Nothing without a room.
pub fn restart_logic(state: &AppState) {
    // Waits for a room being started, which may have read what was set up before.
    let _file = state.rooms.lock().unwrap();
    if let Some(r) = state.runner.lock().unwrap().as_ref() {
        r.retry_logic();
    }
}

/// Makes the file that `ask` gives the YAML of your slot `name` in the running room, and loads its logic
/// again; the page can't name one of its own. `ask` gets the folder to start in, if there is one. False
/// if it gives none: nothing changes. Blocks until the helper has taken or refused the file.
pub fn choose_yaml(
    state: &AppState,
    name: &str,
    ask: impl FnOnce(Option<PathBuf>) -> Option<String>,
) -> Result<bool, YamlError> {
    let yaml_dir = |runner: &RoomRunner| runner.yaml_dir(name);
    let before = state.runner.lock().unwrap().as_ref().and_then(yaml_dir);
    let before = before.ok_or(YamlError::NotRunning)?;
    let players = logic_setup(state).map(|setup| setup.players);
    // With no lock held: the room may be closed, or another one, before the user has chosen.
    let Some(file) = ask(players.filter(|dir| dir.is_dir())) else {
        return Ok(false);
    };
    let answer = (state.runner.lock().unwrap().as_ref())
        .filter(|runner| yaml_dir(runner).as_ref() == Some(&before))
        .and_then(|runner| runner.choose_yaml(name, file));
    let answer = answer.ok_or(YamlError::NotRunning)?.blocking_recv();
    answer.unwrap_or(Err(YamlError::NotRunning))?;
    Ok(true)
}

/// A new runner of `room`, with the saved mute of your slots.
fn start_runner(state: &AppState, room: &Room, password: &str) -> RoomRunner {
    let (config_dir, places) = (state.config_dir.clone(), state.places.clone());
    let logic = logic::Source {
        config_dir: config_dir.clone(),
        command: Box::new(move || helper_command(&config_dir, &places)),
    };
    let runner = RoomRunner::start(room, password, &state.cache_dir, logic);
    for name in &room.my_slots {
        let muted = slots::load_muted(&state.config_dir, &room.seed_name, name);
        runner.set_muted(name, muted);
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
/// lookup, the runner's server, another host than a saved password's, the room edited meanwhile, or
/// a failed write. `rooms` is never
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
    // A new port, on the host that has the password: the link can be to any site.
    if room.has_password && server_host(&server) != server_host(&old) {
        return None;
    }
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

/// Opens room `id`'s page, which makes its host start the room if it was closed, then waits until its
/// server answers, `patience` at most. The port it got is saved. Nothing happens for a room without a
/// room page. Only for the user's own click: it keeps the room open.
pub async fn wake_room(
    config_dir: &Path,
    rooms: &Mutex<RoomsFile>,
    id: &str,
    patience: Duration,
) -> Result<(), WebTrackerError> {
    let find = || {
        let file = rooms.lock().unwrap();
        file.rooms.iter().find(|r| r.id == id).cloned()
    };
    let Some(t) = find().and_then(|r| r.web_tracker) else {
        return Ok(());
    };
    if t.room_id.is_none() {
        return Ok(());
    }
    webtracker::open_room_page(&t).await?;
    let start = Instant::now();
    while start.elapsed() < patience {
        refresh_port(config_dir, rooms, &Mutex::default(), id, Duration::ZERO, "").await;
        match find() {
            Some(room) if !crate::ap::net::answers(&room.server).await => {}
            _ => break,
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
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

/// Sends `text` as your slot `slot` of the active room. No active room (or no runner): `NotConnected`.
pub fn say(runner: Option<&RoomRunner>, slot: &str, text: &str) -> Result<(), SayError> {
    runner.map_or(Err(SayError::NotConnected), |r| r.say(slot, text))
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
async fn delete_room(app: AppHandle, id: String) -> Result<(), String> {
    blocking(app, move |app, state| {
        let page = |n| emit_note(app, n);
        let system = |title: &str, body| toast(app, title, body);
        delete_and_tell(state, &state.secrets, &id, page, system)
    })
    .await
}

/// [`delete_room`]'s body, on a blocking-pool thread.
fn delete_and_tell(
    state: &AppState,
    secrets: &dyn SecretStore,
    id: &str,
    page: impl FnOnce(RoomNote),
    system: impl FnOnce(&str, String),
) -> Result<(), String> {
    let left = delete_now(state, secrets, id)?;
    show_password_left(state, left, true, page, system);
    Ok(())
}

/// The runner is only dropped once the room is gone from `rooms.json`, and its `last_seen` and
/// `history` files are removed last.
fn delete_now(
    state: &AppState,
    secrets: &dyn SecretStore,
    id: &str,
) -> Result<PasswordLeft, String> {
    let mut file = state.rooms.lock().unwrap();
    let was_active = file.active.as_deref() == Some(id);
    let left = remove_room(&state.config_dir, &mut file, secrets, id).map_err(|e| {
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
    Ok(left)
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
async fn update_room(app: AppHandle, id: String, input: UpdateRoomInput) -> Result<(), SaveError> {
    blocking(app, move |app, state| {
        let restart = |file: &RoomsFile| run_room(app, state, file, &id);
        let page = |n| emit_note(app, n);
        let system = |title: &str, body| toast(app, title, body);
        edit_and_tell(state, &state.secrets, &id, input, restart, page, system)
    })
    .await
}

/// [`update_room`]'s body, on a blocking-pool thread. `restart`s the room if it is the active one.
fn edit_and_tell(
    state: &AppState,
    secrets: &dyn SecretStore,
    id: &str,
    input: UpdateRoomInput,
    restart: impl FnOnce(&RoomsFile),
    page: impl FnOnce(RoomNote),
    system: impl FnOnce(&str, String),
) -> Result<(), SaveError> {
    let mut file = state.rooms.lock().unwrap();
    let left = edit_room(&state.config_dir, &mut file, secrets, id, input)?;
    if file.active.as_deref() == Some(id) {
        restart(&file);
    }
    drop(file);
    show_password_left(state, left, false, page, system);
    Ok(())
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

/// Starts the room with your slots' saved mute. `RoomRunner::start` spawns tokio tasks, so it needs
/// the runtime's context. Called on a blocking-pool thread, like the keyring work around it.
fn spawn_runner(state: &AppState, room: &Room, password: &str) -> RoomRunner {
    tauri::async_runtime::block_on(async { start_runner(state, room, password) })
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
        spawn_runner(state, room, pw)
    })?;
    install_runner(app, state, file, id, next);
    Ok(())
}

/// [`start_room`] for a room that is already active in `rooms.json`: nothing is written. Errors
/// (an unknown room) are only logged.
fn run_room(app: &AppHandle, state: &AppState, file: &RoomsFile, id: &str) {
    match connect(file, &state.secrets, id, |room, pw| {
        spawn_runner(state, room, pw)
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

/// A notification for the page: the `note` event's payload, and what `get_notes` gives.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoomNote {
    /// None when it belongs to no room.
    pub room: Option<RoomId>,
    #[serde(flatten)]
    pub entry: Entry,
}

/// Gives `note` to the `page`, and its title and escaped body to the `system` while that is switched
/// `on`.
fn show_note(
    note: RoomNote,
    on: bool,
    page: impl FnOnce(RoomNote),
    system: impl FnOnce(&str, String),
) {
    let toast = on.then(|| {
        (
            note.entry.title.clone(),
            notify::escape_body(&note.entry.body),
        )
    });
    page(note);
    if let Some((title, body)) = toast {
        system(&title, body);
    }
}

/// [`show_note`] for an entry of room `id`.
fn show_entry(
    id: &str,
    entry: Entry,
    on: bool,
    page: impl FnOnce(RoomNote),
    system: impl FnOnce(&str, String),
) {
    let room = Some(id.to_owned());
    show_note(RoomNote { room, entry }, on, page, system);
}

/// Tells the page what changes in the room, and the system too if it is switched on (see
/// [`watch_notes`]).
fn show_notes(app: AppHandle, room: Room, changed: watch::Receiver<()>) {
    tauri::async_runtime::spawn(async move {
        let id = room.id.clone();
        let state = app.state::<AppState>();
        let page = |n| emit_note(&app, n);
        let system = |title: &str, body| toast(&app, title, body);
        let show = |entry, on| show_entry(&id, entry, on, page, system);
        watch_notes(&state, room.into(), changed, show).await;
    });
}

fn emit_note(app: &AppHandle, note: RoomNote) {
    if let Err(e) = app.emit("note", note) {
        eprintln!("could not emit a notification: {e}");
    }
}

fn toast(app: &AppHandle, title: &str, body: String) {
    let toast = app.notification().builder().title(title).body(body);
    if let Err(e) = toast.show() {
        eprintln!("could not show a notification: {e}");
    }
}

/// [`tell_password_left`], if there is one. On a blocking-pool thread, like what left it.
fn show_password_left(
    state: &AppState,
    left: PasswordLeft,
    deleted: bool,
    page: impl FnOnce(RoomNote),
    system: impl FnOnce(&str, String),
) {
    let Some(room) = left else { return };
    tauri::async_runtime::block_on(tell_password_left(state, &room, deleted, page, system));
}

/// Tells that the password of `room`, which was just `deleted` or else edited, is still in the
/// keyring. The note belongs to no room: this one may be gone, or not be the active one.
async fn tell_password_left(
    state: &AppState,
    room: &str,
    deleted: bool,
    page: impl FnOnce(RoomNote),
    system: impl FnOnce(&str, String),
) {
    let locale = *state.locale.lock().unwrap();
    let note = notify::password_left(locale, room, deleted);
    let (entry, on) = keep_note(&state.config_dir, "", note).await;
    show_note(RoomNote { room: None, entry }, on, page, system);
}

/// How often [`watch_notes`] looks at pending notes when nothing else changes.
const NOTES_EVERY: Duration = Duration::from_millis(500);

/// Least time between two saves of changes that can wait (see [`watch_notes`]).
const SAVE_EVERY: Duration = Duration::from_secs(30);

/// Keeps in the room's history, then `show`s, the notes of the runner behind `changed`, compared with
/// what the last run of `room` reported. `show` also gets whether the system shows them too. Ends
/// once that runner is gone or is no longer the current one, so its baseline is never compared with
/// another room.
///
/// It is the only one to touch the room's `last_seen` file from before it reads it until its last
/// save is done. So the next runner's watcher reads everything this one reported, and is never
/// overwritten by it. The same goes for adding to the history, so that [`forget_room`] comes last.
async fn watch_notes(
    state: &AppState,
    room: Arc<Room>,
    changed: watch::Receiver<()>,
    show: impl Fn(Entry, bool),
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
    let (keep, to_keep) = mpsc::unbounded_channel();
    let keep = move |note| {
        // Its receiver lives as long as the join below.
        let _ = keep.send(note);
    };
    // Side by side, so that a slow disk doesn't hold back the notifier's clock.
    tokio::join!(
        feed_notifier(state, changed, keep, notifier, save),
        keep_notes(&state.config_dir, &room.id, to_keep, show),
        save_last_seen(&state.config_dir, room.clone(), on_disk, to_save),
    );
}

/// Adds each of `notes` to the history of room `id`, then `show`s it: once the page has it, it can
/// be marked as read. Ends with the last note of its sender.
async fn keep_notes(
    config_dir: &Path,
    id: &str,
    mut notes: mpsc::UnboundedReceiver<Note>,
    show: impl Fn(Entry, bool),
) {
    while let Some(note) = notes.recv().await {
        let (entry, on) = keep_note(config_dir, id, note).await;
        show(entry, on);
    }
}

/// Adds `note` to the history of room `id`. One that can't be saved is logged, and still to be shown.
/// Also gives whether the system shows it too, read from the file each time: notes are rare, and the
/// switch then has nothing to keep in step.
async fn keep_note(config_dir: &Path, id: &str, note: Note) -> (Entry, bool) {
    let entry = Entry::from(note);
    let add = {
        let (dir, id, entry) = (config_dir.to_owned(), id.to_owned(), entry.clone());
        move || (history::add(&dir, &id, entry), settings::system(&dir))
    };
    let added = tokio::task::spawn_blocking(add).await;
    let (added, on) = added.unwrap_or_else(|e| (Err(e.into()), false));
    if let Err(e) = added {
        eprintln!("could not keep a notification of room {id}: {e}");
    }
    (entry, on)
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

/// Removes what was saved of room `id` and its history, once its runner is dropped: this waits for
/// the last save of its watcher.
async fn forget_room(state: &AppState, id: &str) {
    let turn = last_seen_turn(state, id);
    let _turn = turn.lock().await;
    let (dir, room) = (state.config_dir.clone(), id.to_owned());
    let remove = move || {
        let removed = last_seen::remove(&dir, &room);
        history::remove(&dir, &room).and(removed)
    };
    let removed = tokio::task::spawn_blocking(remove).await;
    if let Err(e) = removed.unwrap_or_else(|e| Err(e.into())) {
        eprintln!("could not remove what room {id} last reported: {e}");
    }
}

/// The notifications of the active room, if any, and those that belong to no room, newest first. A
/// file that can't be read is logged and gives none.
pub fn notes(state: &AppState) -> Vec<RoomNote> {
    let active = state.rooms.lock().unwrap().active.clone();
    let mut notes = Vec::new();
    for room in active.map(Some).into_iter().chain([None]) {
        let id = room.as_deref().unwrap_or_default();
        match history::load(&state.config_dir, id) {
            Ok(entries) => notes.extend(entries.into_iter().map(|entry| RoomNote {
                room: room.clone(),
                entry,
            })),
            Err(e) => eprintln!("could not read the notifications of room {id:?}: {e}"),
        }
    }
    notes.sort_by_key(|n| Reverse(n.entry.id));
    notes
}

/// The `chat` event's payload: `runner` is [`Overview::runner`], whose ids `lines` follow.
#[derive(Clone, Serialize)]
pub struct ChatEvent<'a> {
    pub runner: u64,
    pub lines: &'a [ChatEntry],
}

/// [`follow_chat`] of runner `runner`, to the page.
fn emit_chat(app: AppHandle, runner: u64, chat: watch::Receiver<ChatBuffer>) {
    tauri::async_runtime::spawn(async move {
        let is_current = |chat: &watch::Receiver<ChatBuffer>| {
            let state = app.state::<AppState>();
            let current = state.runner.lock().unwrap();
            (current.as_ref()).is_some_and(|r| r.subscribe_chat().same_channel(chat))
        };
        let emit = |lines: &[ChatEntry]| {
            if let Err(e) = app.emit("chat", ChatEvent { runner, lines }) {
                eprintln!("could not emit chat: {e}");
            }
        };
        follow_chat(chat, is_current, emit).await;
    });
}

/// Emits the chat lines added or changed since the last emit, at most 4 times a second: a changed
/// one comes again under its id. Ids restart at 0 per runner: the frontend reloads with `get_chat` when
/// `Overview::runner` changes and ignores events of another runner. Ends once the runner's slot
/// tasks are gone (the watch channel closes).
async fn follow_chat(
    mut chat: watch::Receiver<ChatBuffer>,
    is_current: impl Fn(&watch::Receiver<ChatBuffer>) -> bool,
    emit: impl Fn(&[ChatEntry]),
) {
    let mut sent = 0;
    while chat.changed().await.is_ok() {
        let new = {
            let buffer = chat.borrow_and_update();
            let new = buffer.since(sent);
            sent = buffer.changes;
            new
        };
        // A replaced runner may still wake once: only emit for the current one.
        if !new.is_empty() && is_current(&chat) {
            emit(&new);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tauri::command]
async fn activate_room(app: AppHandle, id: String) -> Result<(), String> {
    blocking(app, move |app, state| {
        let mut file = state.rooms.lock().unwrap();
        start_room(app, state, &mut file, &id)
    })
    .await
}

/// [`activate_room`] for a room that closed: wakes it up first (see [`wake_room`]).
#[tauri::command]
async fn reopen_room(app: AppHandle, id: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    wake_room(&state.config_dir, &state.rooms, &id, WAKE_PATIENCE)
        .await
        .map_err(|e| format!("could not open the room's page: {e:?}"))?;
    activate_room(app.clone(), id).await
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
    blocking(app, move |_, state| {
        state.runner.lock().unwrap().as_ref()?.slot_detail(&name)
    })
    .await
}

/// Silences your slot's notifications, or not, without a restart.
#[tauri::command]
async fn set_slot_muted(app: AppHandle, name: String, muted: bool) -> Result<(), String> {
    blocking(app, move |_, state| set_muted(state, &name, muted)).await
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
async fn send_chat(app: AppHandle, slot: String, text: String) -> Result<(), SayError> {
    blocking(app, move |_, state| {
        say(state.runner.lock().unwrap().as_ref(), &slot, &text)
    })
    .await
}

/// See [`notes`]. New ones come as `note` events.
#[tauri::command]
async fn get_notes(app: AppHandle) -> Vec<RoomNote> {
    blocking(app, |_, state| notes(state)).await
}

/// Marks these notifications as read, whichever room they belong to.
#[tauri::command]
async fn read_notes(app: AppHandle, ids: HashSet<u64>) -> Result<(), String> {
    blocking(app, move |_, state| {
        history::mark_read(&state.config_dir, &ids).map_err(|e| {
            eprintln!("could not mark notifications as read: {e}");
            "could not save the notifications".to_owned()
        })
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

/// Whether the system shows the notifications too.
#[tauri::command]
async fn get_system_notes(app: AppHandle) -> bool {
    blocking(app, |_, state| settings::system(&state.config_dir)).await
}

/// Switches the system's notifications on or off, from the next one on.
#[tauri::command]
async fn set_system_notes(app: AppHandle, on: bool) -> Result<(), String> {
    blocking(app, move |_, state| {
        settings::save_system(&state.config_dir, on).map_err(|e| {
            eprintln!("could not save the notification settings: {e}");
            "could not save the notification settings".to_owned()
        })
    })
    .await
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

/// See [`restart_logic`]. The slots show what comes of it in the next `overview` events.
#[tauri::command]
async fn retry_logic(app: AppHandle) {
    blocking(app, |_, state| restart_logic(state)).await
}

/// See [`choose_yaml`]. Asks with a native dialog; false if it is cancelled.
#[tauri::command]
async fn choose_slot_yaml(window: tauri::WebviewWindow, name: String) -> Result<bool, YamlError> {
    blocking(window.app_handle().clone(), move |app, state| {
        choose_yaml(state, &name, |folder| {
            let mut dialog = app.dialog().file().set_parent(&window);
            if let Some(folder) = folder {
                dialog = dialog.set_directory(folder);
            }
            // One that isn't a local path is refused as unreadable.
            dialog.blocking_pick_file().map(|file| file.to_string())
        })
    })
    .await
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
        .invoke_handler(tauri::generate_handler![
            list_rooms,
            delete_room,
            probe_room,
            save_room,
            get_room,
            update_room,
            activate_room,
            reopen_room,
            disconnect_room,
            get_overview,
            get_slot,
            set_slot_muted,
            get_chat,
            send_chat,
            get_notes,
            read_notes,
            get_hint_names,
            request_hint,
            resolve_room_page,
            set_locale,
            get_notify_types,
            set_notify_types,
            get_system_notes,
            set_system_notes,
            get_logic_setup,
            choose_archipelago,
            set_up_helper,
            retry_logic,
            choose_slot_yaml
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Tauri application")
        .run(|_, event| {
            // The process ends right after this, without a word to the tasks.
            if let RunEvent::Exit = event {
                crate::helper::kill_all();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archipelago::tests::{Computer, nowhere};
    use crate::room::SlotLogic;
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

        assert_eq!(res, None);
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
        assert_eq!(res.as_deref(), Some("Room a"));
        assert_eq!(rooms::load(&rooms_path(&dir)).rooms, vec![room("b", false)]);

        // A passwordless room has no entry to lose: no warning.
        let res = remove_room(&dir, &mut file, &secrets, "b").unwrap();
        assert_eq!(res, None);
        assert!(file.rooms.is_empty());
    }

    #[test]
    fn delete_of_unknown_id_changes_nothing() {
        let dir = temp_dir("unknown");
        let secrets = MemoryStore::default();
        secrets.set("zzz", "other").unwrap();
        let mut file = two_rooms();
        let res = remove_room(&dir, &mut file, &secrets, "zzz").unwrap();
        assert_eq!(res, None);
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
        assert_eq!(say(None, "P1", "hello"), Err(SayError::NotConnected));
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
            assert_eq!(o.room_name, file.rooms[0].name);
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
            let r = RoomRunner::start(&room, "", &dir, Default::default());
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
                watch_notes(&state, room, changed, |n, _| {
                    shown.lock().unwrap().push(n.title)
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
        wait_until("P2's toast", || {
            *shown.lock().unwrap() == ["P2 reached their goal"]
        })
        .await;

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
        assert_eq!(
            *shown.lock().unwrap(),
            ["P2 reached their goal"],
            "P2's goal is not new"
        );

        set_goal_status(
            state.runner.lock().unwrap().as_ref().unwrap(),
            "P3",
            Some(30),
        );
        wait_until("P3's toast", || {
            *shown.lock().unwrap() == ["P2 reached their goal", "P3 reached their goal"]
        })
        .await;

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
        let runner = RoomRunner::start(&room, "", &dir, Default::default());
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
        let watch = watch_notes(&state, room.into(), changed, |n, _| panic!("shown: {n:?}"));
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
        let runner = RoomRunner::start(&room, "", &dir, Default::default());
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
                let show = |n: Entry, _| shown.lock().unwrap().push(n.title);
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
        assert_eq!(*shown.lock().unwrap(), ["P2 reached their goal"]);
        tokio::time::sleep(Duration::from_secs(1)).await;
        sleeps_for_an_hour().await;
        assert_eq!(*shown.lock().unwrap(), ["P2 reached their goal"]);
        watcher.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_language_switch_applies_to_the_next_toast() {
        use crate::room::tests::{room, set_goal_status, wait_until};
        let dir = temp_dir("locale");
        let room = room("ws://127.0.0.1:1", &["P1"]);
        let runner = RoomRunner::start(&room, "", &dir, Default::default());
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
            wait_until("P2's toast", || {
                *titles.lock().unwrap() == ["P2 reached their goal"]
            })
            .await;
            *state.locale.lock().unwrap() = Locale::Fr;
            reach_goal("P3");
            wait_until("P3's toast", || {
                *titles.lock().unwrap() == ["P2 reached their goal", "P3 a atteint son objectif"]
            })
            .await;
        };
        tokio::select! {
            () = watch_notes(&state, room.into(), changed, |n, _| titles.lock().unwrap().push(n.title)) => {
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
        let runner = RoomRunner::start(&room, "", &dir, Default::default());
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
                .set_muted("P1", false);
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
            wait_until("P3's toast", || {
                *shown.lock().unwrap() == ["P3 reached their goal"]
            })
            .await;
            set_types(&state, NO_GOALS).unwrap();
            reach_goal("P4");
            a_minute().await;
            assert_eq!(*shown.lock().unwrap(), ["P3 reached their goal"]);
        };
        tokio::select! {
            () = watch_notes(&state, room.into(), changed, |n, _| shown.lock().unwrap().push(n.title)) => {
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
            let runner = RoomRunner::start(room, "", &self.state.cache_dir, Default::default());
            runner.stop();
            let changed = runner.subscribe();
            for (player, status) in goals {
                set_goal_status(&runner, player, Some(*status));
            }
            set_hints(&runner, "P1", hints);
            *self.state.runner.lock().unwrap() = Some(runner);
            let (toasts, room) = (self.clone(), Arc::new(room.clone()));
            tokio::spawn(async move {
                let show = |n: Entry, _| toasts.shown.lock().unwrap().push((n.title, n.body));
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
                toast("P1 · since last time", "New hint: Potion is in P5's world"),
                toast("P2 reached their goal · since last time", "Pokemon Emerald"),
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
        let show = |n: Entry, _| {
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
                toast("P2 reached their goal", "Pokemon Emerald"),
                toast("P3 reached their goal · since last time", "Pokemon Emerald"),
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
        let reached = |p| toast(&format!("{p} reached their goal"), "Pokemon Emerald");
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
            [toast(
                "P2 reached their goal · since last time",
                "Pokemon Emerald"
            )]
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
    async fn notes_are_kept_with_their_room_and_read_state_across_restarts() {
        let dir = temp_dir("history");
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let saved = RoomsFile {
            active: Some("r1".into()),
            rooms: vec![room.clone()],
            ..Default::default()
        };
        rooms::save(&rooms_path(&dir), &saved).unwrap();
        let of_no_room = Entry::from(Note {
            kind: notify::Kind::Keyring,
            slot: None,
            title: "No room".into(),
            body: String::new(),
        });
        history::add(&dir, "", of_no_room).unwrap();
        history::add(
            &dir,
            "r2",
            Entry::from(Note {
                kind: notify::Kind::Goal,
                slot: None,
                title: "Another room".into(),
                body: String::new(),
            }),
        )
        .unwrap();

        let toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 20)], &["Cave"]);
        secs(5).await;
        {
            let runner = toasts.state.runner.lock().unwrap();
            set_hints(runner.as_ref().unwrap(), "P1", &["Cave", "Lake"]);
        }
        secs(5).await;
        toasts.set_goal("P2", 30);
        secs(5).await;
        let shown = toasts.take();
        assert_eq!(shown.len(), 2);
        let hint = notes(&toasts.state)[1].entry.id;
        history::mark_read(&dir, &[hint].into()).unwrap();

        let state = app_state(&dir);
        let got = serde_json::to_value(notes(&state)).unwrap();
        let of = |i: usize, key: &str| got[i][key].clone();
        assert_eq!(
            got,
            serde_json::json!([
                {"room": "r1", "id": of(0, "id"), "time": of(0, "time"), "kind": "goal",
                    "slot": null, "title": shown[1].0, "body": shown[1].1, "read": false},
                {"room": "r1", "id": hint, "time": of(1, "time"), "kind": "hint",
                    "slot": "P1", "title": shown[0].0, "body": shown[0].1, "read": true},
                {"room": null, "id": of(2, "id"), "time": of(2, "time"), "kind": "keyring",
                    "slot": null, "title": "No room", "body": "", "read": false},
            ])
        );
        state.rooms.lock().unwrap().active = None;
        let titles: Vec<_> = (notes(&state).into_iter().map(|n| n.entry.title)).collect();
        assert_eq!(titles, ["No room"]);
    }

    #[tokio::test]
    async fn the_system_gets_notes_only_while_switched_on_and_the_app_always_does() {
        let dir = temp_dir("system");
        let (page, system) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        let to_page = |n: RoomNote| {
            assert_eq!(n.room.as_deref(), Some("r1"));
            page.lock().unwrap().push((n.entry.title, n.entry.body));
        };
        let to_system = |title: &str, body| {
            system.lock().unwrap().push((title.to_owned(), body));
        };
        let show = |entry, on| show_entry("r1", entry, on, to_page, to_system);
        let text = |title: &str| (title.to_owned(), "<b>A & B</b>".to_owned());
        // None: as it is before the switch was ever used.
        for (title, switch) in [
            ("1 <new>", None),
            ("2 <on>", Some(true)),
            ("3 <off>", Some(false)),
        ] {
            if let Some(on) = switch {
                settings::save_system(&dir, on).unwrap();
            }
            let (keep, to_keep) = mpsc::unbounded_channel();
            let (title, body) = text(title);
            let (kind, slot) = (notify::Kind::Hint, None);
            keep.send(Note {
                kind,
                slot,
                title,
                body,
            })
            .unwrap();
            drop(keep);
            keep_notes(&dir, "r1", to_keep, show).await;
        }

        let all = ["1 <new>", "2 <on>", "3 <off>"].map(text);
        assert_eq!(*page.lock().unwrap(), all);
        let kept: Vec<_> = (history::load(&dir, "r1").unwrap().into_iter())
            .map(|e| (e.title, e.body))
            .collect();
        assert_eq!(kept, all);
        let body = notify::escape_body("<b>A & B</b>");
        assert_eq!(*system.lock().unwrap(), [("2 <on>".to_owned(), body)]);
    }

    /// The page can mark it as read as soon as it has it.
    #[tokio::test]
    async fn a_note_is_saved_before_it_shows() {
        let dir = temp_dir("history-first");
        let (keep, to_keep) = mpsc::unbounded_channel();
        keep.send(Note {
            kind: notify::Kind::Goal,
            slot: None,
            title: "P2 reached their goal".into(),
            body: String::new(),
        })
        .unwrap();
        drop(keep);
        let read = |n: Entry, _| history::mark_read(&dir, &[n.id].into()).unwrap();
        keep_notes(&dir, "r1", to_keep, read).await;
        let kept = history::load(&dir, "r1").unwrap();
        assert_eq!(kept.iter().map(|n| n.read).collect::<Vec<_>>(), [true]);
    }

    #[tokio::test(start_paused = true)]
    async fn what_is_silenced_leaves_no_entry() {
        let dir = temp_dir("history-silenced");
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let toasts = Toasts::new(&dir);
        set_types(&toasts.state, NO_GOALS).unwrap();
        toasts.start(&room, &[("P2", 20)], &["Cave"]);
        secs(5).await;
        {
            let runner = toasts.state.runner.lock().unwrap();
            let runner = runner.as_ref().unwrap();
            runner.set_muted("P1", true);
            set_hints(runner, "P1", &["Cave", "Lake"]);
        }
        toasts.set_goal("P2", 30);
        secs(60).await;
        assert_eq!(toasts.take(), []);
        assert!(!dir.join("history").exists());
    }

    #[tokio::test(start_paused = true)]
    async fn a_note_that_cannot_be_kept_still_shows() {
        let dir = temp_dir("history-failing");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("history"), "in the way of the folder").unwrap();
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let toasts = Toasts::new(&dir);
        toasts.start(&room, &[("P2", 20)], &[]);
        secs(5).await;
        toasts.set_goal("P2", 30);
        secs(5).await;
        assert_eq!(
            toasts.take(),
            [toast("P2 reached their goal", "Pokemon Emerald")]
        );
    }

    /// Even one whose last note is still to be written when the room goes.
    #[tokio::test(start_paused = true)]
    async fn a_deleted_rooms_history_does_not_come_back() {
        let dir = temp_dir("history-delete");
        let room = room::tests::room("ws://127.0.0.1:1", &["P1"]);
        let file = dir.join("history/r1.json");
        let toasts = Toasts::new(&dir);
        let turn = last_seen_turn(&toasts.state, "r1");
        let (keep, to_keep) = mpsc::unbounded_channel();
        let note = |title: &str| Note {
            kind: notify::Kind::Goal,
            slot: None,
            title: title.into(),
            body: String::new(),
        };
        history::add(&dir, "r1", note("kept").into()).unwrap();
        history::add(&dir, "", note("of no room").into()).unwrap();
        assert!(file.exists());
        // As `watch_notes` does, with the note still on its way.
        let held = turn.clone().lock_owned().await;
        let writes = async {
            secs(1).await;
            keep.send(note("last")).unwrap();
            drop(keep);
            keep_notes(&dir, "r1", to_keep, |_, _| ()).await;
            assert!(file.exists());
            drop(held);
        };
        tokio::join!(forget_room(&toasts.state, "r1"), writes);
        assert!(!file.exists());
        let left = history::load(&dir, "").unwrap();
        assert_eq!(left[0].title, "of no room");

        // The whole way, with the room's own watcher.
        toasts.start(&room, &[("P2", 20)], &[]);
        secs(5).await;
        toasts.set_goal("P2", 30);
        secs(5).await;
        assert!(file.exists());
        drop(toasts.state.runner.lock().unwrap().take());
        forget_room(&toasts.state, "r1").await;
        secs(60).await;
        assert!(!file.exists());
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
            let deleting = std::thread::spawn(move || delete_now(&state, &state.secrets, id));
            wait_until("the room is deleted", || deleting.is_finished()).await;
            let res = deleting.join().unwrap().unwrap();
            assert_eq!(res, None);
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

    #[tokio::test]
    async fn a_password_left_in_the_keyring_is_told_of_without_a_room() {
        const PASSWORD: &str = "s3ntinel-hunter2-pw";
        let dir = temp_dir("password-left");
        let mut secrets = MemoryStore::default();
        secrets.set("a", PASSWORD).unwrap();
        secrets.unavailable = true;
        let saved = RoomsFile {
            active: Some("b".into()),
            ..two_rooms()
        };
        rooms::save(&rooms_path(&dir), &saved).unwrap();
        let state = app_state(&dir);
        let (page, system) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        let to_page = |n| page.lock().unwrap().push(n);
        let to_system = |title: &str, body| {
            system.lock().unwrap().push((title.to_owned(), body));
        };

        // Their own thread, as the commands: they wait for files.
        std::thread::scope(|s| {
            let edit = || {
                let input = edit(PasswordChange::Clear);
                let restart = |_: &RoomsFile| panic!("not the active room");
                edit_and_tell(&state, &secrets, "a", input, restart, to_page, to_system)
            };
            s.spawn(edit).join().unwrap().unwrap()
        });
        // As before the edit: it has a password again.
        *state.rooms.lock().unwrap() = saved;
        *state.locale.lock().unwrap() = Locale::Fr;
        settings::save_system(&dir, true).unwrap();
        std::thread::scope(|s| {
            let delete = || {
                // Nothing to tell of a room without a password, or that is gone already.
                for id in ["a", "b", "a"] {
                    delete_and_tell(&state, &secrets, id, to_page, to_system).unwrap();
                }
            };
            s.spawn(delete).join().unwrap()
        });

        let shown = page.lock().unwrap().clone();
        let texts: Vec<_> = (shown.iter())
            .map(|n| (n.entry.title.as_str(), n.entry.body.as_str()))
            .collect();
        let cleared =
            "Changes saved, but the old password could not be removed from the system keyring.";
        let deleted =
            "Salon supprimé, mais son mot de passe n'a pas pu être retiré du trousseau système.";
        assert_eq!(texts, [("Edited", cleared), ("Room a", deleted)]);
        for n in &shown {
            assert_eq!((&n.room, &n.entry.slot), (&None, &None));
            assert_eq!(n.entry.kind, notify::Kind::Keyring);
        }
        assert_eq!(
            *system.lock().unwrap(),
            [("Room a".to_owned(), deleted.to_owned())],
            "only once switched on"
        );
        // The same after a restart, with no room left.
        let mut kept = notes(&app_state(&dir));
        kept.reverse();
        assert_eq!(kept, shown);
        let text = std::fs::read_to_string(dir.join("history/%.json")).unwrap();
        assert!(!text.contains(PASSWORD));

        // A history that can't be written.
        std::fs::remove_dir_all(dir.join("history")).unwrap();
        std::fs::write(dir.join("history"), "").unwrap();
        tell_password_left(&state, "Room c", true, to_page, to_system).await;
        assert_eq!(page.lock().unwrap().last().unwrap().entry.title, "Room c");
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
            slots: ["P1".to_owned()].into(),
        }];
        let v = serde_json::to_value(ChatEvent {
            runner: 2,
            lines: &lines,
        })
        .unwrap();
        assert_eq!(v["runner"], 2);
        assert_eq!(v["lines"][0]["id"], 4);
        assert_eq!(v["lines"][0]["slots"], serde_json::json!(["P1"]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_line_another_slot_gets_too_is_emitted_again_while_the_runner_is_current() {
        use crate::ap::slot::tests::{about, push};
        use std::cell::{Cell, RefCell};
        let (tx, rx) = watch::channel(ChatBuffer::default());
        let (current, emitted) = (Cell::new(true), RefCell::new(Vec::new()));
        // Longer than the time between two emits.
        let receive = async |text: &str, from| {
            tx.send_modify(|c| assert!(push(c, text, from, 0)));
            secs(1).await;
            emitted.take()
        };
        let receives = async {
            secs(1).await;
            assert_eq!(receive("a", 1).await, [[(0, "P1".to_owned())]]);
            assert_eq!(receive("b", 1).await, [[(1, "P1".to_owned())]]);
            assert_eq!(receive("a", 2).await, [[(0, "P1,P2".to_owned())]]);
            current.set(false);
            assert!(receive("c", 1).await.is_empty());
        };
        let emit = |lines: &[ChatEntry]| emitted.borrow_mut().push(about(lines));
        tokio::select! {
            () = follow_chat(rx, |_| current.get(), emit) => panic!("it ended"),
            () = receives => {}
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

    fn edit(password: PasswordChange) -> UpdateRoomInput {
        UpdateRoomInput {
            name: "Edited".into(),
            server: "localhost:1".into(),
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

        assert_eq!(res, Ok(None));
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
            ("Edited", "localhost:1")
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

        assert_eq!(res, None);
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
        assert_eq!(res.as_deref(), Some("Edited"));
        assert!(!rooms::load(&rooms_path(&dir)).rooms[0].has_password);
        assert!(!file.rooms[0].has_password);

        // A passwordless room has no entry to lose: no warning.
        let res = edit_room(&dir, &mut file, &secrets, "b", edit(PasswordChange::Clear)).unwrap();
        assert_eq!(res, None);
    }

    #[test]
    fn update_never_keeps_a_password_for_another_host() {
        let dir = temp_dir("edit-host");
        let mut file = two_rooms();
        let before = file.clone();
        let mut to = |id, server: &str| {
            let mut e = edit(PasswordChange::Keep);
            e.server = server.into();
            let got = edit_room(&dir, &mut file, &Untouchable, id, e);
            (got.is_ok(), file.clone())
        };
        assert_eq!(to("a", "evil.example:38281"), (false, before));
        // Another port of its own host keeps it, and a room without one can go anywhere.
        assert!(to("a", "wss://LOCALHOST:2").0);
        assert!(to("b", "evil.example:38281").0);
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
        let runner = activate(&dir, &mut file, &secrets, "a", |room, pw| {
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
        assert_eq!(got, Some(("localhost:1".into(), "new".into())));
        assert_eq!(runner.snapshot().room_name, "Edited");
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
                |_| Duration::from_millis(100),
            )
        };
        let runner = start(&file.rooms[0], "");
        assert!(!runner.stuck(), "connecting is not stuck");
        let rooms = Mutex::new(file);
        // Activation was just checked: the next lookup waits for the gap, then for stuck slots.
        let checked = Mutex::new(HashMap::from([("a".to_owned(), Instant::now())]));
        let gap = Duration::from_millis(150);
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
    async fn waking_a_room_opens_its_page_and_saves_its_new_port() {
        let dir = temp_dir("wake");
        let (live, _) = crate::room::tests::mock(Duration::ZERO, |_| None).await;
        let live = live.trim_start_matches("ws://").to_owned();
        let port = live.rsplit(':').next().unwrap().parse().unwrap();
        let page = "/room/FakeRoom";
        let http = crate::webtracker::tests::mock(
            &[(page, "<html>"), (ROOM_STATUS, &room_status(port))],
            false,
        )
        .await;
        let rooms = Mutex::new(hosted_file(&dir, "127.0.0.1:1", &http.base));
        let patience = Duration::from_secs(5);
        wake_room(&dir, &rooms, "a", patience).await.unwrap();
        assert_eq!(http.seen(), [page, ROOM_STATUS]);
        assert_eq!(rooms.lock().unwrap().rooms[0].server, live);
        assert_eq!(rooms::load(&rooms_path(&dir)), *rooms.lock().unwrap());

        // A page that can't be opened: said at once.
        http.route(page, None);
        assert!(wake_room(&dir, &rooms, "a", patience).await.is_err());
        // Without a room page there is nothing to open.
        rooms.lock().unwrap().rooms[0].web_tracker = None;
        wake_room(&dir, &rooms, "a", patience).await.unwrap();
        assert_eq!(http.seen().len(), 3);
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

    #[tokio::test]
    async fn port_refresh_never_takes_a_saved_password_to_another_host() {
        let dir = temp_dir("port-host");
        let http = crate::webtracker::tests::mock(&[(ROOM_STATUS, &room_status(2))], false).await;
        let gap = Duration::from_secs(60);
        for has_password in [true, false] {
            let mut file = hosted_file(&dir, "archipelago.gg:1", &http.base);
            file.rooms[0].has_password = has_password;
            rooms::save(&rooms_path(&dir), &file).unwrap();
            let rooms = Mutex::new(file.clone());
            let got = refresh_port(
                &dir,
                &rooms,
                &Mutex::default(),
                "a",
                gap,
                "archipelago.gg:1",
            )
            .await;
            assert_eq!(http.seen().len(), if has_password { 1 } else { 2 });
            if has_password {
                assert_eq!(got, None);
                assert_eq!(*rooms.lock().unwrap(), file);
                assert_eq!(rooms::load(&rooms_path(&dir)), file);
            } else {
                assert_eq!(got.as_deref(), Some("127.0.0.1:2"));
            }
        }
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

    /// [`app_state`] with `room` active, on a runner started as `spawn_runner` does.
    fn running(dir: &Path, room: Room) -> AppState {
        let state = app_state(dir);
        let runner = start_runner(&state, &room, "");
        *state.runner.lock().unwrap() = Some(runner);
        *state.rooms.lock().unwrap() = RoomsFile {
            active: Some(room.id.clone()),
            rooms: vec![room],
            ..Default::default()
        };
        state
    }

    /// Whether slot `name` is silenced in the running room.
    fn live_mute(state: &AppState, name: &str) -> bool {
        let runner = state.runner.lock().unwrap();
        runner.as_ref().unwrap().slot_detail(name).unwrap().muted
    }

    #[tokio::test]
    async fn a_slots_mute_applies_live_and_at_the_next_start() {
        use crate::room::tests::room;
        let dir = temp_dir("mute");
        let room = room("ws://127.0.0.1:1", &["P1", "P2"]);
        let state = running(&dir, room.clone());
        let runner_id = || state.runner.lock().unwrap().as_ref().unwrap().id();
        let id = runner_id();
        assert!(!live_mute(&state, "P1"));

        set_muted(&state, "P1", true).unwrap();
        assert!(live_mute(&state, "P1"));
        assert!(!live_mute(&state, "P2"));
        assert_eq!(runner_id(), id, "no restart");

        let next = running(&dir, room);
        assert!(live_mute(&next, "P1"));
        set_muted(&next, "P1", false).unwrap();
        assert!(!live_mute(&next, "P1"));
        assert!(!slots::load_muted(&dir, "1", "P1"));
    }

    #[tokio::test]
    async fn a_refused_mute_saves_nothing() {
        use crate::room::tests::room;
        let dir = temp_dir("mute-refused");
        let state = running(&dir, room("ws://127.0.0.1:1", &["P1"]));
        // Someone else's slot, and no slot at all.
        for name in ["P2", "Nobody"] {
            let unknown = Err(format!("unknown slot {name}"));
            assert_eq!(set_muted(&state, name, true), unknown);
        }
        state.rooms.lock().unwrap().active = None;
        let inactive = Err("no active room".to_owned());
        assert_eq!(set_muted(&state, "P1", true), inactive);
        assert!(!live_mute(&state, "P1"));
        assert!(!dir.join("slots").exists());
    }

    #[tokio::test]
    async fn a_failed_mute_write_changes_neither_the_file_nor_the_runner() {
        use crate::room::tests::room;
        let dir = temp_dir("mute-failed");
        let state = running(&dir, room("ws://127.0.0.1:1", &["P1"]));
        set_muted(&state, "P1", true).unwrap();

        // A file where the `slots` folder goes makes every write fail.
        std::fs::rename(dir.join("slots"), dir.join("moved")).unwrap();
        std::fs::write(dir.join("slots"), "").unwrap();
        let failed = Err("could not save the notification settings".to_owned());
        assert_eq!(set_muted(&state, "P1", false), failed);
        std::fs::remove_file(dir.join("slots")).unwrap();
        std::fs::rename(dir.join("moved"), dir.join("slots")).unwrap();

        assert!(live_mute(&state, "P1"));
        assert!(slots::load_muted(&dir, "1", "P1"));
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

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn a_room_starts_the_helper_only_once_all_is_set_up() {
        use crate::room::tests::{mock, room, wait_until};
        let pc = Computer::new();
        let config = temp_dir("logic-start");
        let state = AppState::load(config.clone(), config, pc.places());
        let (server, _) = mock(Duration::ZERO, |_| None).await;
        let room = room(&server, &["P1", "P2"]);
        let logic = async || {
            let runner = start_runner(&state, &room, "");
            let slots = || ["P1", "P2"].map(|name| runner.slot_detail(name).unwrap());
            wait_until("connected and settled", || {
                (slots().iter()).all(|s| s.items.len() == 2 && s.logic != SlotLogic::Loading)
            })
            .await;
            slots().map(|slot| match slot.logic {
                SlotLogic::Unavailable { why, .. } => why,
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(logic().await, [Why::NoArchipelago; 2]);
        let found = pc.appimage("home/Applications/Archipelago_0.6.8.AppImage");
        let worlds = "home/.local/share/Archipelago/worlds";
        assert_eq!(logic().await, [Why::NotSetUp; 2], "only found");
        pc.file(&format!("{worlds}/tracker.apworld"), b"");
        archipelago::install(&pc.0.join(worlds)).unwrap();
        assert_eq!(logic().await, [Why::NotSetUp; 2], "ready, but not chosen");
        pc.file(&format!("{worlds}/{}", archipelago::HELPER_FILE), b"older");
        choose(&state, &found).unwrap();
        assert_eq!(logic().await, [Why::NotSetUp; 2], "outdated");
        std::fs::remove_file(pc.0.join(worlds).join(archipelago::HELPER_FILE)).unwrap();
        assert_eq!(logic().await, [Why::NotSetUp; 2], "missing");
        std::fs::remove_file(pc.0.join(worlds).join("tracker.apworld")).unwrap();
        set_up(&state, &found).unwrap();
        assert_eq!(logic().await, [Why::NoTracker; 2]);
        // This file can't run: only now is it tried.
        pc.file(&format!("{worlds}/tracker.apworld"), b"");
        assert_eq!(logic().await, [Why::NoStart; 2]);
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn a_running_room_gets_its_logic_without_a_new_connection() {
        use crate::helper::tests::{Log, command};
        use crate::room::tests::{mock, room, wait_until};
        let pc = Computer::new();
        let config = temp_dir("logic-live");
        let state = AppState::load(config.clone(), config, pc.places());
        let (server, stats) = mock(Duration::ZERO, |_| None).await;
        let password = "not-for-the-helper";
        // P4's game has no apworld for the fake helper.
        let runner = start_runner(&state, &room(&server, &["P1", "P4"]), password);
        let id = runner.id();
        *state.runner.lock().unwrap() = Some(runner);
        let detail = |name| {
            let runner = state.runner.lock().unwrap();
            runner.as_ref().unwrap().slot_detail(name).unwrap()
        };
        let shows = async |name, why: Why| {
            let is_why = |l| matches!(l, SlotLogic::Unavailable { why: w, .. } if w == why);
            wait_until("the reason", || is_why(detail(name).logic)).await;
        };
        let connections = || {
            let stats = stats.lock().unwrap();
            (stats.connects.len(), stats.open)
        };
        wait_until("connected", || connections() == (5, 5)).await;
        wait_until("items", || detail("P1").items.len() == 2).await;
        shows("P1", Why::NoArchipelago).await;

        // A launcher that starts the fake helper.
        let log = Log::new("logic-live");
        let fake = command("python3", &log.0, "");
        let args: Vec<_> = fake.get_args().map(|a| format!("{a:?}")).collect();
        let script = format!("#!/bin/sh\nexec python3 {}\n", args.join(" "));
        pc.file("opt/lib/worlds/a_world", b"");
        let launcher = pc.executable("opt/ArchipelagoLauncher", script.as_bytes());

        choose(&state, &launcher).unwrap();
        shows("P1", Why::NotSetUp).await;
        let setup = set_up(&state, &launcher).unwrap().unwrap();
        shows("P1", Why::NoTracker).await;
        assert!(!log.0.exists(), "nothing ran yet");
        std::fs::write(setup.worlds.join("tracker.apworld"), "").unwrap();
        let mut changes = (state.runner.lock().unwrap().as_ref().unwrap()).subscribe();
        changes.borrow_and_update();
        // Pressed twice.
        restart_logic(&state);
        restart_logic(&state);
        let ready = |name| matches!(detail(name).logic, SlotLogic::Ready { .. });
        // What makes the page read it.
        let changed = tokio::time::timeout(Duration::from_secs(5), changes.changed()).await;
        changed.expect("no change was told").unwrap();
        wait_until("P1's logic", || ready("P1")).await;
        shows("P4", Why::NoApworld).await;

        // With a helper that runs: P1 keeps its logic meanwhile, and P4 is asked again.
        let loads = |name| log.ops(name).iter().filter(|op| *op == "load").count();
        let actions: [&dyn Fn(); 3] = [
            &|| drop(set_up(&state, &launcher).unwrap()),
            &|| drop(choose(&state, &launcher).unwrap()),
            &|| restart_logic(&state),
        ];
        for again in actions {
            let before = loads("P4");
            again();
            wait_until("asked again", || {
                assert!(ready("P1"));
                loads("P4") > before
            })
            .await;
        }

        assert_eq!(connections(), (5, 5));
        let runner = state.runner.lock().unwrap().take().unwrap();
        assert_eq!(runner.id(), id);
        assert_eq!(runner.say("P1", "hello"), Ok(()));
        let asked = std::fs::read_to_string(&log.0).unwrap();
        assert!(!asked.contains(password), "a detail can't quote it");
        drop(runner);
        wait_until("no helper left", || log.processes().is_empty()).await;
        restart_logic(&state);
    }

    #[tokio::test(flavor = "multi_thread")]
    #[cfg(target_os = "linux")]
    async fn a_yaml_goes_to_your_slot_of_the_room_it_was_chosen_in() {
        use crate::ap::slot::ConnState;
        use crate::helper::tests::{Log, command};
        use crate::room::tests::{mock, room, wait_until};
        let pc = Computer::new();
        pc.appimage("home/Applications/Archipelago_0.6.8.AppImage");
        let players = "home/.local/share/Archipelago/Players";
        pc.file(&format!("{players}/other.yaml"), b"");
        let players = pc.0.join(players);
        let dir = temp_dir("yaml");
        let state = AppState::load(dir.clone(), dir.clone(), pc.places());
        let (server, stats) = mock(Duration::ZERO, |_| None).await;
        let log = Log::new("yaml");
        // P5's game needs a YAML.
        let mut room = room(&server, &["P1", "P5"]);
        let start = |room: &Room| {
            let path = log.0.clone();
            let source = logic::Source {
                config_dir: dir.clone(),
                command: Box::new(move || Ok(command("python3", &path, ""))),
            };
            *state.runner.lock().unwrap() = Some(RoomRunner::start(room, "", &dir, source));
        };
        let detail = |name| {
            let runner = state.runner.lock().unwrap();
            runner.as_ref().unwrap().slot_detail(name).unwrap()
        };
        let ready = |name| matches!(detail(name).logic, SlotLogic::Ready { .. });
        let needs_yaml = || {
            let logic = detail("P5").logic;
            matches!(
                logic,
                SlotLogic::Unavailable {
                    why: Why::NeedsYaml,
                    ..
                }
            )
        };
        let picked = |content: &str| {
            let file = dir.join("picked.yaml");
            std::fs::write(&file, content).unwrap();
            Some(file.to_str().unwrap().to_owned())
        };
        let choose = |name, ask: &dyn Fn() -> Option<String>| {
            let ask = |folder: Option<PathBuf>| {
                assert_eq!(folder.as_ref(), Some(&players));
                assert!(state.rooms.try_lock().is_ok() && state.runner.try_lock().is_ok());
                ask()
            };
            tokio::task::block_in_place(|| choose_yaml(&state, name, ask))
        };
        let never = || -> Option<String> { panic!("asked") };
        let not_running = Err(YamlError::NotRunning);

        assert_eq!(choose("P5", &never), not_running, "no room");
        start(&room);
        for name in ["P2", "Nobody"] {
            assert_eq!(choose(name, &never), not_running, "{name} isn't yours");
        }
        wait_until("loaded", || ready("P1") && needs_yaml()).await;
        assert!(!detail("P1").uses_yaml && !detail("P5").uses_yaml);

        // Cancelled, refused, or the room is gone meanwhile: nothing is written.
        let asked = std::fs::read_to_string(&log.0).unwrap();
        assert_eq!(choose("P5", &|| None), Ok(false));
        assert_eq!(std::fs::read_to_string(&log.0).unwrap(), asked);
        let refused = Err(YamlError::Refused("wrong_name".into()));
        assert_eq!(choose("P5", &|| picked("bad wrong_name")), refused);
        assert!(needs_yaml());
        room.seed_name = "2".into();
        let another = || {
            start(&room);
            picked("1")
        };
        assert_eq!(choose("P5", &another), not_running);
        let closed = || {
            state.runner.lock().unwrap().take();
            picked("1")
        };
        assert_eq!(choose("P5", &closed), not_running);
        assert!(!dir.join("yamls").exists());

        // The same room, restarted meanwhile, as when its port changes: its own slot gets the file.
        room.seed_name = "1".into();
        start(&room);
        let connects = || stats.lock().unwrap().connects.len();
        let before = Mutex::default();
        let restarted = || {
            start(&room);
            let connected = || {
                let runner = state.runner.lock().unwrap();
                let slots = runner.as_ref().unwrap().snapshot().slots;
                slots.iter().all(|s| s.state == ConnState::Connected)
            };
            while !(connected() && ready("P1") && needs_yaml()) {
                std::thread::sleep(Duration::from_millis(10));
            }
            *before.lock().unwrap() = (connects(), log.ops("P1"));
            picked("1")
        };
        assert_eq!(choose("P5", &restarted), Ok(true));
        wait_until("P5's logic", || ready("P5")).await;
        assert!(detail("P5").uses_yaml && ready("P1"));
        let after = (connects(), log.ops("P1"));
        assert_eq!(after, before.into_inner().unwrap(), "left alone");
        let kept = slots::yaml_dir(&dir, "1", "P5").join("slot.yaml");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "1");

        // Refused: the copy and the logic stay. Then it lasts without the original.
        assert_eq!(choose("P5", &|| picked("bad wrong_name")), refused);
        assert!(ready("P5"));
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "1");
        std::fs::remove_file(dir.join("picked.yaml")).unwrap();
        start(&room);
        wait_until("P5's logic again", || ready("P5")).await;
        assert!(detail("P5").uses_yaml);
        // Also known when it gives no logic.
        let source = logic::Source {
            config_dir: dir.clone(),
            ..Default::default()
        };
        *state.runner.lock().unwrap() = Some(RoomRunner::start(&room, "", &dir, source));
        assert!(detail("P5").uses_yaml && !detail("P1").uses_yaml);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_failed_set_up_leaves_the_archipelago_only_proposed() {
        let pc = Computer::new();
        let config = temp_dir("logic-setup-failed");
        let state = AppState::load(config.clone(), config.clone(), pc.places());
        assert_eq!(logic_setup(&state), None);
        let found = pc.appimage("home/Applications/Archipelago_0.6.8.AppImage");
        let in_the_way = pc.file("home/.local/share/Archipelago", b"a file in the way");
        let error = set_up(&state, &found).unwrap_err();
        assert!(matches!(&error, SetupError::WriteFailed(why) if !why.is_empty()));
        assert_eq!(settings::archipelago(&config), None);
        assert!(!logic_setup(&state).unwrap().chosen);

        // The helper can be installed, but the choice can't be saved.
        std::fs::remove_file(in_the_way).unwrap();
        std::fs::create_dir_all(config.join("settings.json")).unwrap();
        for result in [choose(&state, &found), set_up(&state, &found)] {
            assert!(matches!(&result, Err(SetupError::SaveFailed(why)) if !why.is_empty()));
            assert!(!logic_setup(&state).unwrap().chosen);
        }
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
