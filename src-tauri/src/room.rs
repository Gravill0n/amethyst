//! A room: probe it once at setup, then run one connection per player slot (yours full, the others
//! status-only). Hosted rooms connect your slots only and read the others from the WebHost tracker
//! API. Passwords come in as parameters; this module never touches the keyring.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

use crate::ap::datapackage::GameNames;
use crate::ap::net::{self, NetError};
use crate::ap::protocol::ClientMessage;
use crate::ap::session::{HandlerEvent, Session};
use crate::ap::slot::{
    ChatBuffer, ChatEntry, ConnState, HintRow, ItemCount, Outgoing, SLOTLOCK, Shared, SlotConfig,
    SlotStatus, TextLink, hint_cost, jittered, now_ms, spawn_slot, unlock_item,
};
use crate::helper::{Helper, Report, Why, YamlAnswer};
use crate::logic::{LogicHandle, LogicId, Source};
use crate::rooms::{ProbeSlot, Room, RoomId};
use crate::slots;
use crate::webtracker::{self, WebTracker};

/// Concurrent handshakes per room.
const HANDSHAKES: usize = 4;

/// `Say` text limit, as `MultiServer.py` checks it.
const SAY_MAX_CHARS: usize = 2000;

/// Delay before the next tracker API poll: after a success, after a failure.
#[derive(Debug, Clone, Copy)]
pub struct PollEvery {
    pub ok: Duration,
    pub err: Duration,
}

const POLL: PollEvery = PollEvery {
    ok: Duration::from_secs(30),
    err: Duration::from_secs(60),
};

/// Failed polls in a row that raise [`RoomBanner::WebTrackerUnavailable`].
const POLL_FAILURES: u32 = 3;

/// Failed reconnects in a row, on every connection of the room, that make it [`RoomRunner::stuck`].
const STUCK_AFTER: u32 = 3;

/// Serialised as a plain string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum SayError {
    /// The slot is not one of yours, or not connected. Nothing is queued.
    NotConnected,
    /// Empty, not printable, or longer than 2000 characters.
    Invalid,
}

/// What a hint request names: an item (`!hint`) or a location (`!hint_location`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum HintKind {
    Item,
    Location,
}

/// A hint asked by one of your slots, about a name of its own game.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HintRequest {
    pub kind: HintKind,
    pub name: String,
}

/// Why [`RoomRunner::request_hint`] sent nothing. Serialised as a plain string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum HintError {
    /// Not one of your slots.
    UnknownSlot,
    /// The slot is not connected. Nothing is queued.
    NotConnected,
    /// Not an exact item (or location) name of the slot's game, as the server would read it.
    UnknownName,
    /// Fewer hint points than the hint costs.
    NotEnoughPoints,
}

/// Your slot's game's own names, for hint autocomplete.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HintNames {
    pub items: Vec<String>,
    pub locations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoomProbe {
    pub seed_name: String,
    pub team: i64,
    /// Player slots of the probed slot's team, by slot number.
    pub slots: Vec<ProbeSlot>,
}

/// Serialised as `{"kind": "WrongPassword"}` … `{"kind": "Other", "detail": "…"}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum ProbeError {
    WrongPassword,
    UnknownSlot,
    Unreachable,
    Other(String),
}

/// Serialised as a plain string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum RoomBanner {
    /// A slot was refused with `InvalidPassword`.
    PasswordRejected,
    /// The room has a password that couldn't be read. Set by the caller.
    PasswordUnavailable,
    /// The last 3 tracker API polls failed; other players' rows show their last values.
    WebTrackerUnavailable,
}

/// Room news shown beside any banner. Serialised as `{"kind": "PortChanged", "detail": {"server"}}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum RoomNotice {
    /// The room page reported a new port: the room was saved and restarted on `server`.
    PortChanged { server: String },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Overview {
    pub room_id: RoomId,
    /// The saved name.
    pub room_name: String,
    /// The runner's id, new on every (re)start, 0 with none. Chat ids restart per runner.
    pub runner: u64,
    pub seed_name: String,
    pub banner: Option<RoomBanner>,
    /// Set for the runner's lifetime by [`RoomRunner::set_notice`]; the UI may dismiss it.
    pub notice: Option<RoomNotice>,
    /// The room closed: nothing connects until the user opens it again. See [`SlotConfig::sleeps`].
    pub closed: bool,
    /// The slot the room's own chat sends as; null with none of yours.
    pub chat_slot: Option<String>,
    pub slots: Vec<SlotRow>,
    /// Every hint about your slots (as receiver or finder), once each, unfound first, then by
    /// receiver, then by item.
    /// ponytail: re-sent on every emit; a revision-gated pull if it grows.
    pub hints: Vec<HintRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlotRow {
    pub name: String,
    pub game: String,
    pub mine: bool,
    pub state: ConnState,
    pub checked: usize,
    pub total: usize,
    /// `ClientStatus` (0/5/10/20/30), null until known.
    pub goal_status: Option<i64>,
    /// Unix ms of the slot's last item send (self-finds included), null until seen.
    pub last_sent: Option<u64>,
    /// The newest item your slot received; null before any, and for the others' slots.
    pub last_item: Option<ItemCount>,
    /// Your slots' logic; null for the others', and for a [`SLOTLOCK`] slot, which has none.
    pub logic: Option<SlotLogic>,
    /// Null unless one of your slots locks it.
    pub lock: Option<Lock>,
    /// Your slots' hint points and what one hint costs; null for the others'.
    pub hint_points: Option<i64>,
    pub hint_cost: Option<i64>,
    /// See [`is_stuck`]. A locked slot is not.
    pub stuck: bool,
    /// See [`SlotStatus::revision`].
    pub revision: u64,
}

/// What locks a slot: it is not to be played before your [`SLOTLOCK`] slot `by` has its
/// [`unlock_item`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Lock {
    pub by: String,
    /// Whether it has.
    pub open: bool,
}

/// `ClientStatus` GOAL: the slot reached its goal. The server never undoes it.
pub const CLIENT_GOAL: i64 = 30;

/// One slot as the notifications compare it.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotView {
    pub name: String,
    pub game: String,
    pub mine: bool,
    /// Whether you silenced the slot. Never for the others'.
    pub muted: bool,
    /// See [`SlotRow::goal_status`].
    pub goal_status: Option<i64>,
    /// Your slot's hints; None until its first list is read, and for the others'.
    pub hints: Option<Arc<Vec<HintRow>>>,
    /// Names the ids of [`CaughtUp::items`]. Empty until your slot first connects, and for the
    /// others'.
    pub names: GameNames,
    pub logic: LogicView,
}

/// A slot's logic as the notifications compare it.
#[derive(Debug, Clone, PartialEq)]
pub enum LogicView {
    /// The slot has no logic, or is someone else's.
    Unavailable,
    /// Not connected, or the latest report doesn't cover this connection's items yet.
    Behind,
    CaughtUp(CaughtUp),
}

/// The state a caught-up report describes. Right after a reconnect it may still be missing items:
/// a report can fall between two of the replay's.
#[derive(Debug, Clone, PartialEq)]
pub struct CaughtUp {
    /// See [`SlotStatus::epoch`].
    pub epoch: u64,
    /// Missing locations in logic: [`SlotLogic::Ready`]'s `in_logic` is its size.
    pub in_logic: BTreeSet<i64>,
    /// See [`SlotStatus::items`].
    pub items: Arc<Vec<i64>>,
    pub checked: usize,
    /// See [`is_stuck`].
    pub stuck: bool,
    /// Whether another of your slots locks it (see [`Lock`]): then nothing is in logic, and it is
    /// not stuck.
    pub locked: bool,
    /// Whether the slot's goal is in logic.
    pub goal: bool,
    /// What gave the logic.
    pub id: LogicId,
}

/// What makes two hint rows the same hint, in display order (receiver, then item).
pub(crate) fn hint_key(h: &HintRow) -> (&str, &str, &str, &str) {
    (&h.receiving, &h.item, &h.finding, &h.location)
}

/// A slot is stuck when its logic is Ready with 0 checks in it, its goal is not done
/// ([`CLIENT_GOAL`]) and it has locations left. Without a Ready logic, as others' slots, it never is.
pub fn is_stuck(
    logic: Option<&SlotLogic>,
    goal_status: Option<i64>,
    checked: usize,
    total: usize,
) -> bool {
    matches!(logic, Some(SlotLogic::Ready { in_logic: 0, .. }))
        && goal_status != Some(CLIENT_GOAL)
        && checked < total
}

/// Serialised as `{"kind": "Loading"}`, `{"kind": "Ready", "detail": {"in_logic", "goal"}}`,
/// `{"kind": "Unavailable", "detail": {"why", "detail"}}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum SlotLogic {
    Loading,
    Ready {
        /// How many missing locations are in logic.
        in_logic: usize,
        /// Whether the slot's goal is.
        goal: bool,
    },
    /// `detail`: what [`Why`] says it is for this reason, null with none.
    Unavailable {
        why: Why,
        detail: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MissingLocation {
    pub id: i64,
    pub name: String,
    /// Its region in the game's world; null when unknown.
    pub region: Option<Arc<str>>,
    /// Null unless the slot's logic is [`SlotLogic::Ready`].
    pub in_logic: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DoneLocation {
    pub id: i64,
    pub name: String,
    /// See [`MissingLocation::region`].
    pub region: Option<Arc<str>>,
}

/// One of your slots, for its page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlotDetail {
    pub name: String,
    pub game: String,
    pub logic: SlotLogic,
    /// See [`SlotRow::goal_status`].
    pub goal_status: Option<i64>,
    /// Whether the logic takes the game's options from the slot's YAML, since the world can't take
    /// them from the room. False unless the logic is [`SlotLogic::Ready`].
    pub options_from_yaml: bool,
    /// Whether the slot has a YAML of its own for its logic. While that is `Loading`, false.
    pub uses_yaml: bool,
    /// None of its changes gives a notification.
    pub muted: bool,
    /// Received items by name, sorted by name.
    pub items: Vec<ItemCount>,
    /// Missing locations sorted by name.
    pub missing: Vec<MissingLocation>,
    /// Checked locations sorted by name. None of them is in `missing`.
    pub done: Vec<DoneLocation>,
}

/// Connects once as `slot` (status-only), stops at `Connected` and closes.
pub async fn probe(server: &str, password: &str, slot: &str) -> Result<RoomProbe, ProbeError> {
    let mut session = Session::status_only(slot, password, &crate::ap::run_uuid());
    let connected = Notify::new();
    let res = net::run(
        server,
        &mut session,
        None,
        |_, events| {
            if events.contains(&HandlerEvent::Clear) {
                connected.notify_one();
            }
        },
        connected.notified(),
    )
    .await;
    match res {
        Ok(()) => {}
        Err(NetError::Refused(r)) if r.iter().any(|e| e == "InvalidPassword") => {
            return Err(ProbeError::WrongPassword);
        }
        Err(NetError::Refused(r)) if r.iter().any(|e| e == "InvalidSlot") => {
            return Err(ProbeError::UnknownSlot);
        }
        Err(NetError::Refused(r)) => return Err(ProbeError::Other(r.join(", "))),
        Err(NetError::Address(msg)) => return Err(ProbeError::Other(msg)),
        Err(_) => return Err(ProbeError::Unreachable),
    }
    let s = session.slot().expect("Connected sets the slot");
    let slots = s
        .slot_info
        .iter()
        .filter(|(n, info)| {
            info.slot_type & 1 != 0 && s.players.iter().any(|p| p.team == s.team && p.slot == **n)
        })
        .map(|(n, info)| ProbeSlot {
            slot: *n,
            name: info.name.clone(),
            game: info.game.clone(),
        })
        .collect();
    Ok(RoomProbe {
        seed_name: session.seed_name().to_owned(),
        team: s.team,
        slots,
    })
}

/// Non-empty, no control character, at most [`SAY_MAX_CHARS`]: what `MultiServer.py` accepts.
fn say_text_ok(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control) && text.chars().count() <= SAY_MAX_CHARS
}

/// The last runner id handed out (see [`next_runner_id`]).
static NEXT_RUNNER: AtomicU64 = AtomicU64::new(0);

/// A new runner id, never 0 ("no runner"): at least the unix time in ms, so ids stay unique
/// across app restarts too.
fn next_runner_id() -> u64 {
    next_id(&NEXT_RUNNER)
}

/// An id above `last`, the last one handed out, and above the unix time in ms.
pub(crate) fn next_id(last: &AtomicU64) -> u64 {
    last.fetch_max(now_ms(), Ordering::Relaxed);
    last.fetch_add(1, Ordering::Relaxed) + 1
}

/// The connections of one active room.
pub struct RoomRunner {
    /// Unique per runner in this process (see [`Overview::runner`]).
    id: u64,
    room_id: RoomId,
    /// As of the start: a rename, like every edit of the active room, starts a new runner.
    room_name: String,
    seed_name: String,
    /// See [`Source::config_dir`].
    config_dir: PathBuf,
    /// The server this runner connects to (`rooms.json` may hold a newer one).
    server: String,
    /// Each slot and whether it is yours, in the room's order.
    slots: Vec<(ProbeSlot, bool)>,
    /// Hosted: only your slots connect.
    hosted: bool,
    shared: Shared,
    changed: watch::Receiver<()>,
    /// Pings `changed` for runner-level changes ([`Self::set_notice`], [`Self::set_muted`]).
    ping: watch::Sender<()>,
    /// See [`Overview::chat_slot`].
    chat_slot: Option<String>,
    /// Outbound queue of each of your slots' connections.
    outbound: BTreeMap<String, mpsc::UnboundedSender<Outgoing>>,
    chat: watch::Receiver<ChatBuffer>,
    /// Set after [`POLL_FAILURES`] failed tracker polls in a row, cleared by the next success.
    tracker_down: Arc<AtomicBool>,
    notice: Mutex<Option<RoomNotice>>,
    /// Your slots' one helper. It ends once this and the slot tasks are gone. None after
    /// [`Self::stop`], or if no slot is yours.
    helper: Mutex<Option<Helper>>,
    /// Your slots that give no notification, by name.
    muted: Mutex<BTreeSet<String>>,
    tasks: Vec<JoinHandle<()>>,
}

impl RoomRunner {
    /// Spawns one connection per slot of `room` (call inside a tokio runtime). The chat slot (the
    /// room's `known_slot` if it is yours, else your first slot) is spawned first, then your other
    /// slots; the handshake gate is fair, so they connect first. All of yours receive text.
    ///
    /// With `room.web_tracker`, only your slots connect; one task polls the tracker API for the
    /// others. Their rows stay `Connecting` until the first successful poll.
    ///
    /// `logic` starts the helper once one of your slots connects.
    pub fn start(room: &Room, password: &str, cache_dir: &Path, logic: Source) -> Self {
        Self::start_with(room, password, cache_dir, logic, POLL, jittered)
    }

    /// [`Self::start`] with the tracker poll intervals and the reconnect delay given.
    pub(crate) fn start_with(
        room: &Room,
        password: &str,
        cache_dir: &Path,
        logic: Source,
        every: PollEvery,
        delay: fn(u32) -> Duration,
    ) -> Self {
        let slots: Vec<(ProbeSlot, bool)> = room
            .slots
            .iter()
            .map(|s| (s.clone(), room.my_slots.contains(&s.name)))
            .collect();
        let shared: Shared = Arc::new(Mutex::new(
            slots
                .iter()
                .map(|(s, _)| (s.name.clone(), SlotStatus::default()))
                .collect(),
        ));
        let helper = (slots.iter().any(|(_, mine)| *mine)).then(|| Helper::new(logic.command));
        let (tx, changed) = watch::channel(());
        // Hosted rooms with a room page: their port can be refreshed (see `app::refresh_port`).
        let refreshable = room
            .web_tracker
            .as_ref()
            .is_some_and(|t| t.room_id.is_some());
        let gate = Arc::new(Semaphore::new(HANDSHAKES));
        let chat_name = slots
            .iter()
            .find(|(s, mine)| *mine && s.name == room.known_slot)
            .or_else(|| slots.iter().find(|(_, mine)| *mine))
            .map(|(s, _)| s.name.clone());
        let my_numbers: std::collections::BTreeSet<i64> = slots
            .iter()
            .filter(|(_, m)| *m)
            .map(|(s, _)| s.slot)
            .collect();
        let mut names: Vec<String> = (slots.iter())
            .filter(|(_, mine)| *mine)
            .map(|(s, _)| s.name.clone())
            .collect();
        names.sort_by_key(|n| chat_name.as_ref() != Some(n));
        let text_order: Arc<[String]> = names.into();
        let (chat_tx, chat) = watch::channel(ChatBuffer::default());
        let mut outbound_txs = BTreeMap::new();
        let mut order: Vec<_> = slots
            .iter()
            .filter(|(_, mine)| *mine || room.web_tracker.is_none())
            .collect();
        order.sort_by_key(|(s, mine)| (chat_name.as_ref() != Some(&s.name), !mine));
        let mut tasks: Vec<_> = order
            .into_iter()
            .map(|(s, mine)| {
                let (out_tx, outbound) = mpsc::unbounded_channel();
                let logic = helper.as_ref().filter(|_| *mine).map(|helper| {
                    let yamls = slots::yaml_dir(&logic.config_dir, &room.seed_name, &s.name);
                    LogicHandle::new(helper, &s.name, yamls)
                });
                if let Some(logic) = &logic {
                    // What is missing on this computer shows before the slot connects.
                    let first = logic.reports().borrow().clone();
                    let mut map = shared.lock().unwrap();
                    map.entry(s.name.clone()).or_default().logic = first;
                    outbound_txs.insert(s.name.clone(), out_tx);
                }
                let text = mine.then(|| TextLink {
                    mine: my_numbers.clone(),
                    order: text_order.clone(),
                    chat: chat_tx.clone(),
                });
                let cfg = SlotConfig {
                    server: room.server.clone(),
                    name: s.name.clone(),
                    password: password.to_owned(),
                    full: *mine,
                    cache_dir: cache_dir.to_owned(),
                    seed_name: room.seed_name.clone(),
                    retry_invalid_slot: refreshable,
                    sleeps: room.sleeps(),
                    text,
                    outbound: mine.then_some(outbound),
                    logic,
                };
                spawn_slot(
                    cfg,
                    shared.clone(),
                    tx.clone(),
                    gate.clone(),
                    std::future::pending(),
                    delay,
                )
            })
            .collect();
        let tracker_down = Arc::new(AtomicBool::new(false));
        if let Some(t) = &room.web_tracker {
            let others = slots
                .iter()
                .filter(|(_, mine)| !mine)
                .map(|(s, _)| (s.slot, s.name.clone()))
                .collect();
            tasks.push(tokio::spawn(poll_tracker(
                t.clone(),
                room.team,
                others,
                shared.clone(),
                tx.clone(),
                tracker_down.clone(),
                every,
            )));
        }
        RoomRunner {
            id: next_runner_id(),
            room_id: room.id.clone(),
            room_name: room.name.clone(),
            seed_name: room.seed_name.clone(),
            config_dir: logic.config_dir,
            server: room.server.clone(),
            slots,
            hosted: room.web_tracker.is_some(),
            shared,
            changed,
            ping: tx,
            chat_slot: chat_name,
            outbound: outbound_txs,
            chat,
            tracker_down,
            notice: Mutex::new(None),
            helper: Mutex::new(helper),
            muted: Mutex::default(),
            tasks,
        }
    }

    /// Shown in every later [`Self::snapshot`]; pings [`Self::subscribe`] so it is emitted at once.
    pub fn set_notice(&self, notice: RoomNotice) {
        *self.notice.lock().unwrap() = Some(notice);
        self.ping.send_replace(());
    }

    /// Silences your slot `name` from now on, or not, without a reconnect. Pings
    /// [`Self::subscribe`], like [`Self::set_notice`].
    pub fn set_muted(&self, name: &str, muted: bool) {
        let mut set = self.muted.lock().unwrap();
        if muted {
            set.insert(name.to_owned());
        } else {
            set.remove(name);
        }
        drop(set);
        self.ping.send_replace(());
    }

    fn muted(&self, name: &str) -> bool {
        self.muted.lock().unwrap().contains(name)
    }

    /// Starts the helper again, on what is set up now, and loads every slot again (see
    /// [`Helper::retry`]). No connection is touched.
    pub fn retry_logic(&self) {
        if let Some(helper) = self.helper.lock().unwrap().as_ref() {
            helper.retry();
        }
    }

    /// Loads your slot `name`'s logic with the YAML `file`, kept from now on (see
    /// [`Helper::choose_yaml`]). None after [`Self::stop`].
    pub fn choose_yaml(&self, name: &str, file: String) -> Option<YamlAnswer> {
        let helper = self.helper.lock().unwrap();
        Some(helper.as_ref()?.choose_yaml(name, file))
    }

    /// Where the YAML of your slot `name` is kept; None for the others' slots.
    pub fn yaml_dir(&self, name: &str) -> Option<PathBuf> {
        (self.outbound.contains_key(name))
            .then(|| slots::yaml_dir(&self.config_dir, &self.seed_name, name))
    }

    /// The server this runner was started with.
    pub fn server(&self) -> &str {
        &self.server
    }

    /// True when every slot this runner connects (yours only, for a hosted room) has failed
    /// [`STUCK_AFTER`] times in a row and is retrying (reconnecting, or connecting again). False
    /// with no connection at all.
    pub fn stuck(&self) -> bool {
        let map = self.shared.lock().unwrap();
        let states: Vec<_> = self
            .slots
            .iter()
            .filter(|(_, mine)| *mine || !self.hosted)
            .map(|(s, _)| map.get(&s.name))
            .collect();
        !states.is_empty()
            && states.iter().all(|st| {
                st.is_some_and(|st| {
                    let done = matches!(st.state, ConnState::Refused(_) | ConnState::Closed);
                    st.failures >= STUCK_AFTER && !done
                })
            })
    }

    /// Closes every connection and ends the helper. Idempotent; dropping the runner does the same.
    pub fn stop(&self) {
        self.helper.lock().unwrap().take();
        for t in &self.tasks {
            t.abort();
        }
    }

    /// Changes whenever any slot's status does.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.clone()
    }

    /// Sends `text` as `Say` on your slot `slot`'s own connection, which must be `Connected`.
    pub fn say(&self, slot: &str, text: &str) -> Result<(), SayError> {
        let text = text.trim();
        if !say_text_ok(text) {
            return Err(SayError::Invalid);
        }
        self.say_on(slot, text)
            .then_some(())
            .ok_or(SayError::NotConnected)
    }

    /// Queues `Say` on your slot `name`'s connection, tagged with its epoch. False when it is not
    /// `Connected` (nothing queued).
    fn say_on(&self, name: &str, text: &str) -> bool {
        let Some(tx) = self.outbound.get(name) else {
            return false;
        };
        let epoch = self
            .shared
            .lock()
            .unwrap()
            .get(name)
            .filter(|s| s.state == ConnState::Connected)
            .map(|s| s.epoch);
        epoch.is_some_and(|epoch| {
            tx.send((epoch, ClientMessage::Say { text: text.into() }))
                .is_ok()
        })
    }

    /// Sends `!hint <name>` (or `!hint_location <name>`) on your slot `slot`'s own connection.
    /// The server answers in the chat, which whoever asked from the hints page may not be reading, so
    /// what it would only explain there is refused here: the name must be exactly one of the slot's
    /// game's item (or location) names and the slot must afford the hint. Success shows as a new hint
    /// in the slot's [`SlotStatus::hints`].
    pub fn request_hint(&self, slot: &str, req: &HintRequest) -> Result<(), HintError> {
        if !self.outbound.contains_key(slot) {
            return Err(HintError::UnknownSlot);
        }
        let st = self
            .shared
            .lock()
            .unwrap()
            .get(slot)
            .cloned()
            .unwrap_or_default();
        if st.state != ConnState::Connected {
            return Err(HintError::NotConnected);
        }
        let (command, names) = match req.kind {
            HintKind::Item => ("!hint", st.names.item_names()),
            HintKind::Location => ("!hint_location", st.names.location_names()),
        };
        let name = req.name.as_str();
        let text = format!("{command} {name}");
        // MultiServer reads an all-digit argument as an id and drops leading whitespace.
        if names.binary_search_by(|n| n.as_str().cmp(name)).is_err()
            || name.trim() != name
            || name.chars().all(char::is_numeric)
            || !say_text_ok(&text)
        {
            return Err(HintError::UnknownName);
        }
        if st.hint_points < hint_cost(st.hint_cost_pct, st.total) {
            return Err(HintError::NotEnoughPoints);
        }
        self.say_on(slot, &text)
            .then_some(())
            .ok_or(HintError::NotConnected)
    }

    /// The chat buffer, oldest line first.
    pub fn chat(&self) -> Vec<ChatEntry> {
        self.chat.borrow().since(0)
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// Changes whenever a chat line arrives, or is about one more of your slots.
    pub fn subscribe_chat(&self) -> watch::Receiver<ChatBuffer> {
        self.chat.clone()
    }

    pub fn snapshot(&self) -> Overview {
        let map = self.shared.lock().unwrap();
        let mut locks = self.locks(&map);
        let mut hints: Vec<HintRow> = Vec::new();
        let slots: Vec<SlotRow> = self
            .slots
            .iter()
            .map(|(s, mine)| {
                let st = map.get(&s.name).cloned().unwrap_or_default();
                let logic = (*mine && s.game != SLOTLOCK).then(|| slot_logic(&st));
                let lock = locks.remove(&s.name);
                if *mine {
                    hints.extend(st.hints.iter().cloned());
                }
                SlotRow {
                    stuck: lock.as_ref().is_none_or(|l| l.open)
                        && is_stuck(logic.as_ref(), st.goal_status, st.checked, st.total),
                    lock,
                    hint_points: mine.then_some(st.hint_points),
                    hint_cost: mine.then(|| hint_cost(st.hint_cost_pct, st.total)),
                    name: s.name.clone(),
                    game: s.game.clone(),
                    mine: *mine,
                    state: st.state,
                    checked: st.checked,
                    total: st.total,
                    goal_status: st.goal_status,
                    last_sent: st.last_sent,
                    last_item: (st.counts.values().filter(|_| *mine))
                        .max_by_key(|c| c.index)
                        .cloned(),
                    revision: st.revision,
                    logic,
                }
            })
            .collect();
        // A hint between two of your slots is in both lists: keep one, found if either is.
        hints.sort_by(|a, b| hint_key(a).cmp(&hint_key(b)).then(b.found.cmp(&a.found)));
        hints.dedup_by(|a, b| hint_key(a) == hint_key(b));
        hints.sort_by_key(|h| h.found);
        let rejected = slots.iter().any(
            |r| matches!(&r.state, ConnState::Refused(e) if e.iter().any(|e| e == "InvalidPassword")),
        );
        let banner = if rejected {
            Some(RoomBanner::PasswordRejected)
        } else {
            self.tracker_down
                .load(Ordering::Relaxed)
                .then_some(RoomBanner::WebTrackerUnavailable)
        };
        Overview {
            room_id: self.room_id.clone(),
            room_name: self.room_name.clone(),
            runner: self.id,
            seed_name: self.seed_name.clone(),
            banner,
            notice: self.notice.lock().unwrap().clone(),
            closed: is_closed((slots.iter().filter(|r| r.mine || !self.hosted)).map(|r| &r.state)),
            chat_slot: self.chat_slot.clone(),
            slots,
            hints,
        }
    }

    /// Every slot of the room, for `notify::Notifier`.
    pub fn views(&self) -> Vec<SlotView> {
        let map = self.shared.lock().unwrap();
        let locks = self.locks(&map);
        // Until your SlotLock slot says what it locks, a locked slot would look open.
        let locks_unknown = self.slots.iter().any(|(s, mine)| {
            *mine
                && s.game == SLOTLOCK
                && map.get(&s.name).is_none_or(|st| {
                    st.locks.is_none() && !matches!(st.state, ConnState::Refused(_))
                })
        });
        self.slots
            .iter()
            .map(|(s, mine)| {
                let st = map.get(&s.name);
                let locked = locks.get(&s.name).is_some_and(|l| !l.open);
                SlotView {
                    name: s.name.clone(),
                    game: s.game.clone(),
                    mine: *mine,
                    muted: *mine && self.muted(&s.name),
                    goal_status: st.and_then(|st| st.goal_status),
                    hints: st
                        .filter(|st| *mine && st.hints_read)
                        .map(|st| st.hints.clone()),
                    names: st
                        .filter(|_| *mine)
                        .map(|st| st.names.clone())
                        .unwrap_or_default(),
                    logic: match st.filter(|_| *mine && s.game != SLOTLOCK).map(logic_view) {
                        None => LogicView::Unavailable,
                        Some(LogicView::CaughtUp(_)) if locks_unknown => LogicView::Behind,
                        Some(LogicView::CaughtUp(l)) if locked => LogicView::CaughtUp(CaughtUp {
                            in_logic: BTreeSet::new(),
                            stuck: false,
                            locked,
                            goal: false,
                            ..l
                        }),
                        Some(logic) => logic,
                    },
                }
            })
            .collect()
    }

    /// What your [`SLOTLOCK`] slots lock, by slot. With two of them on one slot, it is open once both
    /// are.
    fn locks(&self, map: &BTreeMap<String, SlotStatus>) -> BTreeMap<String, Lock> {
        let mut locks = BTreeMap::new();
        for (by, st) in self.slots.iter().filter_map(|(s, mine)| {
            let st = map.get(&s.name).filter(|_| *mine)?;
            Some((&s.name, st))
        }) {
            for slot in st.locks.iter().flat_map(|l| l.iter()) {
                let open = st.counts.contains_key(&unlock_item(slot));
                if !open || !locks.contains_key(slot) {
                    let by = by.clone();
                    locks.insert(slot.clone(), Lock { by, open });
                }
            }
        }
        locks
    }

    /// Your slot `slot`'s game's item and location names; None for others' slots.
    pub fn hint_names(&self, slot: &str) -> Option<HintNames> {
        if !self.outbound.contains_key(slot) {
            return None;
        }
        let names = self.shared.lock().unwrap().get(slot)?.names.clone();
        Some(HintNames {
            items: names.item_names(),
            locations: names.location_names(),
        })
    }
}

/// Whether the room closed, from the states of the slots it connects.
fn is_closed<'a>(mut states: impl Iterator<Item = &'a ConnState> + Clone) -> bool {
    (states.clone()).any(|s| *s == ConnState::Closed)
        && states.all(|s| matches!(s, ConnState::Closed | ConnState::Refused(_)))
}

/// Your slot's logic, from its status.
fn slot_logic(st: &SlotStatus) -> SlotLogic {
    match &st.logic {
        Report::Loading => SlotLogic::Loading,
        Report::Ready { in_logic, goal, .. } => SlotLogic::Ready {
            in_logic: st.missing.intersection(in_logic).count(),
            goal: *goal,
        },
        Report::Failed { why, detail } => SlotLogic::Unavailable {
            why: *why,
            detail: detail.clone(),
        },
    }
}

/// Your slot's logic for [`RoomRunner::views`].
fn logic_view(st: &SlotStatus) -> LogicView {
    match &st.logic {
        Report::Failed { .. } => LogicView::Unavailable,
        Report::Ready {
            epoch,
            items,
            in_logic,
            goal,
            world,
        } if st.state == ConnState::Connected && (*epoch, *items) == (st.epoch, st.items.len()) => {
            LogicView::CaughtUp(CaughtUp {
                epoch: st.epoch,
                in_logic: st.missing.intersection(in_logic).copied().collect(),
                items: st.items.clone(),
                checked: st.checked,
                stuck: is_stuck(Some(&slot_logic(st)), st.goal_status, st.checked, st.total),
                locked: false,
                goal: *goal,
                id: LogicId::from(&**world),
            })
        }
        _ => LogicView::Behind,
    }
}

impl RoomRunner {
    /// Your slot `name`'s page; None for the others' slots.
    pub fn slot_detail(&self, name: &str) -> Option<SlotDetail> {
        let (slot, _) = self
            .slots
            .iter()
            .find(|(s, mine)| *mine && s.name == name)?;
        let st = self
            .shared
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .unwrap_or_default();
        let ready = match &st.logic {
            Report::Ready {
                in_logic, world, ..
            } => Some((in_logic, &world.regions)),
            _ => None,
        };
        let region = |id: &i64| ready.and_then(|(_, regions)| regions.get(id).cloned());
        let mut missing: Vec<MissingLocation> = st
            .missing
            .iter()
            .map(|&id| MissingLocation {
                id,
                name: st.names.location_name(id),
                region: region(&id),
                in_logic: ready.map(|(in_logic, _)| in_logic.contains(&id)),
            })
            .collect();
        missing.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        let mut done: Vec<DoneLocation> = (st.done.iter())
            .map(|&id| DoneLocation {
                id,
                name: st.names.location_name(id),
                region: region(&id),
            })
            .collect();
        done.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        Some(SlotDetail {
            name: name.to_owned(),
            game: slot.game.clone(),
            logic: slot_logic(&st),
            goal_status: st.goal_status,
            options_from_yaml: matches!(&st.logic, Report::Ready { world, .. } if !world.restores_options),
            uses_yaml: match &st.logic {
                Report::Loading => false,
                Report::Ready { world, .. } => world.yaml_digest.is_some(),
                Report::Failed { .. } => {
                    (self.yaml_dir(name)).is_some_and(|dir| dir.join("slot.yaml").is_file())
                }
            },
            muted: self.muted(name),
            items: st.counts.values().cloned().collect(),
            missing,
            done,
        })
    }
}

/// Reads totals once (retrying until they come), then checked counts every `every.ok` (`every.err`
/// after a failure), into the rows of `others` (`(slot number, name)`, of `team`). Goal status is
/// left to the full connections' data storage reads. Ends once the room closed.
async fn poll_tracker(
    t: WebTracker,
    team: i64,
    others: Vec<(i64, String)>,
    shared: Shared,
    changed: watch::Sender<()>,
    down: Arc<AtomicBool>,
    every: PollEvery,
) {
    let mut totals = None;
    let mut failures = 0;
    loop {
        if totals.is_none() {
            totals = webtracker::fetch_totals(&t).await.ok();
        }
        let checked = match &totals {
            Some(_) => webtracker::fetch_checked(&t).await.ok(),
            None => None,
        };
        let ok = if let (Some(totals), Some(checked)) = (&totals, checked) {
            let now = now_ms();
            let mut map = shared.lock().unwrap();
            for (n, name) in &others {
                let Some(row) = map.get_mut(name) else {
                    continue;
                };
                if let Some(&c) = checked.get(&(team, *n)) {
                    row.checked = c;
                }
                if let Some(&total) = totals.get(&(team, *n)) {
                    row.total = total;
                }
                row.state = ConnState::WebTracker { updated_at: now };
            }
            drop(map);
            failures = 0;
            down.store(false, Ordering::Relaxed);
            changed.send_replace(());
            true
        } else {
            failures += 1;
            if failures == POLL_FAILURES {
                down.store(true, Ordering::Relaxed);
                changed.send_replace(());
            }
            false
        };
        tokio::time::sleep(if ok { every.ok } else { every.err }).await;
        let closed = {
            let map = shared.lock().unwrap();
            let yours = (map.iter()).filter(|(name, _)| !others.iter().any(|(_, n)| n == *name));
            is_closed(yours.map(|(_, s)| &s.state))
        };
        if closed {
            return;
        }
    }
}

impl Drop for RoomRunner {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ap::slot::tests::{data_package, room_info};
    use crate::helper::World;
    use crate::helper::tests::{Log, command};
    use crate::notify::{Locale, Notifier};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    #[test]
    fn runner_ids_grow_and_start_from_the_clock() {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let (a, b) = (next_runner_id(), next_runner_id());
        assert!(a >= before, "{a} < {before}");
        assert!(b > a);
        assert!(b < 1 << 53, "safe as a JS number");
    }

    #[derive(Default, Debug)]
    pub(crate) struct Stats {
        /// Accepted connections not yet answered Connected/refused.
        handshaking: usize,
        max_handshaking: usize,
        pub(crate) open: usize,
        /// `(name, items_handling)` of every Connect.
        pub(crate) connects: Vec<(String, i64)>,
        /// `(name, tags)` of every Connect.
        tags: Vec<(String, Value)>,
        /// `(name, text)` of every Say.
        says: Vec<(String, String)>,
        /// Sends a frame to the slot's latest connection; `null` closes it.
        push: BTreeMap<String, mpsc::UnboundedSender<Value>>,
    }

    /// Team 0: P1..P5 play, slot 6 is a group. Team 1 has the same players. The fake helper has no
    /// logic for P4 and P5's games.
    fn slot_info() -> Value {
        let mut m = serde_json::Map::new();
        for n in 1..=5 {
            let game = match n {
                4 => "No World",
                5 => "No Yaml",
                _ => "Pokemon Emerald",
            };
            m.insert(
                n.to_string(),
                json!({"name": format!("P{n}"), "game": game, "type": 1}),
            );
        }
        m.insert(
            "6".into(),
            json!({"name": "Group", "game": "Pokemon Emerald", "type": 2}),
        );
        Value::Object(m)
    }

    /// P3 connected before P2 took its alias.
    fn players_seen_by(name: &str) -> Value {
        let mut v = players();
        if name != "P3" {
            v[1]["alias"] = "Bee".into();
        }
        v
    }

    fn players() -> Value {
        let mut v: Vec<Value> = (1..=6)
            .map(|n| json!({"team": 0, "slot": n, "alias": format!("P{n}"), "name": format!("P{n}")}))
            .collect();
        v.push(json!({"team": 1, "slot": 1, "alias": "T1", "name": "P1"}));
        Value::Array(v)
    }

    /// Mock AP server: answers GetDataPackage, Get, and Connect (after `delay`, refused with
    /// `refuse(name)` if some), Connected with items Potion, Potion, Badge from P2.
    pub(crate) async fn mock(
        delay: Duration,
        refuse: fn(&str) -> Option<&'static str>,
    ) -> (String, Arc<Mutex<Stats>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("ws://{}", listener.local_addr().unwrap());
        let stats = Arc::new(Mutex::new(Stats::default()));
        let st = stats.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                {
                    let mut s = st.lock().unwrap();
                    s.open += 1;
                    s.handshaking += 1;
                    s.max_handshaking = s.max_handshaking.max(s.handshaking);
                }
                let st = st.clone();
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                    let mut me = String::new();
                    let (push, mut pushed) = mpsc::unbounded_channel::<Value>();
                    ws.send(Message::text(json!([room_info()]).to_string()))
                        .await
                        .unwrap();
                    loop {
                        let t = tokio::select! {
                            m = ws.next() => match m {
                                Some(Ok(Message::Text(t))) => t,
                                _ => break,
                            },
                            Some(frame) = pushed.recv() => {
                                if frame.is_null() {
                                    let _ = ws.close(None).await;
                                    break;
                                }
                                let _ = ws.send(Message::text(frame.to_string())).await;
                                continue;
                            }
                        };
                        let packets: Vec<Value> = serde_json::from_str(t.as_str()).unwrap();
                        for p in packets {
                            let reply = match p["cmd"].as_str().unwrap() {
                                "GetDataPackage" => json!([data_package()]),
                                // Keys the server doesn't have; `_read_` ones are left out.
                                "Get" => {
                                    let keys: serde_json::Map<_, _> = p["keys"]
                                        .as_array()
                                        .unwrap()
                                        .iter()
                                        .map(|k| k.as_str().unwrap())
                                        .filter(|k| !k.starts_with("_read_"))
                                        .map(|k| (k.to_owned(), Value::Null))
                                        .collect();
                                    json!([{"cmd": "Retrieved", "keys": keys}])
                                }
                                "Say" => {
                                    let text = p["text"].as_str().unwrap().to_owned();
                                    st.lock().unwrap().says.push((me.clone(), text));
                                    continue;
                                }
                                "Connect" => {
                                    let name = p["name"].as_str().unwrap().to_owned();
                                    me = name.clone();
                                    let handling = p["items_handling"].as_i64().unwrap();
                                    {
                                        let mut s = st.lock().unwrap();
                                        s.connects.push((name.clone(), handling));
                                        s.tags.push((name.clone(), p["tags"].clone()));
                                        s.push.insert(name.clone(), push.clone());
                                    }
                                    tokio::time::sleep(delay).await;
                                    st.lock().unwrap().handshaking -= 1;
                                    match refuse(&name) {
                                        Some(e) => {
                                            json!([{"cmd": "ConnectionRefused", "errors": [e]}])
                                        }
                                        None => connected(&name),
                                    }
                                }
                                _ => continue,
                            };
                            let _ = ws.send(Message::text(reply.to_string())).await;
                        }
                    }
                    st.lock().unwrap().open -= 1;
                });
            }
        });
        (addr, stats)
    }

    fn connected(name: &str) -> Value {
        let slot: i64 = name.trim_start_matches('P').parse().unwrap();
        json!([
            {"cmd": "Connected", "team": 0, "slot": slot, "players": players_seen_by(name),
             "checked_locations": [1, 2], "missing_locations": [3, 4], "slot_info": slot_info()},
            {"cmd": "ReceivedItems", "index": 0,
             "items": [{"item": 13, "location": 9, "player": 2},
                {"item": 13, "location": 10, "player": 2},
                {"item": 20, "location": 11, "player": 2}]}
        ])
    }

    pub(crate) fn room(server: &str, mine: &[&str]) -> Room {
        Room {
            id: "r1".into(),
            name: "Weekly".into(),
            server: server.into(),
            has_password: false,
            known_slot: "P1".into(),
            seed_name: "1".into(),
            my_slots: mine.iter().map(|s| s.to_string()).collect(),
            slots: (1..=5)
                .map(|n| ProbeSlot {
                    slot: n,
                    name: format!("P{n}"),
                    game: "Pokemon Emerald".into(),
                })
                .collect(),
            web_tracker: None,
            team: 0,
        }
    }

    /// Writes `name`'s goal status as a data storage read does.
    pub(crate) fn set_goal_status(runner: &RoomRunner, name: &str, status: Option<i64>) {
        let mut map = runner.shared.lock().unwrap();
        map.get_mut(name).unwrap().goal_status = status;
        drop(map);
        runner.ping.send_replace(());
    }

    /// Gives your slot `name` one unfound hint per location, as a data storage read does.
    pub(crate) fn set_hints(runner: &RoomRunner, name: &str, locations: &[&str]) {
        let hints = locations.iter().map(|location| HintRow {
            location: (*location).to_owned(),
            ..hint_row(name, "P5", "Potion", false)
        });
        let mut map = runner.shared.lock().unwrap();
        let st = map.get_mut(name).unwrap();
        (st.hints, st.hints_read) = (Arc::new(hints.collect()), true);
        drop(map);
        runner.ping.send_replace(());
    }

    const STATIC: &str = "/api/static_tracker/FakeTracker";
    const LIVE: &str = "/api/tracker/FakeTracker";

    /// Hosted variant of [`room`], reading the tracker API at `base`.
    pub(crate) fn hosted(server: &str, base: &str, mine: &[&str]) -> Room {
        Room {
            web_tracker: Some(WebTracker {
                base: base.into(),
                room_id: None,
                tracker_id: "FakeTracker".into(),
            }),
            ..room(server, mine)
        }
    }

    /// Team 0 slot n has 100·n locations; team 1 is there to be ignored.
    fn totals_body() -> String {
        let mut v: Vec<Value> = (1..=5)
            .map(|n| json!({"team": 0, "player": n, "total_locations": 100 * n}))
            .collect();
        v.push(json!({"team": 1, "player": 2, "total_locations": 7}));
        json!({"player_locations_total": v}).to_string()
    }

    /// Team 0 slot n has checked k·n locations; every player_status says goal (ignored).
    fn checked_body(k: usize) -> String {
        let mut v: Vec<Value> = (1..=5usize)
            .map(|n| json!({"team": 0, "player": n, "locations": vec![0; k * n]}))
            .collect();
        v.push(json!({"team": 1, "player": 2, "locations": [1, 2, 3]}));
        let status: Vec<Value> = (1..=5)
            .map(|n| json!({"team": 0, "player": n, "status": 30}))
            .collect();
        json!({"player_checks_done": v, "player_status": status}).to_string()
    }

    fn updated_at(r: &SlotRow) -> Option<u64> {
        match r.state {
            ConnState::WebTracker { updated_at } => Some(updated_at),
            _ => None,
        }
    }

    fn requests(http: &crate::webtracker::tests::Mock, path: &str) -> usize {
        http.seen().iter().filter(|p| *p == path).count()
    }

    pub(crate) fn cache_dir(name: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d =
            std::env::temp_dir().join(format!("amethyst-room-{}-{n}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    pub(crate) async fn wait_until(what: &str, ok: impl Fn() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timed out: {what}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn probe_lists_player_slots_of_the_team() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let p = probe(&addr, "", "P2").await.unwrap();
        assert_eq!(p.seed_name, "1");
        assert_eq!(p.team, 0);
        let names: Vec<_> = p.slots.iter().map(|s| (s.slot, s.name.as_str())).collect();
        assert_eq!(
            names,
            [(1, "P1"), (2, "P2"), (3, "P3"), (4, "P4"), (5, "P5")]
        );
        assert_eq!(p.slots[0].game, "Pokemon Emerald");
        assert_eq!(stats.lock().unwrap().connects, [("P2".to_owned(), 0)]);
        wait_until("probe closes", || stats.lock().unwrap().open == 0).await;
    }

    #[tokio::test]
    async fn probe_maps_refusals() {
        let (addr, _) = mock(Duration::ZERO, |name| match name {
            "Nobody" => Some("InvalidSlot"),
            "Locked" => Some("InvalidPassword"),
            _ => Some("InvalidGame"),
        })
        .await;
        assert_eq!(
            probe(&addr, "x", "Nobody").await,
            Err(ProbeError::UnknownSlot)
        );
        assert_eq!(
            probe(&addr, "x", "Locked").await,
            Err(ProbeError::WrongPassword)
        );
        assert_eq!(
            probe(&addr, "x", "P1").await,
            Err(ProbeError::Other("InvalidGame".into()))
        );
    }

    #[tokio::test]
    async fn probe_of_a_closed_port_is_unreachable() {
        let addr = format!("ws://{}", crate::webtracker::tests::closed_port().await);
        let got = tokio::time::timeout(Duration::from_secs(10), probe(&addr, "", "P1")).await;
        assert_eq!(got.expect("probe ends"), Err(ProbeError::Unreachable));
    }

    #[tokio::test]
    async fn start_opens_one_connection_per_slot_four_handshakes_at_a_time() {
        let (addr, stats) = mock(Duration::from_millis(100), |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1", "P3"]),
            "",
            &cache_dir("start"),
            Default::default(),
        );
        let mut changed = runner.subscribe();
        wait_until("all connected", || {
            runner
                .snapshot()
                .slots
                .iter()
                .all(|r| r.state == ConnState::Connected)
        })
        .await;
        assert!(changed.has_changed().unwrap());
        changed.borrow_and_update();
        {
            let s = stats.lock().unwrap();
            assert_eq!(s.max_handshaking, HANDSHAKES, "{s:?}");
            let mut connects = s.connects.clone();
            connects.sort();
            let expected: Vec<(String, i64)> =
                [("P1", 7), ("P2", 0), ("P3", 7), ("P4", 0), ("P5", 0)]
                    .iter()
                    .map(|(n, h)| (n.to_string(), *h))
                    .collect();
            assert_eq!(connects, expected);
            assert_eq!(s.open, 5);
        }
        // known_slot P1 is yours: it is the chat slot.
        assert_eq!(runner.snapshot().chat_slot.as_deref(), Some("P1"));
        runner.stop();
        runner.stop(); // idempotent
        wait_until("all closed", || stats.lock().unwrap().open == 0).await;
    }

    #[tokio::test]
    async fn dropping_the_runner_closes_its_connections() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1"]),
            "",
            &cache_dir("drop"),
            Default::default(),
        );
        wait_until("all open", || stats.lock().unwrap().connects.len() == 5).await;
        drop(runner);
        wait_until("all closed", || stats.lock().unwrap().open == 0).await;
    }

    #[tokio::test]
    async fn snapshot_rows_and_password_banner() {
        let (addr, _) = mock(Duration::ZERO, |name| {
            (name == "P5").then_some("InvalidPassword")
        })
        .await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1"]),
            "pw",
            &cache_dir("snapshot"),
            Default::default(),
        );
        wait_until("settled", || {
            let o = runner.snapshot();
            o.slots[..4].iter().all(|r| r.state == ConnState::Connected)
                && matches!(o.slots[4].state, ConnState::Refused(_))
        })
        .await;
        let o = runner.snapshot();
        runner.stop();
        assert_eq!((o.room_id.as_str(), o.seed_name.as_str()), ("r1", "1"));
        assert_eq!(o.room_name, "Weekly");
        assert_eq!(o.banner, Some(RoomBanner::PasswordRejected));
        let p1 = &o.slots[0];
        assert_eq!(
            (p1.name.as_str(), p1.game.as_str(), p1.mine),
            ("P1", "Pokemon Emerald", true)
        );
        assert_eq!((p1.checked, p1.total, p1.goal_status), (2, 4, None));
        let badge = ItemCount {
            name: "Badge".into(),
            count: 1,
            index: 2,
            sender: Some("P2".into()),
            flags: 0,
            time: None,
        };
        assert_eq!(p1.last_item, Some(badge));
        let p2 = &o.slots[1];
        assert!(!p2.mine);
        assert_eq!((p2.checked, p2.total), (2, 4));
        assert_eq!(p2.last_item, None, "someone else's");
    }

    #[tokio::test]
    async fn views_carry_every_slot_and_its_goal_status() {
        let runner = RoomRunner::start(
            &room("ws://127.0.0.1:1", &["P1"]),
            "",
            &cache_dir("views"),
            Default::default(),
        );
        set_goal_status(&runner, "P2", Some(CLIENT_GOAL));
        let views = runner.views();
        let rows: Vec<_> = views
            .iter()
            .map(|v| (v.name.as_str(), v.mine, v.goal_status))
            .collect();
        assert_eq!(
            rows,
            [
                ("P1", true, None),
                ("P2", false, Some(30)),
                ("P3", false, None),
                ("P4", false, None),
                ("P5", false, None),
            ]
        );
    }

    #[tokio::test]
    async fn views_carry_your_slots_hints_once_read() {
        let runner = RoomRunner::start(
            &room("ws://127.0.0.1:1", &["P1", "P2"]),
            "",
            &cache_dir("views-hints"),
            Default::default(),
        );
        let row = hint_row("P1", "P4", "Badge", false);
        {
            let mut map = runner.shared.lock().unwrap();
            for name in ["P1", "P3"] {
                let st = map.get_mut(name).unwrap();
                (st.hints, st.hints_read) = (Arc::new(vec![row.clone()]), true);
            }
        }
        let hints: Vec<_> = runner.views().into_iter().map(|v| v.hints).collect();
        // P2 is yours but not read yet; P3 is not yours.
        assert_eq!(hints, [Some(Arc::new(vec![row])), None, None, None, None]);
    }

    const NO_ARCHIPELAGO: SlotLogic = SlotLogic::Unavailable {
        why: Why::NoArchipelago,
        detail: None,
    };

    /// Logic from the fake helper, which logs in `log`.
    fn fake_logic(log: &Log) -> Source {
        let path = log.0.clone();
        Source {
            command: Box::new(move || Ok(command("python3", &path, ""))),
            config_dir: "/config".into(),
        }
    }

    fn world(regions: &[(i64, &str)]) -> Arc<World> {
        Arc::new(World {
            archipelago: "0.6.8".into(),
            tracker: Some("0.3.9".into()),
            version: "1".into(),
            yaml_digest: Some("abc".into()),
            restores_options: false,
            regions: regions.iter().map(|(id, r)| (*id, (*r).into())).collect(),
        })
    }

    #[tokio::test]
    async fn views_carry_logic_only_when_it_is_caught_up() {
        let runner = RoomRunner::start(
            &room("ws://127.0.0.1:1", &["P1", "P2"]),
            "",
            &cache_dir("views-logic"),
            Default::default(),
        );
        runner.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let report = |goal| Report::Ready {
            epoch: 2,
            items: 2,
            // 7 isn't in the slot, 8 is checked.
            in_logic: Arc::new([3, 5, 7, 8].into()),
            goal,
            world: world(&[]),
        };
        let caught_up = SlotStatus {
            state: ConnState::Connected,
            epoch: 2,
            checked: 1,
            total: 5,
            missing: Arc::new([3, 4, 5, 6].into()),
            items: Arc::new(vec![13, 20]),
            logic: report(false),
            ..SlotStatus::default()
        };
        let view = |st: &SlotStatus| {
            let mut map = runner.shared.lock().unwrap();
            map.insert("P1".into(), st.clone());
            drop(map);
            runner.views().swap_remove(0).logic
        };
        let ready = LogicView::CaughtUp(CaughtUp {
            epoch: 2,
            in_logic: [3, 5].into(),
            items: Arc::new(vec![13, 20]),
            checked: 1,
            stuck: false,
            locked: false,
            goal: false,
            id: LogicId {
                archipelago: "0.6.8".into(),
                tracker: Some("0.3.9".into()),
                world: "1".into(),
                yaml: Some("abc".into()),
            },
        });
        assert_eq!(view(&caught_up), ready);
        let Some(SlotLogic::Ready { in_logic, .. }) = runner.snapshot().slots[0].logic else {
            panic!("not ready");
        };
        assert_eq!(in_logic, 2, "the set's size");

        let stuck = SlotStatus {
            missing: Arc::new([4, 6].into()),
            ..caught_up.clone()
        };
        assert!(matches!(view(&stuck), LogicView::CaughtUp(l) if l.stuck && l.in_logic.is_empty()));

        // The goal comes into logic: one line, once.
        let with_goal = |goal| SlotStatus {
            logic: report(goal),
            ..caught_up.clone()
        };
        let LogicView::CaughtUp(l) = view(&with_goal(true)) else {
            panic!("not caught up");
        };
        assert!(l.goal);
        assert_eq!(l.in_logic, [3, 5].into(), "the goal changes nothing else");
        let (mut notifier, mut now) = (Notifier::default(), Instant::now());
        let mut notes = |goal| {
            view(&with_goal(goal));
            notes(&mut notifier, &mut now, &runner)
        };
        let nothing: [&str; 0] = [];
        assert_eq!(notes(false), nothing);
        assert_eq!(notes(true), ["Your goal is in logic"]);
        assert_eq!(notes(true), nothing, "reported once");

        let reconnecting = ConnState::Reconnecting {
            attempt: 0,
            retry_at: 0,
        };
        for (what, st) in [
            (
                "not connected",
                SlotStatus {
                    state: reconnecting,
                    ..caught_up.clone()
                },
            ),
            (
                "loading",
                SlotStatus {
                    logic: Report::Loading,
                    ..caught_up.clone()
                },
            ),
            (
                "an older connection's report",
                SlotStatus {
                    epoch: 3,
                    ..caught_up.clone()
                },
            ),
            (
                "short of items",
                SlotStatus {
                    items: Arc::new(vec![13, 20, 13]),
                    ..caught_up.clone()
                },
            ),
        ] {
            assert_eq!(view(&st), LogicView::Behind, "{what}");
        }
        let failed = SlotStatus {
            logic: Report::Failed {
                why: Why::Crash,
                detail: None,
            },
            ..caught_up.clone()
        };
        assert_eq!(view(&failed), LogicView::Unavailable);
        // P2 is yours without Archipelago; P3 is not yours.
        let views = runner.views();
        assert_eq!(views[1].logic, LogicView::Unavailable);
        assert_eq!(views[2].logic, LogicView::Unavailable);
    }

    type ServerWs = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

    async fn send(ws: &mut ServerWs, packets: Value) {
        ws.send(Message::text(packets.to_string())).await.unwrap();
    }

    /// The next packet the client sends for which `ok`; the ones before it get no answer.
    async fn next_packet(ws: &mut ServerWs, ok: impl Fn(&Value) -> bool) -> Value {
        let read = async {
            loop {
                let Some(Ok(Message::Text(t))) = ws.next().await else {
                    panic!("closed");
                };
                let packets: Vec<Value> = serde_json::from_str(t.as_str()).unwrap();
                if let Some(p) = packets.into_iter().find(&ok) {
                    return p;
                }
            }
        };
        (tokio::time::timeout(Duration::from_secs(5), read).await).expect("a packet")
    }

    fn received(index: usize, items: &[i64]) -> Value {
        let items: Vec<_> = items
            .iter()
            .map(|i| json!({"item": i, "location": 9, "player": 1}))
            .collect();
        json!({"cmd": "ReceivedItems", "index": index, "items": items})
    }

    /// Takes P1's next connection, with these items.
    async fn connect_p1(listener: &TcpListener, items: &[i64]) -> ServerWs {
        let accept = tokio::time::timeout(Duration::from_secs(5), listener.accept());
        let (stream, _) = accept.await.expect("P1 connects").unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        send(&mut ws, json!([room_info()])).await;
        let asked = |p: &Value| p["cmd"] == "GetDataPackage" || p["cmd"] == "Connect";
        // Cached after the first connection.
        while next_packet(&mut ws, asked).await["cmd"] == "GetDataPackage" {
            send(&mut ws, json!([data_package()])).await;
        }
        let connected = json!({"cmd": "Connected", "team": 0, "slot": 1, "players": players(),
            "checked_locations": [1, 2], "missing_locations": [3, 4, 5, 6],
            "slot_info": slot_info()});
        send(&mut ws, json!([connected, received(0, items)])).await;
        ws
    }

    /// The notes for `runner` 10 s after the last ones, then once nothing changed for 2 s (on `now`,
    /// a made-up clock).
    fn notes(notifier: &mut Notifier, now: &mut Instant, runner: &RoomRunner) -> Vec<String> {
        let mut bodies = Vec::new();
        for ms in [10_000, 2000] {
            *now += Duration::from_millis(ms);
            let notes = notifier.update(*now, Locale::En, Default::default(), &runner.views());
            bodies.extend(notes.into_iter().map(|n| n.body));
        }
        bodies
    }

    /// One more location is in logic with each item: 3 and 4 with the first four, then 5, then 6.
    #[tokio::test]
    async fn a_runners_new_checks_give_notes_and_its_reconnects_none() {
        let log = Log::new("new-checks");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut room = room(&format!("ws://{}", listener.local_addr().unwrap()), &["P1"]);
        room.slots.truncate(1);
        let runner = RoomRunner::start_with(
            &room,
            "",
            &cache_dir("new-checks"),
            fake_logic(&log),
            POLL,
            |_| Duration::ZERO,
        );
        let logic = || runner.views().swap_remove(0).logic;
        let caught_up = async |epoch: u64, items: usize| {
            wait_until(
                "caught up",
                || matches!(logic(), LogicView::CaughtUp(l) if l.epoch == epoch && l.items.len() == items),
            )
            .await;
        };
        let (mut notifier, mut now) = (Notifier::default(), Instant::now());
        let mut notes = || notes(&mut notifier, &mut now, &runner);
        let nothing: [&str; 0] = [];

        let first = [13, 13, 13, 13];
        assert_eq!(notes(), nothing);
        let mut ws = connect_p1(&listener, &first).await;
        caught_up(1, 4).await;
        let LogicView::CaughtUp(got) = logic() else {
            panic!("not caught up");
        };
        let expected = CaughtUp {
            epoch: 1,
            in_logic: [3, 4].into(),
            items: Arc::new(first.into()),
            checked: 2,
            stuck: false,
            locked: false,
            goal: false,
            id: LogicId {
                archipelago: "0.6.8".into(),
                tracker: Some("0.3.9".into()),
                world: "1.2.3".into(),
                yaml: None,
            },
        };
        assert_eq!(got, expected);
        assert_eq!(notes(), nothing);

        send(&mut ws, json!([received(4, &[20])])).await;
        caught_up(1, 5).await;
        assert_eq!(notes(), ["Badge opened 1 new check"]);
        assert_eq!(notes(), nothing, "reported once");

        // A dropped connection, then the same state again.
        drop(ws);
        let ws = connect_p1(&listener, &[13, 13, 13, 13, 20]).await;
        assert_eq!(notes(), nothing);
        caught_up(2, 5).await;
        assert_eq!(notes(), nothing);

        // Another one, with a Badge received meanwhile.
        drop(ws);
        let _ws = connect_p1(&listener, &[13, 13, 13, 13, 20, 20]).await;
        caught_up(3, 6).await;
        assert_eq!(notes(), ["Badge opened 1 new check"]);
        let loads = log.ops("P1").into_iter().filter(|op| op == "load");
        assert_eq!(loads.count(), 1, "the slot data never changed");
        let folder = &log.asked("P1")[0]["yaml_dir"];
        assert_eq!(folder, "/config/yamls/1/P1");
        runner.stop();
        wait_until("no helper left", || log.processes().is_empty()).await;
    }

    /// The helper isn't asked again for a check that gets done: its last report still has it.
    #[tokio::test]
    async fn a_check_is_never_both_missing_and_done() {
        let log = Log::new("done");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut room = room(&format!("ws://{}", listener.local_addr().unwrap()), &["P1"]);
        room.slots.truncate(1);
        let runner = RoomRunner::start(&room, "", &cache_dir("done"), fake_logic(&log));
        let ids = |d: &SlotDetail| {
            let mut missing: Vec<_> = d.missing.iter().map(|l| (l.id, l.in_logic)).collect();
            missing.sort_unstable();
            let mut done: Vec<_> = d.done.iter().map(|l| l.id).collect();
            done.sort_unstable();
            (done, missing)
        };
        // Every read on the way is checked.
        let read = async |what: &str, ok: &dyn Fn(&SlotDetail) -> bool| {
            wait_until(what, || {
                let d = runner.slot_detail("P1").unwrap();
                let (done, missing) = ids(&d);
                assert!(missing.iter().all(|(id, _)| !done.contains(id)), "{d:?}");
                ok(&d)
            })
            .await;
            runner.slot_detail("P1").unwrap()
        };
        let in_logic = |n| move |d: &SlotDetail| matches!(d.logic, SlotLogic::Ready { in_logic, .. } if in_logic == n);
        let mut ws = connect_p1(&listener, &[13, 13, 13, 13]).await;
        let d = read("logic", &in_logic(2)).await;
        let (yes, no) = (Some(true), Some(false));
        assert_eq!(
            ids(&d),
            (vec![1, 2], vec![(3, yes), (4, yes), (5, no), (6, no)])
        );

        // A check in logic gets done: the logic is still the one from before.
        send(
            &mut ws,
            json!([{"cmd": "RoomUpdate", "checked_locations": [3]}]),
        )
        .await;
        let d = read("done", &|d| d.done.len() == 3).await;
        assert_eq!(ids(&d), (vec![1, 2, 3], vec![(4, yes), (5, no), (6, no)]));
        assert!(in_logic(1)(&d), "{:?}", d.logic);
        let region = d.done.iter().find(|l| l.id == 3).unwrap().region.as_deref();
        assert_eq!(region, Some("Town"));

        // Then the next logic, which still has location 3.
        send(&mut ws, json!([received(4, &[20])])).await;
        let d = read("the next logic", &in_logic(2)).await;
        assert_eq!(ids(&d), (vec![1, 2, 3], vec![(4, yes), (5, yes), (6, no)]));
        let badge = d.items.iter().find(|i| i.name == "Badge").unwrap();
        assert!(badge.time.is_some());
    }

    /// Each number in the YAML is one more location in logic.
    #[tokio::test]
    async fn another_yaml_gives_no_note_about_the_checks_it_changes() {
        let log = Log::new("yaml-notes");
        let dir = cache_dir("yaml-notes");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut room = room(&format!("ws://{}", listener.local_addr().unwrap()), &["P1"]);
        room.slots.truncate(1);
        let logic = Source {
            config_dir: dir.clone(),
            ..fake_logic(&log)
        };
        let runner = RoomRunner::start(&room, "", &dir, logic);
        let caught_up = async |yaml: Option<&str>, items: usize| {
            wait_until("caught up", || {
                matches!(runner.views().swap_remove(0).logic, LogicView::CaughtUp(l)
                    if l.id.yaml.as_deref() == yaml && l.items.len() == items)
            })
            .await;
        };
        let (mut notifier, mut now) = (Notifier::default(), Instant::now());
        let mut notes = || notes(&mut notifier, &mut now, &runner);
        let nothing: [&str; 0] = [];
        let mut ws = connect_p1(&listener, &[13, 13, 13]).await;
        caught_up(None, 3).await;
        assert_eq!(notes(), nothing);

        // One more check in logic, then one less.
        for yaml in ["1", "0"] {
            let file = dir.join("picked.yaml");
            std::fs::write(&file, yaml).unwrap();
            let file = file.to_str().unwrap().to_owned();
            let answer = runner.choose_yaml("P1", file).unwrap().await;
            assert_eq!(answer, Ok(Ok(())));
            caught_up(Some(yaml), 3).await;
            assert_eq!(notes(), nothing);
        }
        // What an item unlocks is told again.
        send(&mut ws, json!([received(3, &[20])])).await;
        caught_up(Some("0"), 4).await;
        assert_eq!(notes(), ["Badge opened 1 new check"]);
    }

    #[tokio::test]
    async fn a_slot_without_logic_leaves_the_others_theirs() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let log = Log::new("some-logic");
        let mine = ["P1", "P2", "P4", "P5"];
        let runner = RoomRunner::start(
            &room(&addr, &mine),
            "",
            &cache_dir("some-logic"),
            fake_logic(&log),
        );
        let logic = |name: &str| runner.slot_detail(name).unwrap().logic;
        wait_until("every slot has its answer", || {
            mine.iter().all(|name| match logic(name) {
                // One of the three items' locations is missing.
                SlotLogic::Ready { in_logic, goal } => in_logic == 1 && goal,
                other => other != SlotLogic::Loading,
            })
        })
        .await;
        for name in ["P1", "P2"] {
            assert!(matches!(logic(name), SlotLogic::Ready { .. }), "{name}");
        }
        let missing = runner.slot_detail("P1").unwrap().missing;
        let got: Vec<_> = (missing.iter())
            .map(|l| (l.id, l.region.as_deref(), l.in_logic))
            .collect();
        assert_eq!(got, [(4, None, Some(false)), (3, Some("Town"), Some(true))]);
        let unavailable = |why, detail: Option<&str>| SlotLogic::Unavailable {
            why,
            detail: detail.map(str::to_owned),
        };
        assert_eq!(logic("P4"), unavailable(Why::NoApworld, None));
        assert_eq!(logic("P5"), unavailable(Why::NeedsYaml, Some("several")));
        for name in ["P4", "P5"] {
            works_without_logic(&runner, &stats, name).await;
        }
        drop(runner);
        wait_until("no helper left", || log.processes().is_empty()).await;
    }

    /// Checks, items, hints and chat of your slot `name`, which has no logic.
    async fn works_without_logic(runner: &RoomRunner, stats: &Mutex<Stats>, name: &str) {
        let row = || {
            let mut rows = runner.snapshot().slots.into_iter();
            rows.find(|r| r.name == name).unwrap()
        };
        wait_until("connected", || row().state == ConnState::Connected).await;
        assert_eq!((row().checked, row().total, row().stuck), (2, 4, false));
        let detail = || runner.slot_detail(name).unwrap();
        let count = || detail().items.iter().map(|i| i.count).sum::<usize>();
        wait_until("items", || count() == 3).await;
        assert_eq!(detail().missing.len(), 2);
        let unknown = |l: &MissingLocation| (&l.region, l.in_logic) == (&None, None);
        assert!(detail().missing.iter().all(unknown));
        set_hints(runner, name, &["Cave"]);
        assert!(runner.snapshot().hints.iter().any(|h| h.receiving == name));
        wait_until("its chat is connected", || runner.say(name, name).is_ok()).await;
        let said = || stats.lock().unwrap().says.iter().any(|(_, t)| t == name);
        wait_until("chat", said).await;
    }

    #[tokio::test]
    async fn what_is_missing_on_this_computer_shows_on_every_slot() {
        for why in [Why::NoArchipelago, Why::NotSetUp, Why::NoTracker] {
            let (addr, stats) = mock(Duration::ZERO, |_| None).await;
            let source = Source {
                command: Box::new(move || Err(why)),
                ..Source::default()
            };
            let runner = RoomRunner::start(
                &room(&addr, &["P1", "P2"]),
                "",
                &cache_dir("no-logic"),
                source,
            );
            let logic = || {
                let rows = runner.snapshot().slots.into_iter();
                rows.map(|r| r.logic).collect::<Vec<_>>()
            };
            let shown = Some(SlotLogic::Unavailable { why, detail: None });
            let expected = [shown.clone(), shown, None, None, None];
            assert_eq!(logic(), expected, "before they connect");
            for name in ["P1", "P2"] {
                works_without_logic(&runner, &stats, name).await;
            }
            let mut p1 = runner.shared.lock().unwrap();
            p1.get_mut("P1").unwrap().hint_points = 1;
            drop(p1);
            let potion = hint(HintKind::Item, "Potion");
            assert_eq!(runner.request_hint("P1", &potion), Ok(()));
            assert_eq!(logic(), expected);
        }
    }

    #[tokio::test]
    async fn a_room_whose_slots_never_connect_starts_no_helper() {
        let (addr, stats) = mock(Duration::ZERO, |_| Some("InvalidSlot")).await;
        let log = Log::new("never-connects");
        let runner = RoomRunner::start(
            &room(&addr, &["P1", "P2"]),
            "",
            &cache_dir("never-connects"),
            fake_logic(&log),
        );
        wait_until("refused", || stats.lock().unwrap().connects.len() == 5).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(log.processes(), [""; 0]);
        assert!(!log.0.exists(), "never started");
        assert_eq!(runner.snapshot().slots[0].logic, Some(SlotLogic::Loading));
    }

    #[tokio::test]
    async fn your_rows_report_logic_and_the_others_none() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1", "P3"]),
            "",
            &cache_dir("logic"),
            Default::default(),
        );
        let logic = |r: &RoomRunner| -> Vec<_> {
            r.snapshot()
                .slots
                .into_iter()
                .map(|row| row.logic)
                .collect()
        };
        let no = Some(NO_ARCHIPELAGO);
        assert_eq!(logic(&runner), [no.clone(), None, no, None, None]);

        // in_logic: the missing ones among the report's.
        runner.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        {
            let mut map = runner.shared.lock().unwrap();
            let p3 = map.get_mut("P3").unwrap();
            p3.missing = Arc::new([3, 4, 5, 6].into());
            p3.logic = Report::Ready {
                epoch: 1,
                items: 3,
                in_logic: Arc::new([3, 6, 7].into()),
                goal: true,
                world: world(&[]),
            };
        }
        let ready = SlotLogic::Ready {
            in_logic: 2,
            goal: true,
        };
        assert_eq!(logic(&runner)[2], Some(ready));
        assert!(!runner.snapshot().slots[2].stuck);
        {
            let mut map = runner.shared.lock().unwrap();
            let p3 = map.get_mut("P3").unwrap();
            (p3.checked, p3.total) = (3, 7);
            p3.logic = Report::Ready {
                epoch: 1,
                items: 3,
                in_logic: Default::default(),
                goal: false,
                world: world(&[]),
            };
        }
        assert!(runner.snapshot().slots[2].stuck);
        runner.shared.lock().unwrap().get_mut("P3").unwrap().logic = Report::Loading;
        assert_eq!(logic(&runner)[2], Some(SlotLogic::Loading));
    }

    #[tokio::test]
    async fn slot_detail_groups_items_and_names_missing_locations() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1"]),
            "",
            &cache_dir("detail"),
            Default::default(),
        );
        let detail = |r: &RoomRunner| r.slot_detail("P1");
        wait_until("items received", || {
            detail(&runner).is_some_and(|d| d.items.len() == 2)
        })
        .await;
        runner.stop();
        let d = detail(&runner).unwrap();
        assert_eq!(
            (d.name.as_str(), d.game.as_str()),
            ("P1", "Pokemon Emerald")
        );
        let item = |name: &str, count, index| ItemCount {
            name: name.into(),
            count,
            index,
            sender: Some("P2".into()),
            flags: 0,
            time: None,
        };
        assert_eq!(d.items, [item("Badge", 1, 2), item("Potion", 2, 1)]);
        // No logic: nothing is said about each location's.
        let loc = |id, name: &str, in_logic| MissingLocation {
            id,
            name: name.into(),
            region: None,
            in_logic,
        };
        assert_eq!(d.missing, [loc(4, "Cave", None), loc(3, "Route 103", None)]);
        let done = |id, region: Option<&str>| DoneLocation {
            id,
            name: "Unknown".into(),
            region: region.map(Into::into),
        };
        assert_eq!(d.done, [done(1, None), done(2, None)]);
        assert_eq!(d.logic, NO_ARCHIPELAGO);
        assert!(!d.options_from_yaml && !d.uses_yaml);
        assert_eq!(runner.slot_detail("P2"), None, "status-only");
        assert_eq!(runner.slot_detail("Nobody"), None);

        // With a logic: each missing location is in it or not, and has its region if known.
        {
            let mut map = runner.shared.lock().unwrap();
            let p1 = map.get_mut("P1").unwrap();
            p1.logic = Report::Ready {
                epoch: 1,
                items: 3,
                in_logic: Arc::new([3].into()),
                goal: false,
                world: world(&[(1, "Town"), (3, "Route 103")]),
            };
        }
        let d = detail(&runner).unwrap();
        assert_eq!(
            d.missing,
            [
                loc(4, "Cave", Some(false)),
                MissingLocation {
                    region: Some("Route 103".into()),
                    ..loc(3, "Route 103", Some(true))
                }
            ]
        );
        assert_eq!(d.done, [done(1, Some("Town")), done(2, None)]);
        assert!(d.options_from_yaml, "this world can't restore them");
        assert!(d.uses_yaml);
        assert_eq!(
            d.logic,
            SlotLogic::Ready {
                in_logic: 1,
                goal: false
            }
        );

        assert_eq!(d.goal_status, None);
        set_goal_status(&runner, "P1", Some(CLIENT_GOAL));
        assert_eq!(detail(&runner).unwrap().goal_status, Some(CLIENT_GOAL));

        assert!(!d.muted);
        runner.set_muted("P1", true);
        assert!(detail(&runner).unwrap().muted);
    }

    #[tokio::test]
    async fn only_your_slots_drop_notext_and_say_goes_to_the_named_one() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        // known_slot P1 is not yours: the chat slot is your first slot in room order.
        let runner = RoomRunner::start(
            &room(&addr, &["P4", "P2"]),
            "",
            &cache_dir("chat"),
            Default::default(),
        );
        assert_eq!(runner.snapshot().chat_slot.as_deref(), Some("P2"));
        wait_until("all connected", || {
            runner
                .snapshot()
                .slots
                .iter()
                .all(|r| r.state == ConnState::Connected)
        })
        .await;
        // P1 is connected, but not yours. P4 is yours, but away for a while.
        let away = Err(SayError::NotConnected);
        assert_eq!(runner.say("P1", "not mine"), away);
        assert_eq!(runner.say("nobody", "not in the room"), away);
        let set_state = |state| runner.shared.lock().unwrap().get_mut("P4").unwrap().state = state;
        set_state(ConnState::Connecting);
        assert_eq!(runner.say("P4", "too early"), away);
        set_state(ConnState::Connected);
        runner.say("P4", "  hello ").unwrap();
        runner.say("P2", "last").unwrap();
        wait_until("both arrive", || stats.lock().unwrap().says.len() >= 2).await;
        let s = stats.lock().unwrap();
        let mut says = s.says.clone();
        says.sort();
        let said = |slot: &str, text: &str| (slot.to_owned(), text.to_owned());
        assert_eq!(says, [said("P2", "last"), said("P4", "hello")]);
        let mut tags = s.tags.clone();
        tags.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            tags,
            [
                ("P1".to_owned(), json!(["Tracker", "NoText"])),
                ("P2".to_owned(), json!(["Tracker"])),
                ("P3".to_owned(), json!(["Tracker", "NoText"])),
                ("P4".to_owned(), json!(["Tracker"])),
                ("P5".to_owned(), json!(["Tracker", "NoText"])),
            ]
        );
    }

    /// Every slot of `names` is connected, and has been for a while.
    async fn long_connected(runner: &RoomRunner, names: &[&str]) {
        let connected = |n: &&str| runner.shared.lock().unwrap()[*n].state == ConnState::Connected;
        wait_until("connected", || names.iter().all(connected)).await;
        for n in names {
            let mut map = runner.shared.lock().unwrap();
            map.get_mut(*n).unwrap().connected_at = 0;
        }
    }

    fn line(kind: &str, text: &str) -> Value {
        json!({"cmd": "PrintJSON", "type": kind, "data": [{"text": text}]})
    }

    /// Sends `line` to these slots' connections.
    fn push(stats: &Mutex<Stats>, names: &[&str], line: &Value) {
        for n in names {
            stats.lock().unwrap().push[*n].send(json!([line])).unwrap();
        }
    }

    /// Waits until all sent so far to `names` was read, then gives every line: text and slots.
    async fn chat_of(
        runner: &RoomRunner,
        stats: &Mutex<Stats>,
        names: &[&str],
    ) -> Vec<(String, Value)> {
        static N: AtomicU64 = AtomicU64::new(0);
        let end = format!("end {} ", N.fetch_add(1, Ordering::Relaxed));
        for n in names {
            push(stats, &[n], &line("CommandResult", &format!("{end}{n}")));
        }
        let lines = || -> Vec<(String, Value)> {
            let chat = runner.chat();
            let text = |e: &ChatEntry| e.line.parts.iter().map(|p| p.text.as_str()).collect();
            (chat.iter())
                .map(|e| (text(e), json!(e)["slots"].clone()))
                .collect()
        };
        let ends = || lines().iter().filter(|l| l.0.starts_with(&end)).count();
        wait_until("all read", || ends() == names.len()).await;
        (lines().into_iter())
            .filter(|l| !l.0.starts_with("end "))
            .collect()
    }

    #[tokio::test]
    async fn each_line_shows_once_with_three_of_your_slots() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let mine = ["P1", "P2", "P3"];
        let runner = RoomRunner::start(
            &room(&addr, &mine),
            "",
            &cache_dir("once"),
            Default::default(),
        );
        long_connected(&runner, &mine).await;

        // To everyone: the chat slot's copy. To one that just joined: not if it isn't that one.
        push(&stats, &mine, &line("Join", "P5 joined"));
        push(&stats, &["P3"], &line("", "Warning: no compression"));
        push(
            &stats,
            &["P3"],
            &line("Tutorial", "Now that you are connected"),
        );
        let chat = chat_of(&runner, &stats, &mine).await;
        assert_eq!(chat, [("P5 joined".to_owned(), json!([]))]);

        // P2 and P3 render it with other aliases.
        let hint = json!({"cmd": "PrintJSON", "type": "Hint", "receiving": 3, "found": false,
            "item": {"item": 13, "location": 3, "player": 2, "flags": 0},
            "data": [{"text": "3", "type": "player_id"}, {"text": "'s is with "},
                {"text": "2", "type": "player_id"}]});
        push(&stats, &["P2", "P3"], &hint);
        let chat = chat_of(&runner, &stats, &mine).await;
        assert_eq!(chat.len(), 2, "{chat:?}");
        assert!(chat[1].0.starts_with("P3's is with "));
        assert_eq!(chat[1].1, json!(["P2", "P3"]));

        // `!players` answers everyone in a small room; the others answer the asker only.
        push(&stats, &mine, &line("CommandResult", "5 players"));
        push(&stats, &["P3"], &line("CommandResult", "no points"));
        let chat = chat_of(&runner, &stats, &mine).await;
        let mut new = chat[2..].to_vec();
        new.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            new,
            [
                ("5 players".to_owned(), json!(mine)),
                ("no points".to_owned(), json!(["P3"])),
            ]
        );
        push(&stats, &["P3", "P3"], &line("CommandResult", "0 hints"));
        let chat = chat_of(&runner, &stats, &mine).await;
        let twice = ("0 hints".to_owned(), json!(["P3"]));
        assert_eq!(chat[4..], [twice.clone(), twice]);

        // Your own line comes before its answer, even if the chat slot's copy is late.
        let echo = json!({"cmd": "PrintJSON", "type": "Chat", "team": 0, "slot": 2,
            "message": "!hint", "data": [{"text": "P2: !hint"}]});
        push(&stats, &["P2"], &echo);
        push(&stats, &["P2"], &line("CommandResult", "the answer"));
        chat_of(&runner, &stats, &mine).await;
        push(&stats, &["P1", "P3"], &echo);
        let chat = chat_of(&runner, &stats, &mine).await;
        assert_eq!(
            chat[6..],
            [
                ("P2: !hint".to_owned(), json!([])),
                ("the answer".to_owned(), json!(["P2"])),
            ]
        );
    }

    #[tokio::test]
    async fn another_slot_reads_the_room_while_the_chat_slot_is_away() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let both = ["P1", "P2"];
        let runner = RoomRunner::start_with(
            &room(&addr, &both),
            "",
            &cache_dir("away"),
            Default::default(),
            POLL,
            |_| Duration::from_millis(300),
        );
        long_connected(&runner, &both).await;
        let texts = async |names: &[&str]| -> Vec<String> {
            let chat = chat_of(&runner, &stats, names).await;
            chat.into_iter().map(|l| l.0).collect()
        };

        stats.lock().unwrap().push["P1"].send(Value::Null).unwrap();
        let state = || runner.shared.lock().unwrap()["P1"].state.clone();
        wait_until("P1 away", || state() != ConnState::Connected).await;
        push(&stats, &["P2"], &line("Countdown", "3"));
        assert_eq!(texts(&["P2"]).await, ["3"]);

        // Back: a line P2 alone got just before, then lines both get.
        wait_until("P1 back", || state() == ConnState::Connected).await;
        push(&stats, &["P2"], &line("Countdown", "2"));
        push(&stats, &both, &line("Countdown", "1"));
        assert_eq!(texts(&both).await.len(), 3);
        long_connected(&runner, &both).await;
        push(&stats, &both, &line("Countdown", "0"));
        let mut all = texts(&both).await;
        all.sort();
        assert_eq!(all, ["0", "1", "2", "3"]);
    }

    #[tokio::test]
    async fn the_greeting_comes_from_the_chat_slot_only() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let both = ["P1", "P2"];
        let runner = RoomRunner::start(
            &room(&addr, &both),
            "",
            &cache_dir("greeting"),
            Default::default(),
        );
        long_connected(&runner, &both).await;
        let set_p1 = |state| runner.shared.lock().unwrap().get_mut("P1").unwrap().state = state;
        let greeting = line("Tutorial", "Now that you are connected");

        // P2 is back first, and listens.
        set_p1(ConnState::Connecting);
        push(&stats, &["P2"], &greeting);
        push(&stats, &["P2"], &line("Countdown", "3"));
        let chat = chat_of(&runner, &stats, &["P2"]).await;
        assert_eq!(chat, [("3".to_owned(), json!([]))]);

        set_p1(ConnState::Connected);
        push(&stats, &["P1"], &greeting);
        let chat = chat_of(&runner, &stats, &both).await;
        let once = ("Now that you are connected".to_owned(), json!([]));
        assert_eq!(chat[1..], [once]);
    }

    /// Of more slots than handshakes at a time, the chat slot is not among the late ones.
    #[tokio::test]
    async fn the_chat_slot_connects_first() {
        let (addr, stats) = mock(Duration::from_millis(100), |_| None).await;
        let mut room = room(&addr, &["P1", "P2", "P3", "P4", "P5"]);
        room.known_slot = "P5".into();
        let _runner = RoomRunner::start(&room, "", &cache_dir("first"), Default::default());
        let connects = || stats.lock().unwrap().connects.clone();
        wait_until("first handshakes", || connects().len() >= HANDSHAKES).await;
        assert!(connects()[..HANDSHAKES].iter().any(|(n, _)| n == "P5"));
    }

    #[tokio::test]
    async fn say_needs_valid_text_and_a_connected_slot() {
        let (addr, stats) = mock(Duration::from_millis(300), |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1"]),
            "",
            &cache_dir("say"),
            Default::default(),
        );
        for bad in [
            String::new(),
            "  ".into(),
            "a\u{7}b".into(),
            "a\nb".into(),
            "x".repeat(2001),
        ] {
            assert_eq!(runner.say("P1", &bad), Err(SayError::Invalid), "{bad:?}");
        }
        // Connecting.
        assert_eq!(runner.say("P1", "early"), Err(SayError::NotConnected));
        wait_until("P1 connected", || {
            runner.snapshot().slots[0].state == ConnState::Connected
        })
        .await;
        runner.shared.lock().unwrap().get_mut("P1").unwrap().state = ConnState::Reconnecting {
            attempt: 0,
            retry_at: 0,
        };
        assert_eq!(runner.say("P1", "late"), Err(SayError::NotConnected));
        runner.shared.lock().unwrap().get_mut("P1").unwrap().state = ConnState::Connected;
        runner.say("P1", &"é".repeat(2000)).unwrap();
        wait_until("say arrives", || !stats.lock().unwrap().says.is_empty()).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            stats.lock().unwrap().says,
            [("P1".to_owned(), "é".repeat(2000))],
            "nothing queued"
        );

        let none = RoomRunner::start(
            &room(&addr, &[]),
            "",
            &cache_dir("say-none"),
            Default::default(),
        );
        assert_eq!(none.snapshot().chat_slot, None);
        assert_eq!(none.say("P1", "hello"), Err(SayError::NotConnected));
    }

    fn hint(kind: HintKind, name: &str) -> HintRequest {
        HintRequest {
            kind,
            name: name.into(),
        }
    }

    #[tokio::test]
    async fn hint_requests_go_on_the_requesting_slots_own_connection() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1", "P2"]),
            "",
            &cache_dir("hint"),
            Default::default(),
        );
        assert_eq!(runner.snapshot().chat_slot.as_deref(), Some("P1"));
        wait_until("all connected", || {
            runner
                .snapshot()
                .slots
                .iter()
                .all(|r| r.state == ConnState::Connected)
        })
        .await;
        // Autocomplete: the slot's own game's names; nothing for others' slots.
        assert_eq!(
            runner.hint_names("P2"),
            Some(HintNames {
                items: vec!["Badge".into(), "Potion".into()],
                locations: vec!["Cave".into(), "Route 103".into()],
            })
        );
        assert_eq!(runner.hint_names("P3"), None);
        assert_eq!(
            serde_json::to_value(runner.hint_names("P2")).unwrap(),
            json!({"items": ["Badge", "Potion"], "locations": ["Cave", "Route 103"]})
        );
        // 10 % of 4 locations: cost 1.
        runner
            .shared
            .lock()
            .unwrap()
            .get_mut("P2")
            .unwrap()
            .hint_points = 1;
        runner
            .request_hint("P2", &hint(HintKind::Item, "Potion"))
            .unwrap();
        runner
            .request_hint("P2", &hint(HintKind::Location, "Route 103"))
            .unwrap();
        wait_until("both says arrive", || stats.lock().unwrap().says.len() == 2).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            stats.lock().unwrap().says,
            [
                ("P2".to_owned(), "!hint Potion".to_owned()),
                ("P2".to_owned(), "!hint_location Route 103".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn hint_requests_need_your_connected_slot_an_exact_name_and_points() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1", "P2"]),
            "",
            &cache_dir("hint-refused"),
            Default::default(),
        );
        wait_until("all connected", || {
            runner
                .snapshot()
                .slots
                .iter()
                .all(|r| r.state == ConnState::Connected)
        })
        .await;
        let potion = hint(HintKind::Item, "Potion");
        for other in ["P3", "P9"] {
            assert_eq!(
                runner.request_hint(other, &potion),
                Err(HintError::UnknownSlot),
                "{other}"
            );
        }
        assert_eq!(
            runner.request_hint("P2", &potion),
            Err(HintError::NotEnoughPoints),
            "0 points, cost 1"
        );
        let mut names = crate::ap::datapackage::DataPackageCache::new(cache_dir("hint-names"));
        names.insert(
            "Pokemon Emerald",
            &crate::ap::protocol::GameData {
                item_name_to_id: [("Potion", 13), ("13", 14), (" Badge", 20)]
                    .map(|(n, id)| (n.to_owned(), id))
                    .into(),
                location_name_to_id: [("Route 103".to_owned(), 3)].into(),
                checksum: "e1".into(),
            },
        );
        {
            let mut map = runner.shared.lock().unwrap();
            let p2 = map.get_mut("P2").unwrap();
            p2.hint_points = 1;
            p2.names = names.names("Pokemon Emerald");
        }
        for bad in [
            hint(HintKind::Item, "Route 103"),
            hint(HintKind::Location, "Potion"),
            hint(HintKind::Item, "potion"),
            hint(HintKind::Item, "Potion "),
            hint(HintKind::Item, "Nothing"),
            // The server reads a number as an id, and trims what follows the command.
            hint(HintKind::Item, "13"),
            hint(HintKind::Item, " Badge"),
        ] {
            assert_eq!(
                runner.request_hint("P2", &bad),
                Err(HintError::UnknownName),
                "{bad:?}"
            );
        }
        runner.shared.lock().unwrap().get_mut("P2").unwrap().state = ConnState::Reconnecting {
            attempt: 0,
            retry_at: 0,
        };
        assert_eq!(
            runner.request_hint("P2", &potion),
            Err(HintError::NotConnected)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(stats.lock().unwrap().says.is_empty(), "nothing queued");

        // Free hints need no points.
        {
            let mut map = runner.shared.lock().unwrap();
            let p2 = map.get_mut("P2").unwrap();
            p2.state = ConnState::Connected;
            (p2.hint_points, p2.hint_cost_pct) = (0, 0);
        }
        runner.request_hint("P2", &potion).unwrap();
        wait_until("say arrives", || !stats.lock().unwrap().says.is_empty()).await;
    }

    #[tokio::test]
    async fn hosted_room_connects_your_slots_and_reads_the_others_from_the_api() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let http = crate::webtracker::tests::mock(
            &[(STATIC, &totals_body()), (LIVE, &checked_body(1))],
            false,
        )
        .await;
        let every = PollEvery {
            ok: Duration::from_millis(100),
            err: Duration::from_millis(100),
        };
        let runner = RoomRunner::start_with(
            &hosted(&addr, &http.base, &["P1", "P3"]),
            "",
            &cache_dir("hosted"),
            Default::default(),
            every,
            jittered,
        );
        let changed = runner.subscribe();
        wait_until("settled", || {
            runner.snapshot().slots.iter().all(|r| {
                if r.mine {
                    r.state == ConnState::Connected && r.checked == 2
                } else {
                    updated_at(r).is_some()
                }
            })
        })
        .await;
        assert!(changed.has_changed().unwrap());
        let o = runner.snapshot();
        let counts: Vec<_> = o
            .slots
            .iter()
            .map(|r| (r.name.as_str(), r.checked, r.total, r.goal_status))
            .collect();
        // Yours from the connections, the others from the API (team 0 only, no player_status).
        assert_eq!(
            counts,
            [
                ("P1", 2, 4, None),
                ("P2", 2, 200, None),
                ("P3", 2, 4, None),
                ("P4", 4, 400, None),
                ("P5", 5, 500, None),
            ]
        );
        assert_eq!(o.banner, None);
        tokio::time::sleep(Duration::from_millis(100)).await;
        {
            let s = stats.lock().unwrap();
            let mut connects = s.connects.clone();
            connects.sort();
            assert_eq!(connects, [("P1".to_owned(), 7), ("P3".to_owned(), 7)]);
        }

        // The next poll refreshes the other rows; totals are read once per start.
        let first = updated_at(&o.slots[1]).unwrap();
        http.route(LIVE, Some(&checked_body(2)));
        wait_until("refreshed", || runner.snapshot().slots[1].checked == 4).await;
        let o = runner.snapshot();
        assert!(updated_at(&o.slots[1]).unwrap() >= first);
        assert_eq!(
            (o.slots[0].checked, o.slots[0].state.clone()),
            (2, ConnState::Connected)
        );
        assert_eq!(requests(&http, STATIC), 1);

        drop(runner);
        wait_until("closed", || stats.lock().unwrap().open == 0).await;
        let polls = requests(&http, LIVE);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            requests(&http, LIVE),
            polls,
            "the poll task stops with the runner"
        );
    }

    #[tokio::test]
    async fn three_failed_polls_raise_the_banner_and_a_success_clears_it() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        // No totals yet: they are retried until they come.
        let http = crate::webtracker::tests::mock(&[(LIVE, &checked_body(1))], false).await;
        let every = PollEvery {
            ok: Duration::from_millis(50),
            err: Duration::from_millis(200),
        };
        let runner = RoomRunner::start_with(
            &hosted(&addr, &http.base, &["P1"]),
            "",
            &cache_dir("hosted-fail"),
            Default::default(),
            every,
            jittered,
        );
        // Three failed totals fetches, with no success ever, raise the banner too.
        wait_until("banner before any success", || {
            runner.snapshot().banner == Some(RoomBanner::WebTrackerUnavailable)
        })
        .await;
        assert!(requests(&http, STATIC) >= 3);
        assert_eq!(requests(&http, LIVE), 0, "no checked counts without totals");
        assert_eq!(runner.snapshot().slots[1].state, ConnState::Connecting);
        http.route(STATIC, Some(&totals_body()));
        wait_until("first poll clears it", || {
            let o = runner.snapshot();
            o.banner.is_none() && updated_at(&o.slots[1]).is_some()
        })
        .await;
        let good = runner.snapshot().slots[1].clone();
        assert_eq!((good.checked, good.total), (2, 200));

        http.route(LIVE, None);
        let before = requests(&http, LIVE);
        wait_until("banner", || {
            runner.snapshot().banner == Some(RoomBanner::WebTrackerUnavailable)
        })
        .await;
        let o = runner.snapshot();
        assert!(requests(&http, LIVE) >= before + 3, "three failures first");
        let kept = &o.slots[1];
        assert_eq!(
            (kept.checked, kept.total, &kept.state),
            (
                2,
                200,
                &ConnState::WebTracker {
                    updated_at: updated_at(&good).unwrap()
                }
            )
        );

        http.route(LIVE, Some(&checked_body(3)));
        wait_until("recovered", || {
            let o = runner.snapshot();
            o.banner.is_none() && o.slots[1].checked == 6
        })
        .await;
    }

    #[tokio::test]
    async fn wrong_seed_sends_no_connect_and_gets_stuck() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let other = Room {
            seed_name: "OTHER".into(),
            ..room(&addr, &["P1"])
        };
        let runner = RoomRunner::start_with(
            &other,
            "pw",
            &cache_dir("seed"),
            Default::default(),
            POLL,
            |_| Duration::from_millis(20),
        );
        wait_until("reconnecting", || {
            matches!(
                runner.snapshot().slots[0].state,
                ConnState::Reconnecting { .. }
            )
        })
        .await;
        assert!(!runner.stuck(), "one failure is not stuck");
        wait_until("stuck after 3 failures", || runner.stuck()).await;
        assert!(stats.lock().unwrap().connects.is_empty(), "no Connect sent");
    }

    /// See [`SlotConfig::sleeps`].
    #[tokio::test]
    async fn a_hosted_room_that_closes_is_left_alone_and_another_reconnects() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let http = crate::webtracker::tests::mock(&[], false).await;
        let hosted = hosted(&addr, &http.base, &["P1", "P3"]);
        let close = |name: &str| {
            let _ = stats.lock().unwrap().push[name].send(Value::Null);
        };
        let connects = || stats.lock().unwrap().connects.len();
        for (room, sleeps) in [(&hosted, true), (&room(&addr, &["P1"]), false)] {
            let before = connects();
            let runner = RoomRunner::start_with(
                room,
                "",
                &cache_dir("sleeps"),
                Default::default(),
                POLL,
                |_| Duration::from_millis(100),
            );
            let all = |state: ConnState| {
                let o = runner.snapshot();
                let mut rows = o.slots.iter().filter(|r| r.mine || !sleeps);
                rows.all(|r| r.state == state)
            };
            wait_until("connected", || all(ConnState::Connected)).await;
            // Only one connection is lost: the room is still open.
            close("P1");
            wait_until("P1 is back", || {
                connects() > before + if sleeps { 2 } else { 5 } && all(ConnState::Connected)
            })
            .await;
            assert!(!runner.snapshot().closed);
            let before = connects();
            for r in runner.snapshot().slots.iter().filter(|r| r.mine || !sleeps) {
                close(&r.name);
            }
            if sleeps {
                wait_until("closed", || runner.snapshot().closed).await;
                tokio::time::sleep(Duration::from_millis(400)).await;
                assert!(all(ConnState::Closed) && !runner.stuck());
                assert_eq!(connects(), before, "nothing connects by itself");
                assert_eq!(runner.slot_detail("P1").unwrap().items.len(), 2, "kept");
            } else {
                wait_until("all are back", || connects() == before + 5).await;
                assert!(!runner.snapshot().closed);
            }
        }
    }

    #[tokio::test]
    async fn a_hosted_room_out_of_reach_counts_as_closed() {
        let dead = crate::webtracker::tests::closed_port().await;
        let http = crate::webtracker::tests::mock(&[], false).await;
        let runner = RoomRunner::start_with(
            &hosted(&format!("ws://{dead}"), &http.base, &["P1", "P3"]),
            "",
            &cache_dir("asleep"),
            Default::default(),
            POLL,
            |_| Duration::from_millis(30),
        );
        wait_until("stuck first, for its new port", || runner.stuck()).await;
        wait_until("closed", || runner.snapshot().closed).await;
    }

    #[tokio::test]
    async fn hosted_invalid_slot_is_retried_and_self_hosted_is_terminal() {
        let (addr, _) = mock(Duration::ZERO, |_| Some("InvalidSlot")).await;
        let http = crate::webtracker::tests::mock(&[], false).await;
        let mut hosted = hosted(&addr, &http.base, &["P1"]);
        hosted.web_tracker.as_mut().unwrap().room_id = Some("FakeRoom".into());
        let fast = |_| Duration::from_millis(20);
        let runner = RoomRunner::start_with(
            &hosted,
            "",
            &cache_dir("hosted-slot"),
            Default::default(),
            POLL,
            fast,
        );
        wait_until("stuck", || runner.stuck()).await;
        assert!(!matches!(
            runner.snapshot().slots[0].state,
            ConnState::Refused(_)
        ));

        let own = RoomRunner::start_with(
            &room(&addr, &["P1"]),
            "",
            &cache_dir("own-slot"),
            Default::default(),
            POLL,
            fast,
        );
        wait_until("refused", || {
            own.snapshot()
                .slots
                .iter()
                .all(|r| matches!(r.state, ConnState::Refused(_)))
        })
        .await;
        assert!(!own.stuck());
    }

    #[test]
    fn set_notice_pings_subscribers() {
        let idle = Room {
            slots: vec![],
            my_slots: vec![],
            ..room("h:1", &[])
        };
        let runner = RoomRunner::start(&idle, "", &cache_dir("notice"), Default::default());
        let mut changed = runner.subscribe();
        changed.borrow_and_update();
        runner.set_notice(RoomNotice::PortChanged {
            server: "h:2".into(),
        });
        assert!(changed.has_changed().unwrap());
        assert_eq!(runner.server(), "h:1");
    }

    #[tokio::test]
    async fn set_muted_mutes_your_slot_and_pings_subscribers() {
        let runner = RoomRunner::start(
            &room("ws://127.0.0.1:1", &["P1", "P2"]),
            "",
            &cache_dir("prefs"),
            Default::default(),
        );
        runner.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let muted = || -> Vec<bool> { runner.views().iter().map(|v| v.muted).collect() };
        assert_eq!(muted(), [false; 5]);
        let mut changed = runner.subscribe();
        changed.borrow_and_update();
        runner.set_muted("P1", true);
        assert!(changed.has_changed().unwrap());
        // P3 is not yours.
        runner.set_muted("P3", true);
        assert_eq!(muted(), [true, false, false, false, false]);
        runner.set_muted("P1", false);
        assert_eq!(muted(), [false; 5]);
    }

    #[test]
    fn stuck_is_a_ready_logic_with_nothing_in_logic_and_work_left() {
        let ready = |in_logic| SlotLogic::Ready {
            in_logic,
            goal: false,
        };
        let (zero, one) = (ready(0), ready(1));
        for (logic, goal, checked, total, want) in [
            (Some(&zero), None, 0, 4, true),
            (Some(&zero), Some(20), 3, 4, true),
            (Some(&zero), Some(30), 3, 4, false),
            (Some(&zero), None, 4, 4, false),
            (Some(&one), None, 0, 4, false),
            (Some(&NO_ARCHIPELAGO), None, 0, 4, false),
            (Some(&SlotLogic::Loading), None, 0, 4, false),
            // Someone else's slot.
            (None, None, 0, 4, false),
        ] {
            assert_eq!(
                is_stuck(logic, goal, checked, total),
                want,
                "{logic:?} {goal:?} {checked}/{total}"
            );
        }
    }

    /// P1 and P2 are yours. So is P3, which locks P1 and someone else's P4.
    #[tokio::test]
    async fn a_locked_slot_is_neither_stuck_nor_in_the_notifications_until_it_opens() {
        let mut room = room("ws://127.0.0.1:1", &["P1", "P2", "P3"]);
        room.slots[2].game = SLOTLOCK.into();
        let runner = RoomRunner::start(&room, "", &cache_dir("locks"), Default::default());
        runner.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let ready = |in_logic: &[i64]| SlotStatus {
            state: ConnState::Connected,
            total: 2,
            missing: Arc::new([3, 4].into()),
            logic: Report::Ready {
                epoch: 0,
                items: 0,
                in_logic: Arc::new(in_logic.iter().copied().collect()),
                goal: true,
                world: world(&[]),
            },
            ..SlotStatus::default()
        };
        let set = |name: &str, st: SlotStatus| {
            runner.shared.lock().unwrap().insert(name.into(), st);
        };
        let caught_up = |n: usize| match runner.views().swap_remove(n).logic {
            LogicView::CaughtUp(l) => Some((l.locked, l.in_logic.len(), l.goal)),
            _ => None,
        };
        set("P1", ready(&[]));
        set("P2", ready(&[3]));
        assert_eq!((caught_up(0), caught_up(1)), (None, None), "locks unknown");
        let refused = ConnState::Refused(vec![]);
        set(
            "P3",
            SlotStatus {
                state: refused,
                ..SlotStatus::default()
            },
        );
        assert_eq!(caught_up(1), Some((false, 1, true)), "never to be known");

        let mut keeper = ready(&[]);
        keeper.locks = Some(Arc::new(["P1".into(), "P4".into()].into()));
        set("P3", keeper.clone());
        let lock = |open| {
            Some(Lock {
                by: "P3".into(),
                open,
            })
        };
        let rows = runner.snapshot().slots;
        let locks: Vec<_> = rows.iter().map(|r| r.lock.clone()).collect();
        assert_eq!(locks, [lock(false), None, None, lock(false), None]);
        assert!(!rows[0].stuck);
        assert!(!rows[2].stuck && rows[2].logic.is_none(), "it has no logic");
        assert_eq!(caught_up(0), Some((true, 0, false)));
        assert_eq!(caught_up(1), Some((false, 1, true)));
        assert_eq!(runner.views()[2].logic, LogicView::Unavailable);

        let item = ItemCount {
            name: "Unlock P1".into(),
            count: 1,
            index: 0,
            sender: None,
            flags: 1,
            time: None,
        };
        keeper.counts = Arc::new([(item.name.clone(), item)].into());
        set("P3", keeper);
        let rows = runner.snapshot().slots;
        assert_eq!((&rows[0].lock, &rows[3].lock), (&lock(true), &lock(false)));
        assert!(rows[0].stuck);
        assert_eq!(caught_up(0), Some((false, 0, true)));
    }

    fn hint_row(receiving: &str, finding: &str, item: &str, found: bool) -> HintRow {
        HintRow {
            receiving: receiving.into(),
            finding: finding.into(),
            item: item.into(),
            location: format!("{finding}'s spot"),
            entrance: String::new(),
            found,
            status: if found { 40 } else { 0 },
            item_flags: 1,
        }
    }

    #[tokio::test]
    async fn snapshot_carries_your_hints_once_points_cost_and_stuck() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let runner = RoomRunner::start(
            &room(&addr, &["P1", "P2"]),
            "",
            &cache_dir("snapshot-hints"),
            Default::default(),
        );
        wait_until("yours connected", || {
            let rows = runner.snapshot().slots;
            rows[..2].iter().all(|r| r.state == ConnState::Connected)
        })
        .await;
        runner.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        // P1 → P2 sits in both your slots' lists; P3 is not yours, so its list is ignored.
        let between = hint_row("P2", "P1", "Potion", false);
        {
            let mut map = runner.shared.lock().unwrap();
            let p1 = map.get_mut("P1").unwrap();
            (p1.hint_points, p1.hint_cost_pct, p1.total) = (12, 10, 50);
            p1.hints = Arc::new(vec![
                hint_row("P1", "P4", "Badge", true),
                between.clone(),
                hint_row("P1", "P5", "Acro Bike", false),
            ]);
            let p2 = map.get_mut("P2").unwrap();
            p2.hints = Arc::new(vec![
                // The same hint, already found here: kept once, found.
                HintRow {
                    found: true,
                    status: 40,
                    ..between.clone()
                },
                hint_row("P4", "P2", "Bow", false),
            ]);
            map.get_mut("P3").unwrap().hints = Arc::new(vec![hint_row("P3", "P4", "X", false)]);
        }
        let o = runner.snapshot();
        let rows: Vec<_> = o
            .hints
            .iter()
            .map(|h| (h.receiving.as_str(), h.item.as_str(), h.found))
            .collect();
        assert_eq!(
            rows,
            [
                ("P1", "Acro Bike", false),
                ("P4", "Bow", false),
                ("P1", "Badge", true),
                ("P2", "Potion", true),
            ],
            "unfound first, then by receiver, then by item"
        );
        let p1 = &o.slots[0];
        assert_eq!((p1.hint_points, p1.hint_cost), (Some(12), Some(5)));
        assert_eq!(
            (o.slots[1].hint_points, o.slots[1].hint_cost),
            (Some(0), Some(1))
        );
        let p3 = &o.slots[2];
        assert_eq!(
            (p3.hint_points, p3.hint_cost, p3.stuck),
            (None, None, false)
        );
        // No logic: never stuck.
        assert!(o.slots.iter().all(|r| !r.stuck));
    }

    #[test]
    fn ipc_shapes_are_snake_case_with_tagged_enums() {
        let row = SlotRow {
            name: "P1".into(),
            game: "G".into(),
            mine: true,
            state: ConnState::Refused(vec!["InvalidSlot".into()]),
            checked: 1,
            total: 2,
            goal_status: Some(30),
            last_sent: Some(7),
            last_item: Some(ItemCount {
                name: "Potion".into(),
                count: 2,
                index: 4,
                sender: Some("P2".into()),
                flags: 1,
                time: Some(8),
            }),
            logic: Some(SlotLogic::Ready {
                in_logic: 4,
                goal: true,
            }),
            lock: Some(Lock {
                by: "L".into(),
                open: false,
            }),
            hint_points: Some(12),
            hint_cost: Some(5),
            stuck: false,
            revision: 6,
        };
        let o = Overview {
            room_id: "r".into(),
            room_name: "Weekly".into(),
            runner: 3,
            seed_name: "s".into(),
            banner: Some(RoomBanner::PasswordUnavailable),
            notice: Some(RoomNotice::PortChanged {
                server: "h:2".into(),
            }),
            closed: false,
            chat_slot: Some("P1".into()),
            slots: vec![row],
            hints: vec![HintRow {
                entrance: "Misery Mire".into(),
                status: 30,
                ..hint_row("P1", "P2", "Hookshot", false)
            }],
        };
        assert_eq!(
            serde_json::to_value(&o).unwrap(),
            json!({"room_id": "r", "room_name": "Weekly", "runner": 3, "seed_name": "s", "banner": "PasswordUnavailable",
                "notice": {"kind": "PortChanged", "detail": {"server": "h:2"}},
                "closed": false, "chat_slot": "P1", "slots": [{
                "name": "P1", "game": "G", "mine": true,
                "state": {"kind": "Refused", "detail": ["InvalidSlot"]},
                "checked": 1, "total": 2, "goal_status": 30, "last_sent": 7,
                "last_item": {"name": "Potion", "count": 2, "index": 4, "sender": "P2", "flags": 1, "time": 8},
                "logic": {"kind": "Ready", "detail": {"in_logic": 4, "goal": true}},
                "lock": {"by": "L", "open": false},
                "hint_points": 12, "hint_cost": 5, "stuck": false, "revision": 6}],
                "hints": [{"receiving": "P1", "finding": "P2", "item": "Hookshot",
                "location": "P2's spot", "entrance": "Misery Mire", "found": false, "status": 30,
                "item_flags": 1}]})
        );
        assert_eq!(
            serde_json::to_value(SlotLogic::Loading).unwrap(),
            json!({"kind": "Loading"})
        );
        for (why, name) in [
            (Why::NoArchipelago, "no_archipelago"),
            (Why::NotSetUp, "not_set_up"),
            (Why::NoTracker, "no_tracker"),
            (Why::NoStart, "no_start"),
            (Why::Timeout, "timeout"),
            (Why::Stopped, "stopped"),
            (Why::NoApworld, "no_apworld"),
            (Why::NeedsYaml, "needs_yaml"),
            (Why::BadYaml, "bad_yaml"),
            (Why::Disabled, "disabled"),
            (Why::Generator, "generator"),
            (Why::Crash, "crash"),
        ] {
            for detail in [None, Some("x")] {
                let logic = SlotLogic::Unavailable {
                    why,
                    detail: detail.map(str::to_owned),
                };
                assert_eq!(
                    serde_json::to_value(logic).unwrap(),
                    json!({"kind": "Unavailable", "detail": {"why": name, "detail": detail}})
                );
            }
        }
        let detail = SlotDetail {
            name: "P1".into(),
            game: "G".into(),
            logic: SlotLogic::Ready {
                in_logic: 1,
                goal: false,
            },
            goal_status: Some(30),
            options_from_yaml: true,
            uses_yaml: true,
            muted: true,
            items: vec![ItemCount {
                name: "Potion".into(),
                count: 2,
                index: 4,
                sender: None,
                flags: 1,
                time: Some(8),
            }],
            missing: vec![
                MissingLocation {
                    id: 3,
                    name: "Cave".into(),
                    region: Some("Underground".into()),
                    in_logic: Some(true),
                },
                MissingLocation {
                    id: 4,
                    name: "Route".into(),
                    region: None,
                    in_logic: None,
                },
            ],
            done: vec![DoneLocation {
                id: 5,
                name: "Summit".into(),
                region: Some("Mountain".into()),
            }],
        };
        assert_eq!(
            serde_json::to_value(&detail).unwrap(),
            json!({"name": "P1", "game": "G",
                "logic": {"kind": "Ready", "detail": {"in_logic": 1, "goal": false}},
                "goal_status": 30, "options_from_yaml": true, "uses_yaml": true, "muted": true,
                "items": [{"name": "Potion", "count": 2, "index": 4, "sender": null, "flags": 1, "time": 8}],
                "missing": [{"id": 3, "name": "Cave", "region": "Underground", "in_logic": true},
                    {"id": 4, "name": "Route", "region": null, "in_logic": null}],
                "done": [{"id": 5, "name": "Summit", "region": "Mountain"}]})
        );
        // Null, not omitted: a row of someone else's slot.
        let other = SlotRow {
            last_item: None,
            logic: None,
            lock: None,
            hint_points: None,
            hint_cost: None,
            ..o.slots[0].clone()
        };
        let v = serde_json::to_value(&other).unwrap();
        for key in ["last_item", "logic", "lock", "hint_points", "hint_cost"] {
            assert_eq!(v[key], Value::Null, "{key}");
        }
        assert_eq!(
            serde_json::to_value(ConnState::Closed).unwrap(),
            json!({"kind": "Closed"})
        );
        assert_eq!(
            serde_json::to_value(ConnState::Reconnecting {
                attempt: 1,
                retry_at: 5
            })
            .unwrap(),
            json!({"kind": "Reconnecting", "detail": {"attempt": 1, "retry_at": 5}})
        );
        assert_eq!(
            serde_json::to_value(ConnState::Connected).unwrap(),
            json!({"kind": "Connected"})
        );
        assert_eq!(
            serde_json::to_value(ConnState::WebTracker { updated_at: 9 }).unwrap(),
            json!({"kind": "WebTracker", "detail": {"updated_at": 9}})
        );
        assert_eq!(
            serde_json::to_value(RoomBanner::WebTrackerUnavailable).unwrap(),
            json!("WebTrackerUnavailable")
        );
        assert_eq!(
            serde_json::to_value(ProbeError::WrongPassword).unwrap(),
            json!({"kind": "WrongPassword"})
        );
        assert_eq!(
            serde_json::to_value(SayError::NotConnected).unwrap(),
            json!("NotConnected")
        );
        assert_eq!(
            serde_json::to_value(HintError::NotEnoughPoints).unwrap(),
            json!("NotEnoughPoints")
        );
        assert_eq!(
            serde_json::from_value::<HintRequest>(json!({"kind": "Location", "name": "Cave"}))
                .unwrap(),
            hint(HintKind::Location, "Cave")
        );
    }

    /// By hand, against a local AP server only (never a live room), with a SlotLock slot that locks at
    /// least two others: `AMETHYST_LOCAL_SERVER=127.0.0.1:38281 AMETHYST_LOCAL_SLOT=<the SlotLock slot>
    /// cargo test --lib room::tests::local_slotlock -- --ignored --nocapture`. Prints what is locked,
    /// then waits for `/send <the SlotLock slot> Unlock <first>` and `/hint <the SlotLock slot> Unlock
    /// <second>` in the server's console.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn local_slotlock() {
        let server = std::env::var("AMETHYST_LOCAL_SERVER").expect("set AMETHYST_LOCAL_SERVER");
        assert!(server.starts_with("127.0.0.1:") || server.starts_with("localhost:"));
        let keeper = std::env::var("AMETHYST_LOCAL_SLOT").expect("set AMETHYST_LOCAL_SLOT");
        let p = probe(&server, "", &keeper).await.unwrap();
        let room = Room {
            known_slot: keeper.clone(),
            seed_name: p.seed_name,
            my_slots: p.slots.iter().map(|s| s.name.clone()).collect(),
            slots: p.slots,
            team: p.team,
            ..room(&server, &[])
        };
        let runner = RoomRunner::start(&room, "", &cache_dir("local-lock"), Default::default());
        let locked = || -> Vec<String> {
            let rows = runner.snapshot().slots.into_iter();
            rows.filter(|r| r.lock.as_ref().is_some_and(|l| !l.open && l.by == keeper))
                .map(|r| r.name)
                .collect()
        };
        wait_until("locks", || locked().len() >= 2).await;
        let before = locked();
        println!("locked: {before:?}");
        let start = Instant::now();
        let hinted = || {
            let hints = runner.snapshot().hints;
            (hints.iter()).any(|h| h.receiving == keeper && h.item == unlock_item(&before[1]))
        };
        while locked() != before[1..] || !hinted() {
            assert!(start.elapsed() < Duration::from_secs(60), "{:?}", locked());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("locked: {:?}, the first hinted", locked());
        runner.stop();
    }

    /// By hand, against a local AP server only (never a live room): `AMETHYST_LOCAL_SERVER=127.0.0.1:38281
    /// AMETHYST_LOCAL_SLOT=<one slot> AMETHYST_LOCAL_HINT_SLOT=<other slot>
    /// AMETHYST_LOCAL_HINT_ITEM=<item> AMETHYST_LOCAL_HINT_LOCATION=<location> cargo test --lib
    /// room::tests::local_say -- --ignored --nocapture`.
    /// Sends one chat message and `!hint` on the chat slot, then `!hint` on the hint slot, and waits
    /// for their answers. Then, from the hint slot, requests an item hint and a location hint (spends
    /// points: unfound item, location of the hint slot's own world) and waits for each in its hints,
    /// with its points lowered by the cost. After each: what was said shows once, before its answer,
    /// and no line shows twice.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn local_say_and_hint_round_trip() {
        let server = std::env::var("AMETHYST_LOCAL_SERVER").expect("set AMETHYST_LOCAL_SERVER");
        assert!(server.starts_with("127.0.0.1:") || server.starts_with("localhost:"));
        let slot = std::env::var("AMETHYST_LOCAL_SLOT").expect("set AMETHYST_LOCAL_SLOT");
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
        let hint_slot = var("AMETHYST_LOCAL_HINT_SLOT");
        let hint_item = var("AMETHYST_LOCAL_HINT_ITEM");
        let hint_location = var("AMETHYST_LOCAL_HINT_LOCATION");
        assert_ne!(hint_slot, slot, "the hint slot must not be the chat slot");
        let p = probe(&server, "", &slot).await.unwrap();
        let room = Room {
            server: server.clone(),
            known_slot: slot.clone(),
            seed_name: p.seed_name,
            my_slots: vec![slot.clone(), hint_slot.clone()],
            slots: p.slots,
            team: p.team,
            ..room(&server, &[])
        };
        let runner = RoomRunner::start(&room, "", &cache_dir("local-say"), Default::default());
        let text = |e: &ChatEntry| {
            e.line
                .parts
                .iter()
                .map(|p| p.text.as_str())
                .collect::<String>()
        };
        let wait = |what: &'static str, ok: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !ok() {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "timed out: {what}"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let r = &runner;
        // The lines since the last call, once `slot` was answered after saying `said` (or, without an
        // answer, once it shows) and late copies had the time to come.
        let read = std::cell::Cell::new(0);
        let check = |slot: &str, said: &str, answer: Option<&[&str]>| {
            let new = || -> Vec<ChatEntry> {
                let chat = r.chat().into_iter();
                chat.filter(|e| e.id >= read.get()).collect()
            };
            let echo = |e: &ChatEntry| e.line.kind == "Chat" && text(e).ends_with(said);
            let answers = |e: &ChatEntry| {
                answer.is_some_and(|kinds| kinds.contains(&e.line.kind.as_str()))
                    && e.slots.contains(slot)
            };
            wait("what was said and its answer", &|| {
                let new = new();
                new.iter().any(echo) && (answer.is_none() || new.iter().any(answers))
            });
            std::thread::sleep(Duration::from_millis(2500));
            let new = new();
            let mut seen = BTreeSet::new();
            for e in &new {
                assert!(
                    seen.insert((&e.line.kind, text(e))),
                    "twice: {} {}",
                    e.line.kind,
                    text(e)
                );
            }
            let said_at = new.iter().position(echo).unwrap();
            if let Some(answered_at) = new.iter().position(answers) {
                assert!(said_at < answered_at, "{said:?} shows after its answer");
            }
            read.set(new.last().unwrap().id + 1);
        };
        tokio::task::block_in_place(|| {
            for name in [&slot, &hint_slot] {
                wait("your slots connected", &|| {
                    r.shared.lock().unwrap()[name].state == ConnState::Connected
                });
            }
            r.say(&slot, "amethyst local test").unwrap();
            check(&slot, "amethyst local test", None);
            r.say(&slot, "!hint").unwrap();
            check(&slot, ": !hint", Some(&["CommandResult"]));
            r.say(&hint_slot, "!hint").unwrap();
            check(&hint_slot, ": !hint", Some(&["CommandResult"]));

            let status = || r.shared.lock().unwrap()[&hint_slot].clone();
            for (kind, name) in [
                (HintKind::Item, &hint_item),
                (HintKind::Location, &hint_location),
            ] {
                let before = status();
                let cost = hint_cost(before.hint_cost_pct, before.total);
                println!(
                    "{hint_slot}: {} points, cost {cost}, {kind:?} hint {name:?}",
                    before.hint_points
                );
                r.request_hint(&hint_slot, &hint(kind, name)).unwrap();
                let hinted = |st: &SlotStatus| {
                    st.hints.iter().any(|h| match kind {
                        HintKind::Item => h.receiving == hint_slot && &h.item == name,
                        HintKind::Location => h.finding == hint_slot && &h.location == name,
                    })
                };
                wait("hint in the slot's hints, points lowered", &|| {
                    let st = status();
                    hinted(&st) && st.hint_points == before.hint_points - cost
                });
                println!("  -> {} points", status().hint_points);
                check(
                    &hint_slot,
                    &format!(" {name}"),
                    Some(&["Hint", "CommandResult"]),
                );
            }
        });
        for h in runner.shared.lock().unwrap()[&hint_slot].hints.iter() {
            println!("{h:?}");
        }
        for e in runner.chat() {
            println!("{:>14} | {}", e.line.kind, text(&e));
        }
    }

    /// By hand, against a local AP server only: `AMETHYST_LOCAL_SERVER=127.0.0.1:38281
    /// AMETHYST_LOCAL_SLOTS=<your slots, comma-separated> cargo test --lib
    /// room::tests::local_hints_match -- --ignored --nocapture`.
    /// Runs your slots without logic and prints each one's hints, points and cost. Then, per slot, a
    /// second runner with that slot as its chat slot sends a bare `!hint` (free, lists the slot's
    /// hints as `Hint` lines) and the listing must equal the hint rows of that slot.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn local_hints_match_the_servers_listing() {
        let server = std::env::var("AMETHYST_LOCAL_SERVER").expect("set AMETHYST_LOCAL_SERVER");
        assert!(server.starts_with("127.0.0.1:") || server.starts_with("localhost:"));
        let mine: Vec<String> = std::env::var("AMETHYST_LOCAL_SLOTS")
            .expect("set AMETHYST_LOCAL_SLOTS")
            .split(',')
            .map(str::to_owned)
            .collect();
        let p = probe(&server, "", &mine[0]).await.unwrap();
        let room_for = |slots: &[String]| Room {
            server: server.clone(),
            known_slot: slots[0].clone(),
            seed_name: p.seed_name.clone(),
            my_slots: slots.to_vec(),
            slots: p.slots.clone(),
            team: p.team,
            ..room(&server, &[])
        };
        let wait = |what: &str, ok: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !ok() {
                assert!(
                    start.elapsed() < Duration::from_secs(120),
                    "timed out: {what}"
                );
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let all = room_for(&mine);
        let runner = RoomRunner::start(&all, "", &cache_dir("local-hints"), Default::default());
        let ov = tokio::task::block_in_place(|| {
            wait("your slots connected", &|| {
                runner
                    .snapshot()
                    .slots
                    .iter()
                    .filter(|r| r.mine)
                    .all(|r| r.state == ConnState::Connected && r.hint_points.is_some())
            });
            std::thread::sleep(Duration::from_secs(2));
            runner.snapshot()
        });
        type Key = (String, String, String, String, bool);
        let key = |h: &HintRow| {
            (
                h.receiving.clone(),
                h.item.clone(),
                h.finding.clone(),
                h.location.clone(),
                h.found,
            )
        };
        println!("{} hint rows in the overview", ov.hints.len());
        for r in ov.slots.iter().filter(|r| r.mine) {
            let ours: std::collections::BTreeSet<Key> = ov
                .hints
                .iter()
                .filter(|h| h.receiving == r.name || h.finding == r.name)
                .map(key)
                .collect();
            let solo = RoomRunner::start(
                &room_for(std::slice::from_ref(&r.name)),
                "",
                &cache_dir("local-hints-solo"),
                Default::default(),
            );
            let listed: std::collections::BTreeSet<Key> = tokio::task::block_in_place(|| {
                wait("solo chat slot connected", &|| {
                    solo.say(&r.name, "!hint").is_ok()
                });
                wait("!hint reply", &|| {
                    solo.chat().iter().any(|e| e.line.kind == "CommandResult")
                });
                std::thread::sleep(Duration::from_secs(1));
                solo.chat()
                    .iter()
                    .filter(|e| e.line.kind == "Hint")
                    .map(|e| {
                        let of = |k: crate::ap::print::ChatPartKind| {
                            e.line.parts.iter().filter(move |p| p.kind == k)
                        };
                        let players: Vec<_> = of(crate::ap::print::ChatPartKind::Player).collect();
                        let first = |k| of(k).next().unwrap().text.clone();
                        (
                            players[0].text.clone(),
                            first(crate::ap::print::ChatPartKind::Item),
                            players[1].text.clone(),
                            first(crate::ap::print::ChatPartKind::Location),
                            of(crate::ap::print::ChatPartKind::HintStatus)
                                .next()
                                .unwrap()
                                .flags
                                == Some(40),
                        )
                    })
                    .collect()
            });
            solo.stop();
            let count = |s: &std::collections::BTreeSet<Key>| {
                let f = |k: &&Key| k.0 == r.name;
                let a = |k: &&Key| k.2 == r.name;
                let found = |k: &&Key| k.4;
                (
                    s.len(),
                    s.iter().filter(f).count(),
                    s.iter().filter(a).count(),
                    s.iter().filter(found).count(),
                )
            };
            println!(
                "{}: points {:?} cost {:?} | app (all, for, against, found) {:?} | server !hint {:?}",
                r.name,
                r.hint_points,
                r.hint_cost,
                count(&ours),
                count(&listed)
            );
            assert_eq!(ours, listed, "{}", r.name);
        }
    }

    /// By hand, against a local AP server only: `AMETHYST_LOCAL_SERVER=127.0.0.1:38281
    /// AMETHYST_LOCAL_SLOTS=<your slots, comma-separated> AMETHYST_ARCHIPELAGO=<AppImage or launcher>
    /// AMETHYST_LOCAL_HOME=<scratch folder> cargo test --lib room::tests::local_slots_show_logic
    /// -- --ignored --nocapture`.
    /// The scratch folder stands for the home: `data/Archipelago` in it holds copies of your `worlds`
    /// and `Players`. Prints each slot's logic by number, without names, then all must be ready.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn local_slots_show_logic() {
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
        let server = var("AMETHYST_LOCAL_SERVER");
        assert!(server.starts_with("127.0.0.1:") || server.starts_with("localhost:"));
        let mine: Vec<String> = (var("AMETHYST_LOCAL_SLOTS").split(','))
            .map(str::to_owned)
            .collect();
        let home = PathBuf::from(var("AMETHYST_LOCAL_HOME"));
        let config = home.join("test-config");
        let _ = std::fs::remove_dir_all(&config);
        for folder in ["tmp", "run"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        let worlds = home.join("data/Archipelago/worlds");
        crate::archipelago::install(&worlds).unwrap();
        let archipelago = PathBuf::from(var("AMETHYST_ARCHIPELAGO"));
        crate::settings::save_archipelago(&config, &archipelago).unwrap();

        let p = probe(&server, "", &mine[0]).await.unwrap();
        let room = Room {
            server: server.clone(),
            known_slot: mine[0].clone(),
            seed_name: p.seed_name,
            my_slots: mine.clone(),
            slots: p.slots,
            team: p.team,
            ..room(&server, &[])
        };
        let places = crate::archipelago::Places::new(home.join("home"), home.join("data"), None);
        let logic = Source {
            config_dir: config.clone(),
            command: Box::new(move || {
                let mut command = crate::app::helper_command(&config, &places)?;
                for (name, folder) in [
                    ("HOME", "home"),
                    ("TMPDIR", "tmp"),
                    ("XDG_CACHE_HOME", "cache"),
                    ("XDG_CONFIG_HOME", "config"),
                    ("XDG_DATA_HOME", "data"),
                    ("XDG_STATE_HOME", "state"),
                    ("XDG_RUNTIME_DIR", "run"),
                ] {
                    command.env(name, home.join(folder));
                }
                Ok(command)
            }),
        };
        let config = logic.config_dir.clone();
        let start = Instant::now();
        let runner = RoomRunner::start(&room, "", &cache_dir("local-logic"), logic);
        let mut ready = 0;
        tokio::task::block_in_place(|| {
            let mut waiting: Vec<_> = mine.iter().enumerate().collect();
            while !waiting.is_empty() && start.elapsed() < Duration::from_secs(240) {
                std::thread::sleep(Duration::from_millis(100));
                waiting.retain(|(i, name)| {
                    let slot = runner.slot_detail(name).unwrap();
                    let logic = match &slot.logic {
                        SlotLogic::Loading => return true,
                        SlotLogic::Unavailable { why, .. } => format!("{why:?}"),
                        logic => {
                            ready += 1;
                            format!("{logic:?}")
                        }
                    };
                    println!(
                        "slot {}: {:.1} s, {logic}, {} missing, uses a yaml: {}, for its options: {}",
                        i + 1,
                        start.elapsed().as_secs_f32(),
                        slot.missing.len(),
                        slot.uses_yaml,
                        slot.options_from_yaml,
                    );
                    false
                });
            }
        });
        runner.stop();
        // It holds copies of your YAMLs.
        std::fs::remove_dir_all(&config).unwrap();
        assert_eq!(ready, mine.len(), "slots with logic");
    }
}
