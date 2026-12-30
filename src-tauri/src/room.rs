//! A room: probe it once at setup, then run one connection per player slot (yours full, the others
//! status-only). Hosted rooms connect your slots only and read the others from the WebHost tracker
//! API. Passwords come in as parameters; this module never touches the keyring.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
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
    ChatBuffer, ChatEntry, ConnState, HintRow, Shared, SlotConfig, SlotStatus, TextLink, hint_cost,
    jittered, now_ms, spawn_slot,
};
use crate::logic::{self, LogicState, Msg, Outgoing, SlotPack};
use crate::pack::Pack;
use crate::pack::items::Action;
use crate::pack::rules::AccessibilityLevel;
use crate::packui::{PackState, PackUi};
use crate::rooms::{ProbeSlot, Room, RoomId};
use crate::slots::{Overrides, PackChoice, SlotPrefs};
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
    /// The chat slot is not connected (or there is none). Nothing is queued.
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
    /// The runner's id, new on every (re)start, 0 with none. Chat ids restart per runner.
    pub runner: u64,
    pub seed_name: String,
    pub banner: Option<RoomBanner>,
    /// Set for the runner's lifetime by [`RoomRunner::set_notice`]; the UI may dismiss it.
    pub notice: Option<RoomNotice>,
    /// The slot whose connection carries the room's chat; null with none of yours.
    pub chat_slot: Option<String>,
    pub slots: Vec<SlotRow>,
    /// Every hint about your slots (as receiver or finder), once each, unfound first, then by
    /// receiver, then by item.
    /// ponytail: re-sent on every emit; a revision-gated pull (like `get_pack_state`) if it grows.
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
    /// Your slots' logic; null for the others'.
    pub logic: Option<SlotLogic>,
    /// Your slots' hint points and what one hint costs; null for the others'.
    pub hint_points: Option<i64>,
    pub hint_cost: Option<i64>,
    /// See [`is_stuck`].
    pub stuck: bool,
}

/// `ClientStatus` GOAL: the slot reached its goal. The server never undoes it.
pub const CLIENT_GOAL: i64 = 30;

/// One slot as the notifications compare it.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotView {
    pub name: String,
    pub mine: bool,
    /// Whether you silenced the slot. Never for the others'.
    pub muted: bool,
    /// See [`SlotRow::goal_status`].
    pub goal_status: Option<i64>,
    /// Your slot's hints; None until its first list is read, and for the others'.
    pub hints: Option<Arc<Vec<HintRow>>>,
    /// Names the ids of [`CaughtUp::items`] and [`CaughtUp::goal`]. Empty until your slot first
    /// connects, and for the others'.
    pub names: GameNames,
    pub logic: LogicView,
}

/// A slot's logic as the notifications compare it.
#[derive(Debug, Clone, PartialEq)]
pub enum LogicView {
    /// No pack, one that maps nothing or failed, or someone else's slot.
    Unavailable,
    /// Not connected, or the latest report doesn't cover this connection's items and the pack's
    /// data-storage reads yet.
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
    /// See [`logic::Seen::manual`].
    pub manual: u64,
    /// See [`is_stuck`].
    pub stuck: bool,
    /// None when the slot's goal is not known.
    pub goal: Option<Goal>,
    /// The pack that gave the levels.
    pub pack: PackId,
    /// See [`logic::Seen::overrides`].
    pub overrides: Arc<Overrides>,
}

/// What makes two packs give the same logic. Saved (see `notify::RoomBaseline`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackId {
    pub uid: String,
    pub variant: String,
    /// Empty when the manifest gives none.
    pub version: String,
}

/// The location of a slot's goal, as the notifications compare it. Saved, like [`PackId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub location: i64,
    /// Whether the pack's rules put it at `Normal` ([`logic::LogicReport::rule_level`]), even when
    /// it is checked or the slot doesn't contain it. False without a level.
    pub in_logic: bool,
}

/// The locations of `missing` whose best section level is `Normal`.
fn in_logic(
    missing: &BTreeSet<i64>,
    levels: &BTreeMap<i64, AccessibilityLevel>,
) -> impl Iterator<Item = i64> {
    (missing.iter().copied()).filter(|id| levels.get(id) == Some(&AccessibilityLevel::Normal))
}

/// What makes two hint rows the same hint, in display order (receiver, then item).
pub(crate) fn hint_key(h: &HintRow) -> (&str, &str, &str, &str) {
    (&h.receiving, &h.item, &h.finding, &h.location)
}

/// A slot is stuck when its pack is Ready with 0 checks in logic, its goal is not done
/// ([`CLIENT_GOAL`]) and it has locations left. Others' slots (no logic), slots without a pack,
/// and slots still loading or failed never are.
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

/// Serialised as `{"kind": "Loading"}`, `{"kind": "Ready", "detail": {"in_logic", "pack", "errors"}}`,
/// `{"kind": "NoPack", "detail": {"errors"}}`, `{"kind": "Failed", "detail": "…"}`.
/// `errors`: how many errors the pack logged (a pack whose mapping resolves nothing is `NoPack`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum SlotLogic {
    Loading,
    /// `in_logic`: missing locations whose best section level is `Normal`; `pack`: its name.
    Ready {
        in_logic: usize,
        pack: String,
        errors: usize,
    },
    NoPack {
        errors: usize,
    },
    Failed(String),
}

/// The pack a slot runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackRef {
    pub uid: String,
    pub name: String,
    pub version: String,
    pub variant: String,
}

impl PackRef {
    fn of(p: &Pack) -> PackRef {
        PackRef {
            uid: p.manifest.package_uid.clone(),
            name: p.manifest.name.clone(),
            version: p.manifest.version.clone(),
            variant: p.variant.clone(),
        }
    }
}

/// A slot's saved [`PackChoice`], serialised as `{"kind": "Auto"}`, `{"kind": "None"}`,
/// `{"kind": "Pack", "detail": {"uid", "variant"}}`; also `set_slot_pack`'s argument.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail")]
pub enum SlotChoice {
    Auto,
    None,
    Pack { uid: String, variant: String },
}

impl From<PackChoice> for SlotChoice {
    fn from(c: PackChoice) -> SlotChoice {
        match c {
            PackChoice::Auto => SlotChoice::Auto,
            PackChoice::None => SlotChoice::None,
            PackChoice::Pack { uid, variant } => SlotChoice::Pack { uid, variant },
        }
    }
}

impl From<SlotChoice> for PackChoice {
    fn from(c: SlotChoice) -> PackChoice {
        match c {
            SlotChoice::Auto => PackChoice::Auto,
            SlotChoice::None => PackChoice::None,
            SlotChoice::Pack { uid, variant } => PackChoice::Pack { uid, variant },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemCount {
    pub name: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MissingLocation {
    pub id: i64,
    pub name: String,
    /// The location's best section level; null without a pack level for it.
    pub level: Option<AccessibilityLevel>,
}

/// A slot's goal, for its page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoalDetail {
    /// The location's name.
    pub location: String,
    /// Whether you picked it, even if it is the known one.
    pub picked: bool,
    /// See [`logic::LogicReport::rule_level`]: like [`MissingLocation::level`], but never `Cleared`.
    pub level: Option<AccessibilityLevel>,
}

/// Pack errors a [`SlotDetail`] carries at most.
const DETAIL_ERRORS: usize = 20;

/// One of your slots, for its page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlotDetail {
    pub name: String,
    pub game: String,
    pub logic: SlotLogic,
    pub pack: Option<PackRef>,
    pub choice: SlotChoice,
    /// See [`SlotPrefs::muted`].
    pub muted: bool,
    /// Your pick, else the known goal; null with neither.
    pub goal: Option<GoalDetail>,
    /// The folders searched for packs.
    pub pack_dirs: Vec<String>,
    /// The pack's first errors.
    pub errors: Vec<String>,
    /// Received items grouped by name, sorted by name.
    pub items: Vec<ItemCount>,
    /// Missing locations sorted by name.
    pub missing: Vec<MissingLocation>,
}

/// Connects once as `slot` (status-only), stops at `Connected` and closes.
pub async fn probe(server: &str, password: &str, slot: &str) -> Result<RoomProbe, ProbeError> {
    let mut session = Session::status_only(slot, password, &crate::ap::run_uuid());
    let connected = Notify::new();
    let res = net::run(
        server,
        &mut session,
        None,
        |_, ev| {
            if matches!(ev, HandlerEvent::Clear(_)) {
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
/// across app restarts too (`pack:` image URLs hold them and are cached as immutable).
fn next_runner_id() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    NEXT_RUNNER.fetch_max(now, Ordering::Relaxed);
    NEXT_RUNNER.fetch_add(1, Ordering::Relaxed) + 1
}

/// The connections of one active room.
pub struct RoomRunner {
    /// Unique per runner in this process (see [`Overview::runner`]).
    id: u64,
    room_id: RoomId,
    seed_name: String,
    /// The server this runner connects to (`rooms.json` may hold a newer one).
    server: String,
    /// Each slot and whether it is yours, in the room's order.
    slots: Vec<(ProbeSlot, bool)>,
    /// Hosted: only your slots connect.
    hosted: bool,
    shared: Shared,
    changed: watch::Receiver<()>,
    /// Pings `changed` for runner-level changes ([`Self::set_notice`], [`Self::set_slot_prefs`]).
    ping: watch::Sender<()>,
    /// Name of the slot with the text connection.
    chat_slot: Option<String>,
    /// Outbound queue of each of your slots' connections.
    outbound: BTreeMap<String, mpsc::UnboundedSender<Outgoing>>,
    /// Your slots that run a pack, with the pack.
    packs: BTreeMap<String, PackRef>,
    /// Your slots that run a pack, with their engine's command sender and the pack (its files
    /// are served by the `pack:` scheme).
    engines: BTreeMap<String, (std::sync::mpsc::Sender<Msg>, Pack)>,
    chat: watch::Receiver<ChatBuffer>,
    /// Set after [`POLL_FAILURES`] failed tracker polls in a row, cleared by the next success.
    tracker_down: Arc<AtomicBool>,
    notice: Mutex<Option<RoomNotice>>,
    /// By slot name; a slot without an entry has the defaults.
    prefs: Mutex<BTreeMap<String, SlotPrefs>>,
    tasks: Vec<JoinHandle<()>>,
}

impl RoomRunner {
    /// Spawns one connection per slot of `room` (call inside a tokio runtime). Your slots are
    /// spawned first; the handshake gate is fair, so they connect first. The chat slot (the
    /// room's `known_slot` if it is yours, else your first slot) is the only text connection.
    ///
    /// With `room.web_tracker`, only your slots connect; one task polls the tracker API for the
    /// others. Their rows stay `Connecting` until the first successful poll.
    ///
    /// `packs`: your slots' packs by slot name (see `app::slot_packs`); a slot without one is
    /// `NoPack`.
    pub fn start(
        room: &Room,
        password: &str,
        cache_dir: &Path,
        packs: BTreeMap<String, SlotPack>,
    ) -> Self {
        Self::start_with(room, password, cache_dir, packs, POLL, jittered)
    }

    /// [`Self::start`] with each of your slots' pack (by slot name; others are ignored), the
    /// tracker poll intervals and the reconnect delay given.
    pub(crate) fn start_with(
        room: &Room,
        password: &str,
        cache_dir: &Path,
        mut packs: BTreeMap<String, SlotPack>,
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
        let (chat_tx, chat) = watch::channel(ChatBuffer::default());
        let mut outbound_txs = BTreeMap::new();
        let mut pack_names = BTreeMap::new();
        let mut engines = BTreeMap::new();
        let mut order: Vec<_> = slots
            .iter()
            .filter(|(_, mine)| *mine || room.web_tracker.is_none())
            .collect();
        order.sort_by_key(|(_, mine)| !mine);
        let mut tasks: Vec<_> = order
            .into_iter()
            .map(|(s, mine)| {
                let (out_tx, outbound) = mpsc::unbounded_channel();
                let engine = packs.remove(&s.name).filter(|_| *mine).map(|p| {
                    pack_names.insert(s.name.clone(), PackRef::of(&p.pack));
                    let pack = p.pack.clone();
                    let h = logic::spawn(p, out_tx.clone());
                    engines.insert(s.name.clone(), (h.commands(), pack));
                    h
                });
                if *mine {
                    outbound_txs.insert(s.name.clone(), out_tx);
                }
                let text = (chat_name.as_ref() == Some(&s.name)).then(|| TextLink {
                    mine: my_numbers.clone(),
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
                    text,
                    outbound: mine.then_some(outbound),
                    engine,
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
            seed_name: room.seed_name.clone(),
            server: room.server.clone(),
            slots,
            hosted: room.web_tracker.is_some(),
            shared,
            changed,
            ping: tx,
            chat_slot: chat_name,
            outbound: outbound_txs,
            packs: pack_names,
            engines,
            chat,
            tracker_down,
            notice: Mutex::new(None),
            prefs: Mutex::default(),
            tasks,
        }
    }

    /// Shown in every later [`Self::snapshot`]; pings [`Self::subscribe`] so it is emitted at once.
    pub fn set_notice(&self, notice: RoomNotice) {
        *self.notice.lock().unwrap() = Some(notice);
        self.ping.send_replace(());
    }

    /// Applies `prefs` to your slot `name` from now on, without a reconnect. Pings
    /// [`Self::subscribe`], like [`Self::set_notice`].
    pub fn set_slot_prefs(&self, name: &str, prefs: SlotPrefs) {
        self.prefs.lock().unwrap().insert(name.to_owned(), prefs);
        self.ping.send_replace(());
    }

    fn slot_prefs(&self, name: &str) -> SlotPrefs {
        let prefs = self.prefs.lock().unwrap();
        prefs.get(name).copied().unwrap_or_default()
    }

    pub fn seed_name(&self) -> &str {
        &self.seed_name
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
                    st.failures >= STUCK_AFTER && !matches!(st.state, ConnState::Refused(_))
                })
            })
    }

    /// Closes every connection. Idempotent; dropping the runner does the same.
    pub fn stop(&self) {
        for t in &self.tasks {
            t.abort();
        }
    }

    /// Changes whenever any slot's status does.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.clone()
    }

    /// Sends `text` as `Say` on the chat slot's connection, which must be `Connected`.
    pub fn say(&self, text: &str) -> Result<(), SayError> {
        let text = text.trim();
        if !say_text_ok(text) {
            return Err(SayError::Invalid);
        }
        let chat = self.chat_slot.as_deref().ok_or(SayError::NotConnected)?;
        self.say_on(chat, text)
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
    /// The server answers in text, which a `NoText` connection never sees, so what it would only
    /// explain is refused here: the name must be exactly one of the slot's game's item (or
    /// location) names and the slot must afford the hint. Success shows as a new hint in the
    /// slot's [`SlotStatus::hints`].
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
        self.chat.borrow().lines.iter().cloned().collect()
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// Changes whenever a chat line arrives.
    pub fn subscribe_chat(&self) -> watch::Receiver<ChatBuffer> {
        self.chat.clone()
    }

    pub fn snapshot(&self) -> Overview {
        let map = self.shared.lock().unwrap();
        let mut hints: Vec<HintRow> = Vec::new();
        let slots: Vec<SlotRow> = self
            .slots
            .iter()
            .map(|(s, mine)| {
                let st = map.get(&s.name).cloned().unwrap_or_default();
                let logic = mine.then(|| self.logic(&s.name, &st));
                if *mine {
                    hints.extend(st.hints.iter().cloned());
                }
                SlotRow {
                    stuck: is_stuck(logic.as_ref(), st.goal_status, st.checked, st.total),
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
            runner: self.id,
            seed_name: self.seed_name.clone(),
            banner,
            notice: self.notice.lock().unwrap().clone(),
            chat_slot: self.chat_slot.clone(),
            slots,
            hints,
        }
    }

    /// Every slot of the room, for `notify::Notifier`.
    pub fn views(&self) -> Vec<SlotView> {
        let map = self.shared.lock().unwrap();
        self.slots
            .iter()
            .map(|(s, mine)| {
                let st = map.get(&s.name);
                SlotView {
                    name: s.name.clone(),
                    mine: *mine,
                    muted: *mine && self.slot_prefs(&s.name).muted,
                    goal_status: st.and_then(|st| st.goal_status),
                    hints: st
                        .filter(|st| *mine && st.hints_read)
                        .map(|st| st.hints.clone()),
                    names: st
                        .filter(|_| *mine)
                        .map(|st| st.names.clone())
                        .unwrap_or_default(),
                    logic: st
                        .filter(|_| *mine)
                        .map_or(LogicView::Unavailable, |st| self.logic_view(&s.name, st)),
                }
            })
            .collect()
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

    /// Your slot `slot`'s game's names; None until they are loaded (it never connected).
    pub fn loaded_names(&self, slot: &str) -> Option<GameNames> {
        let names = self.shared.lock().unwrap().get(slot)?.names.clone();
        (!names.location_names().is_empty()).then_some(names)
    }
}

impl RoomRunner {
    /// Your slot `name`'s logic, from its status.
    fn logic(&self, name: &str, st: &SlotStatus) -> SlotLogic {
        let Some(pack) = self.packs.get(name) else {
            return SlotLogic::NoPack { errors: 0 };
        };
        let Some(report) = &st.logic else {
            return SlotLogic::Loading;
        };
        match &report.state {
            LogicState::Loading => SlotLogic::Loading,
            LogicState::NoPack => SlotLogic::NoPack {
                errors: report.error_total,
            },
            LogicState::Failed(e) => SlotLogic::Failed(e.clone()),
            LogicState::Ready => SlotLogic::Ready {
                in_logic: in_logic(&st.missing, &report.location_levels).count(),
                pack: pack.name.clone(),
                errors: report.error_total,
            },
        }
    }

    /// The location of your slot `name`'s goal: your pick, else the known one.
    fn goal(&self, name: &str, st: &SlotStatus) -> Option<i64> {
        self.slot_prefs(name).goal.or(st.goal)
    }

    /// Your slot `name`'s logic for [`Self::views`].
    fn logic_view(&self, name: &str, st: &SlotStatus) -> LogicView {
        let logic = self.logic(name, st);
        let (report, pack) = match (&logic, &st.logic, self.packs.get(name)) {
            (SlotLogic::NoPack { .. } | SlotLogic::Failed(_), ..) => return LogicView::Unavailable,
            (SlotLogic::Ready { .. }, Some(report), Some(pack)) => (report, pack),
            _ => return LogicView::Behind,
        };
        let seen = &report.seen;
        if st.state != ConnState::Connected
            || seen.epoch != st.epoch
            || seen.items != st.items.len()
            || seen.waiting != 0
        {
            return LogicView::Behind;
        }
        LogicView::CaughtUp(CaughtUp {
            epoch: st.epoch,
            in_logic: in_logic(&st.missing, &report.location_levels).collect(),
            items: st.items.clone(),
            checked: st.checked,
            manual: seen.manual,
            stuck: is_stuck(Some(&logic), st.goal_status, st.checked, st.total),
            goal: self.goal(name, st).map(|location| Goal {
                location,
                in_logic: report.rule_level(location) == Some(AccessibilityLevel::Normal),
            }),
            pack: PackId {
                uid: pack.uid.clone(),
                variant: pack.variant.clone(),
                version: pack.version.clone(),
            },
            overrides: seen.overrides.clone(),
        })
    }

    /// Your slot `name`'s page; None for the others' slots. `choice` and `pack_dirs` come from
    /// the caller (saved choice, folders searched).
    pub fn slot_detail(
        &self,
        name: &str,
        choice: SlotChoice,
        pack_dirs: Vec<String>,
    ) -> Option<SlotDetail> {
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
        let mut items = BTreeMap::<String, usize>::new();
        for &id in st.items.iter() {
            *items.entry(st.names.item_name(id)).or_default() += 1;
        }
        let levels = st.logic.as_ref().map(|r| &r.location_levels);
        let level = |id| levels.and_then(|l| l.get(&id)).copied();
        let prefs = self.slot_prefs(name);
        let mut missing: Vec<MissingLocation> = st
            .missing
            .iter()
            .map(|&id| MissingLocation {
                id,
                name: st.names.location_name(id),
                level: level(id),
            })
            .collect();
        missing.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        Some(SlotDetail {
            name: name.to_owned(),
            game: slot.game.clone(),
            logic: self.logic(name, &st),
            pack: self.packs.get(name).cloned(),
            choice,
            muted: prefs.muted,
            goal: self.goal(name, &st).map(|id| GoalDetail {
                location: st.names.location_name(id),
                picked: prefs.goal.is_some(),
                level: st.logic.as_ref().and_then(|r| r.rule_level(id)),
            }),
            pack_dirs,
            errors: st
                .logic
                .iter()
                .flat_map(|r| r.errors.iter().take(DETAIL_ERRORS).cloned())
                .collect(),
            items: items
                .into_iter()
                .map(|(name, count)| ItemCount { name, count })
                .collect(),
            missing,
        })
    }
}

/// A mouse button on an item (`trackerview.cpp:234-247`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum ItemButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl From<ItemButton> for Action {
    fn from(b: ItemButton) -> Action {
        match b {
            ItemButton::Left => Action::Primary,
            ItemButton::Right => Action::Secondary,
            ItemButton::Middle => Action::Toggle,
            ItemButton::Back => Action::Prev,
            ItemButton::Forward => Action::Next,
        }
    }
}

/// A mouse button on a popover section: Left clears a chest, Right un-clears one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum SectionButton {
    Left,
    Right,
}

/// The pack UI commands. Every one refuses a slot that isn't yours or has no pack.
impl RoomRunner {
    fn engine(&self, name: &str) -> Result<&(std::sync::mpsc::Sender<Msg>, Pack), String> {
        if !self.slots.iter().any(|(s, mine)| *mine && s.name == name) {
            return Err("not one of your slots".into());
        }
        self.engines.get(name).ok_or_else(|| "no pack".into())
    }

    /// Your slot `name`'s pack, to read its files from (a cheap clone).
    pub fn pack(&self, name: &str) -> Result<Pack, String> {
        Ok(self.engine(name)?.1.clone())
    }

    fn send(&self, name: &str, msg: Msg) -> Result<(), String> {
        self.engine(name)?
            .0
            .send(msg)
            .map_err(|_| "no pack".to_owned())
    }

    /// Reads `name`'s latest report; None before its first one.
    fn report<T>(
        &self,
        name: &str,
        f: impl FnOnce(&logic::LogicReport) -> Option<T>,
    ) -> Result<Option<T>, String> {
        self.engine(name)?;
        let map = self.shared.lock().unwrap();
        Ok(map.get(name).and_then(|st| st.logic.as_ref()).and_then(f))
    }

    /// Your slot `name`'s pack UI; None until the pack has evaluated once.
    pub fn pack_ui(&self, name: &str) -> Result<Option<Arc<PackUi>>, String> {
        self.report(name, |r| r.ui.clone())
    }

    /// Your slot `name`'s pack state; None before there is one or while its `rev` is `since`.
    pub fn pack_state(
        &self,
        name: &str,
        since: Option<u64>,
    ) -> Result<Option<Arc<PackState>>, String> {
        self.report(name, |r| {
            r.pack_state.clone().filter(|s| Some(s.rev) != since)
        })
    }

    pub fn click_item(&self, name: &str, code: &str, button: ItemButton) -> Result<(), String> {
        let msg = Msg::ClickItem {
            code: code.to_owned(),
            action: button.into(),
        };
        self.send(name, msg)
    }

    /// Section `index` of location ID `loc` (out of range: no-op on the engine).
    pub fn click_section(
        &self,
        name: &str,
        loc: &str,
        index: usize,
        button: SectionButton,
    ) -> Result<(), String> {
        let msg = Msg::ClickSection {
            loc: loc.to_owned(),
            index,
            clear: button == SectionButton::Left,
        };
        self.send(name, msg)
    }

    pub fn reset_overrides(&self, name: &str) -> Result<(), String> {
        self.send(name, Msg::ResetOverrides)
    }
}

/// Reads totals once (retrying until they come), then checked counts every `every.ok` (`every.err`
/// after a failure), into the rows of `others` (`(slot number, name)`, of `team`). Goal status is
/// left to the full connections' data storage reads.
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
        open: usize,
        /// `(name, items_handling)` of every Connect.
        pub(crate) connects: Vec<(String, i64)>,
        /// `(name, tags)` of every Connect.
        tags: Vec<(String, Value)>,
        /// `(name, text)` of every Say.
        says: Vec<(String, String)>,
    }

    /// Team 0: P1..P5 play, slot 6 is a group. Team 1 has the same players.
    fn slot_info() -> Value {
        let mut m = serde_json::Map::new();
        for n in 1..=5 {
            m.insert(
                n.to_string(),
                json!({"name": format!("P{n}"), "game": "Pokemon Emerald", "type": 1}),
            );
        }
        m.insert(
            "6".into(),
            json!({"name": "Group", "game": "Pokemon Emerald", "type": 2}),
        );
        Value::Object(m)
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
                    ws.send(Message::text(json!([room_info()]).to_string()))
                        .await
                        .unwrap();
                    while let Some(Ok(Message::Text(t))) = ws.next().await {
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
            {"cmd": "Connected", "team": 0, "slot": slot, "players": players(),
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
        assert_eq!(o.banner, Some(RoomBanner::PasswordRejected));
        let p1 = &o.slots[0];
        assert_eq!(
            (p1.name.as_str(), p1.game.as_str(), p1.mine),
            ("P1", "Pokemon Emerald", true)
        );
        assert_eq!((p1.checked, p1.total, p1.goal_status), (2, 4, None));
        let p2 = &o.slots[1];
        assert!(!p2.mine);
        assert_eq!((p2.checked, p2.total), (2, 4));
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

    #[tokio::test]
    async fn views_carry_logic_only_when_it_is_caught_up() {
        use AccessibilityLevel::*;
        let mut runner = RoomRunner::start(
            &room("ws://127.0.0.1:1", &["P1", "P2"]),
            "",
            &cache_dir("views-logic"),
            Default::default(),
        );
        runner.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mini = PackRef {
            uid: "mini".into(),
            name: "Mini".into(),
            version: "1".into(),
            variant: "v".into(),
        };
        runner.packs.insert("P1".into(), mini);
        let overrides = Arc::new(Overrides {
            sections: [("Cave/A".to_owned(), 1)].into(),
            ..Default::default()
        });
        let seen = logic::Seen {
            epoch: 2,
            items: 2,
            waiting: 0,
            manual: 5,
            overrides: overrides.clone(),
        };
        let report = logic::LogicReport {
            state: LogicState::Ready,
            location_levels: Arc::new(
                [
                    (3, Normal),
                    (4, SequenceBreak),
                    (5, Normal),
                    (7, Normal),
                    (8, Cleared),
                    (10, Cleared),
                ]
                .into(),
            ),
            cleared_rule_levels: Arc::new([(8, Normal), (10, None)].into()),
            errors: Arc::default(),
            error_total: 0,
            ui: Option::None,
            pack_state: Option::None,
            seen: seen.clone(),
        };
        let caught_up = SlotStatus {
            state: ConnState::Connected,
            epoch: 2,
            checked: 1,
            total: 5,
            missing: Arc::new([3, 4, 5, 6].into()),
            items: Arc::new(vec![13, 20]),
            logic: Some(report.clone()),
            ..SlotStatus::default()
        };
        let view = |st: &SlotStatus| {
            let mut map = runner.shared.lock().unwrap();
            map.insert("P1".into(), st.clone());
            drop(map);
            runner.views().swap_remove(0).logic
        };
        let with = |state, seen| {
            Some(logic::LogicReport {
                state,
                seen,
                ..report.clone()
            })
        };

        let ready = LogicView::CaughtUp(CaughtUp {
            epoch: 2,
            in_logic: [3, 5].into(),
            items: Arc::new(vec![13, 20]),
            checked: 1,
            manual: 5,
            stuck: false,
            goal: Option::None,
            pack: PackId {
                uid: "mini".into(),
                variant: "v".into(),
                version: "1".into(),
            },
            overrides,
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

        // 3 is missing and in logic, 7 is in logic but not in the slot, 8 is checked and in logic,
        // 10 is checked but out of logic, 9 has no level.
        for (location, in_logic) in [
            (3, true),
            (7, true),
            (4, false),
            (8, true),
            (10, false),
            (9, false),
        ] {
            let st = SlotStatus {
                goal: Some(location),
                ..caught_up.clone()
            };
            let LogicView::CaughtUp(l) = view(&st) else {
                panic!("not caught up");
            };
            assert_eq!(l.goal, Some(Goal { location, in_logic }));
            assert_eq!(l.in_logic, [3, 5].into(), "the goal changes nothing else");
        }

        // A goal that another player's `collect` checked comes into logic later: one line, once.
        // Getting checked when it was in logic already is not news.
        let checked_goal = |level| SlotStatus {
            goal: Some(8),
            logic: Some(logic::LogicReport {
                cleared_rule_levels: Arc::new([(8, level)].into()),
                ..report.clone()
            }),
            ..caught_up.clone()
        };
        let mut open = checked_goal(Normal);
        let levels = &mut open.logic.as_mut().unwrap().location_levels;
        Arc::make_mut(levels).insert(8, Normal);
        for (before, body) in [
            (checked_goal(None), &["Goal in logic: Unknown"][..]),
            (open, &[]),
        ] {
            let (mut notifier, mut now) = (Notifier::default(), Instant::now());
            let mut notes = |st: &SlotStatus| {
                view(st);
                notes(&mut notifier, &mut now, &runner)
            };
            let nothing: [&str; 0] = [];
            assert_eq!(notes(&before), nothing);
            assert_eq!(notes(&checked_goal(Normal)), body);
            assert_eq!(notes(&checked_goal(Normal)), nothing, "reported once");
        }

        // Your pick replaces the known goal, until you clear it.
        let known = SlotStatus {
            goal: Some(4),
            ..caught_up.clone()
        };
        for (pick, location, in_logic) in [
            (Some(3), 3, true),
            (Some(9), 9, false),
            (Option::None, 4, false),
        ] {
            let prefs = SlotPrefs {
                goal: pick,
                ..Default::default()
            };
            runner.set_slot_prefs("P1", prefs);
            let LogicView::CaughtUp(l) = view(&known) else {
                panic!("not caught up");
            };
            assert_eq!(l.goal, Some(Goal { location, in_logic }), "{pick:?}");
        }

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
                "no report yet",
                SlotStatus {
                    logic: Option::None,
                    ..caught_up.clone()
                },
            ),
            (
                "loading",
                SlotStatus {
                    logic: with(LogicState::Loading, seen.clone()),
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
            (
                "waiting for a key",
                SlotStatus {
                    logic: with(
                        LogicState::Ready,
                        logic::Seen {
                            waiting: 1,
                            ..seen.clone()
                        },
                    ),
                    ..caught_up.clone()
                },
            ),
        ] {
            assert_eq!(view(&st), LogicView::Behind, "{what}");
        }
        for state in [LogicState::NoPack, LogicState::Failed("x".into())] {
            let st = SlotStatus {
                logic: with(state, seen.clone()),
                ..caught_up.clone()
            };
            assert_eq!(view(&st), LogicView::Unavailable);
        }
        // P2 is yours without a pack; P3 is not yours.
        let views = runner.views();
        assert_eq!(views[1].logic, LogicView::Unavailable);
        assert_eq!(views[2].logic, LogicView::Unavailable);
    }

    #[tokio::test]
    async fn a_connected_slot_catches_up_once_its_packs_keys_are_answered() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        // Location 3 opens with the answer to the key asked for in Clear.
        let pack = crate::engine::temp_pack(
            "catch-up",
            r#"Tracker:AddItems("items.json")
            Tracker:AddLocations("locations.json")
            LOCATION_MAPPING = { [3] = "@Cave/Chest", [4] = "@Cave/Locked" }
            Archipelago:AddClearHandler("t", function() Archipelago:Get({ "events", "more" }) end)
            Archipelago:AddRetrievedHandler("t", function(key)
                if key == "more" then Tracker:FindObjectForCode("key").Active = true end
            end)"#,
        );
        let dir = std::env::temp_dir().join(format!(
            "amethyst-temp-pack-catch-up-{}",
            std::process::id()
        ));
        std::fs::write(
            dir.join("items.json"),
            r#"[{"name": "Key", "type": "toggle", "codes": "key"}]"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("locations.json"),
            r#"[{"name": "Cave", "sections": [
                {"name": "Chest", "access_rules": ["key"]},
                {"name": "Locked", "access_rules": ["never"]}]}]"#,
        )
        .unwrap();
        let runner = RoomRunner::start_with(
            &room(&addr, &["P1"]),
            "",
            &cache_dir("catch-up"),
            [("P1".to_owned(), pack.into())].into(),
            POLL,
            jittered,
        );
        let logic = || runner.views().swap_remove(0).logic;
        // The items may be in before the answers, never the other way round: nothing is caught
        // up with 3 items and no key.
        wait_until(
            "P1 caught up",
            || matches!(logic(), LogicView::CaughtUp(l) if l.items.len() == 3),
        )
        .await;
        let LogicView::CaughtUp(got) = logic() else {
            panic!("not caught up");
        };
        let pack = got.pack.clone();
        assert_eq!(
            LogicView::CaughtUp(got),
            LogicView::CaughtUp(CaughtUp {
                epoch: 1,
                in_logic: [3].into(),
                items: Arc::new(vec![13, 13, 20]),
                checked: 2,
                manual: 0,
                stuck: false,
                goal: None,
                pack,
                overrides: Default::default(),
            })
        );
        runner.stop();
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

    /// Takes P1's next connection, with these items, up to its pack's `Get` of "events", which is
    /// left unanswered.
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
        next_packet(&mut ws, |p| *p == json!({"cmd": "Get", "keys": ["events"]})).await;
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

    /// The pack reads "events" in its Clear handler. The answer opens 3, a Badge opens 4 and 5,
    /// and a second Badge opens 6.
    #[tokio::test]
    async fn a_runners_new_checks_give_notes_and_its_reconnects_none() {
        let pack = crate::engine::temp_pack(
            "new-checks",
            r#"Tracker:AddItems("items.json")
            Tracker:AddLocations("locations.json")
            LOCATION_MAPPING = { [3] = "@Cave/A", [4] = "@Cave/B", [5] = "@Cave/C", [6] = "@Cave/D" }
            local function item(code) return Tracker:FindObjectForCode(code) end
            Archipelago:AddClearHandler("t", function()
                item("key").Active = false
                item("badge").AcquiredCount = 0
                Archipelago:Get({ "events" })
            end)
            Archipelago:AddRetrievedHandler("t", function(key)
                if key == "events" then item("key").Active = true end
            end)
            Archipelago:AddItemHandler("t", function(_, id)
                if id == 20 then item("badge").AcquiredCount = item("badge").AcquiredCount + 1 end
            end)"#,
        );
        let dir = std::env::temp_dir().join(format!(
            "amethyst-temp-pack-new-checks-{}",
            std::process::id()
        ));
        std::fs::write(
            dir.join("items.json"),
            r#"[{"name": "Key", "type": "toggle", "codes": "key"},
                {"name": "Badge", "type": "consumable", "codes": "badge"}]"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("locations.json"),
            r#"[{"name": "Cave", "sections": [
                {"name": "A", "access_rules": ["key"]},
                {"name": "B", "access_rules": ["badge"]},
                {"name": "C", "access_rules": ["badge"]},
                {"name": "D", "access_rules": ["badge:2"]}]}]"#,
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut room = room(&format!("ws://{}", listener.local_addr().unwrap()), &["P1"]);
        room.slots.truncate(1);
        let runner = RoomRunner::start_with(
            &room,
            "",
            &cache_dir("new-checks"),
            [("P1".to_owned(), pack.into())].into(),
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
        let events = json!([{"cmd": "Retrieved", "keys": {"events": 1}}]);
        let (mut notifier, mut now) = (Notifier::default(), Instant::now());
        let mut notes = || notes(&mut notifier, &mut now, &runner);
        let nothing: [&str; 0] = [];

        // The first connection, answered late.
        let mut ws = connect_p1(&listener, &[13]).await;
        assert_eq!(logic(), LogicView::Behind);
        assert_eq!(notes(), nothing);
        send(&mut ws, events.clone()).await;
        caught_up(1, 1).await;
        assert_eq!(notes(), nothing);

        send(&mut ws, json!([received(1, &[20])])).await;
        caught_up(1, 2).await;
        assert_eq!(notes(), ["Badge → 2 new checks"]);

        // A dropped connection, then the same state again.
        drop(ws);
        let mut ws = connect_p1(&listener, &[13, 20]).await;
        assert_eq!(notes(), nothing);
        send(&mut ws, events.clone()).await;
        caught_up(2, 2).await;
        assert_eq!(notes(), nothing);

        // Another one, with a Badge received meanwhile.
        drop(ws);
        let mut ws = connect_p1(&listener, &[13, 20, 20]).await;
        assert_eq!(notes(), nothing);
        send(&mut ws, events).await;
        caught_up(3, 3).await;
        assert_eq!(notes(), ["Badge → 1 new check"]);
        runner.stop();
    }

    #[tokio::test]
    async fn your_rows_report_logic_and_the_others_none() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        // P1 runs minipack (no LOCATION_MAPPING: NoPack); a pack for P2 (not yours) is ignored.
        let packs = ["P1", "P2"]
            .map(|n| (n.to_owned(), Pack::open(&dir).unwrap().into()))
            .into();
        let mut runner = RoomRunner::start_with(
            &room(&addr, &["P1", "P3"]),
            "",
            &cache_dir("logic"),
            packs,
            POLL,
            jittered,
        );
        assert_eq!(runner.packs.keys().collect::<Vec<_>>(), ["P1"]);
        let logic = |r: &RoomRunner| -> Vec<_> {
            r.snapshot()
                .slots
                .into_iter()
                .map(|row| row.logic)
                .collect()
        };
        wait_until("P1's pack loaded", || {
            matches!(logic(&runner)[0], Some(SlotLogic::NoPack { .. }))
        })
        .await;
        // minipack logs errors (missing and broken scripts) but maps nothing; P3 has no pack.
        let no = |errors| Some(SlotLogic::NoPack { errors });
        assert_eq!(logic(&runner), [no(2), None, no(0), None, None]);

        // in_logic: missing ids whose level is Normal (SequenceBreak, Inspect don't count).
        runner.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        runner.packs.insert(
            "P3".into(),
            PackRef {
                uid: "mini".into(),
                name: "Mini".into(),
                version: "1".into(),
                variant: "v".into(),
            },
        );
        {
            let mut map = runner.shared.lock().unwrap();
            let p3 = map.get_mut("P3").unwrap();
            p3.missing = Arc::new([3, 4, 5, 6].into());
            use AccessibilityLevel::*;
            let levels = [
                (3, Normal),
                (4, SequenceBreak),
                (5, Inspect),
                (6, Normal),
                (7, Normal),
            ];
            p3.logic = Some(logic::LogicReport {
                state: LogicState::Ready,
                location_levels: Arc::new(levels.into()),
                cleared_rule_levels: Arc::default(),
                errors: Arc::default(),
                error_total: 0,
                ui: Option::None,
                pack_state: Option::None,
                seen: Default::default(),
            });
        }
        let ready = SlotLogic::Ready {
            in_logic: 2,
            pack: "Mini".into(),
            errors: 0,
        };
        assert_eq!(logic(&runner)[2], Some(ready));
        runner.shared.lock().unwrap().get_mut("P3").unwrap().logic = None;
        assert_eq!(
            logic(&runner)[2],
            Some(SlotLogic::Loading),
            "before the first report"
        );
    }

    #[tokio::test]
    async fn pack_commands_route_to_your_slots_engine_and_state_is_revision_gated() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let runner = RoomRunner::start_with(
            &room(&addr, &["P1", "P3"]),
            "",
            &cache_dir("pack-commands"),
            [("P1".to_owned(), Pack::open(&dir).unwrap().into())].into(),
            POLL,
            jittered,
        );
        let mine = "not one of your slots".to_owned();
        let none = "no pack".to_owned();
        assert_eq!(runner.pack_ui("P2"), Err(mine.clone()), "status-only");
        assert_eq!(runner.pack_state("Nobody", None), Err(mine.clone()));
        assert_eq!(runner.pack_ui("P3"), Err(none.clone()));
        assert_eq!(runner.reset_overrides("P3"), Err(none));
        assert_eq!(
            runner.click_item("P2", "sword", ItemButton::Left),
            Err(mine.clone())
        );
        assert_eq!(
            runner.click_section("Nobody", "Overworld/Cave", 0, SectionButton::Left),
            Err(mine)
        );

        wait_until("P1 evaluated", || {
            runner.pack_state("P1", None).unwrap().is_some()
        })
        .await;
        let ui = runner.pack_ui("P1").unwrap().unwrap();
        let state = runner.pack_state("P1", None).unwrap().unwrap();
        assert_eq!(state.ui_rev, ui.rev);
        assert_eq!(state.overrides, 0);
        assert_eq!(
            runner.pack_state("P1", Some(state.rev)),
            Ok(None),
            "unchanged"
        );

        // Out of range, unknown: no-ops on the engine.
        runner
            .click_section("P1", "Overworld/Cave", 99, SectionButton::Left)
            .unwrap();
        runner
            .click_section("P1", "Nowhere", 0, SectionButton::Left)
            .unwrap();
        runner.click_item("P1", "sword", ItemButton::Left).unwrap();
        let after = |rev, n| {
            runner
                .pack_state("P1", Some(rev))
                .unwrap()
                .filter(|s| s.overrides == n)
        };
        wait_until("item pinned", || after(state.rev, 1).is_some()).await;
        let s = after(state.rev, 1).unwrap();
        assert!(s.items["sword"].overridden);
        runner
            .click_section("P1", "Overworld/Cave", 0, SectionButton::Left)
            .unwrap();
        wait_until("section pinned", || after(s.rev, 2).is_some()).await;
        runner.reset_overrides("P1").unwrap();
        wait_until("reset", || after(s.rev, 0).is_some()).await;
        runner.stop();
    }

    #[test]
    fn pack_ipc_shapes_match_the_contract() {
        use crate::packui::{Hint, ItemUi, LocationUi, MapUi, Pin, SectionUi};
        let ui = PackUi {
            rev: 1,
            root: Some("tracker_default".into()),
            settings: None,
            layouts: serde_json::Map::from_iter([(
                "tracker_default".into(),
                json!({"type": "array"}),
            )]),
            smooth: crate::pack::Smooth {
                items: true,
                maps: false,
            },
            disabled_filter: "greyscale, dim".into(),
            maps: [(
                "world".into(),
                MapUi {
                    img: "images/w.png".into(),
                    location_size: 16,
                    location_border_thickness: 2,
                    location_shape: Some("diamond"),
                },
            )]
            .into(),
            pins: [(
                "world".into(),
                vec![Pin {
                    location: "Map/Hut".into(),
                    x: 1,
                    y: 2,
                    size: 16,
                    border: 2,
                    shape: None,
                    at: (0, 0),
                }],
            )]
            .into(),
            locations: [(
                "Map/Hut".into(),
                LocationUi {
                    name: "Hut".into(),
                    sections: vec![SectionUi {
                        name: "Bed".into(),
                        count: 1,
                        hosted: vec!["sword".into()],
                        img: None,
                        opened_img: Some("images/o.png".into()),
                        overlay_bg: None,
                        real: 3,
                    }],
                },
            )]
            .into(),
            codes: ["sword".into()].into(),
        };
        assert_eq!(
            serde_json::to_value(Arc::new(ui)).unwrap(),
            json!({"rev": 1, "root": "tracker_default", "settings": null,
                "layouts": {"tracker_default": {"type": "array"}},
                "smooth": {"items": true, "maps": false},
                "disabled_filter": "greyscale, dim",
                "maps": {"world": {"img": "images/w.png", "location_size": 16,
                    "location_border_thickness": 2, "location_shape": "diamond"}},
                "pins": {"world": [{"location": "Map/Hut", "x": 1, "y": 2, "size": 16,
                    "border": 2, "shape": null}]},
                "locations": {"Map/Hut": {"name": "Hut", "sections": [{"name": "Bed",
                    "count": 1, "hosted": ["sword"], "img": null,
                    "opened_img": "images/o.png", "overlay_bg": null, "real": 3}]}}})
        );
        let state = PackState {
            rev: 2,
            ui_rev: 1,
            items: [(
                "sword".into(),
                ItemUi {
                    name: "Sword".into(),
                    icon: "images/s.png:@disabled".into(),
                    overlay: "2".into(),
                    overlay_color: "#dcdcdc".into(),
                    overlay_bg: String::new(),
                    overlay_align: "right".into(),
                    overlay_font_size: 0,
                    overridden: true,
                },
            )]
            .into(),
            sections: vec![(1, 2, true, 0, 2)],
            pins: [("world".into(), vec![(3, 1)])].into(),
            overrides: 1,
            hints: vec![Hint {
                seq: 4,
                name: "ActivateTab".into(),
                value: "Cave".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(Arc::new(state)).unwrap(),
            json!({"rev": 2, "ui_rev": 1,
                "items": {"sword": {"name": "Sword", "icon": "images/s.png:@disabled",
                    "overlay": "2", "overlay_color": "#dcdcdc", "overlay_bg": "",
                    "overlay_align": "right", "overlay_font_size": 0, "overridden": true}},
                "sections": [[1, 2, true, 0, 2]], "pins": {"world": [[3, 1]]},
                "overrides": 1, "hints": [{"seq": 4, "name": "ActivateTab", "value": "Cave"}]})
        );

        // Buttons: exactly the contract's names; sections take Left and Right only.
        let item = |b: &str| {
            serde_json::from_value::<ItemButton>(json!(b))
                .ok()
                .map(Action::from)
        };
        assert_eq!(
            ["Left", "Right", "Middle", "Back", "Forward", "left", "X"].map(item),
            [
                Some(Action::Primary),
                Some(Action::Secondary),
                Some(Action::Toggle),
                Some(Action::Prev),
                Some(Action::Next),
                None,
                None
            ]
        );
        let section = |b: &str| serde_json::from_value::<SectionButton>(json!(b)).ok();
        assert_eq!(
            ["Left", "Right", "Middle"].map(section),
            [Some(SectionButton::Left), Some(SectionButton::Right), None]
        );
    }

    #[tokio::test]
    async fn a_pack_whose_location_mapping_fails_shows_failed() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let pack = crate::engine::temp_pack(
            "bad-mapping",
            r#"LOCATION_MAPPING = setmetatable({}, {__pairs = function() error("boom") end})"#,
        );
        let runner = RoomRunner::start_with(
            &room(&addr, &["P1"]),
            "",
            &cache_dir("bad-mapping"),
            [("P1".to_owned(), pack.into())].into(),
            POLL,
            jittered,
        );
        let failed = || match &runner.snapshot().slots[0].logic {
            Some(SlotLogic::Failed(e)) => Some(e.clone()),
            _ => None,
        };
        wait_until("P1 failed", || failed().is_some()).await;
        runner.stop();
        let e = failed().unwrap();
        assert!(e.contains("LOCATION_MAPPING") && e.contains("boom"), "{e}");
    }

    #[tokio::test]
    async fn slot_detail_groups_items_and_names_missing_locations() {
        let (addr, _) = mock(Duration::ZERO, |_| None).await;
        let mut runner = RoomRunner::start(
            &room(&addr, &["P1"]),
            "",
            &cache_dir("detail"),
            Default::default(),
        );
        let detail = |r: &RoomRunner| r.slot_detail("P1", SlotChoice::Auto, vec!["/p".into()]);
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
        let item = |name: &str, count| ItemCount {
            name: name.into(),
            count,
        };
        assert_eq!(d.items, [item("Badge", 1), item("Potion", 2)]);
        // No pack: no levels, NoPack, no errors.
        let loc = |id, name: &str, level| MissingLocation {
            id,
            name: name.into(),
            level,
        };
        assert_eq!(d.missing, [loc(4, "Cave", None), loc(3, "Route 103", None)]);
        assert_eq!(
            (d.logic, d.pack, d.choice, d.pack_dirs, d.errors),
            (
                SlotLogic::NoPack { errors: 0 },
                None,
                SlotChoice::Auto,
                vec!["/p".into()],
                vec![]
            )
        );
        assert_eq!(
            runner.slot_detail("P2", SlotChoice::Auto, vec![]),
            None,
            "status-only"
        );
        assert_eq!(runner.slot_detail("Nobody", SlotChoice::Auto, vec![]), None);

        // With a pack: each missing location has its level (Cleared too), errors capped at 20.
        let mini = PackRef {
            uid: "mini".into(),
            name: "Mini".into(),
            version: "1".into(),
            variant: "v".into(),
        };
        runner.packs.insert("P1".into(), mini.clone());
        {
            let mut map = runner.shared.lock().unwrap();
            let p1 = map.get_mut("P1").unwrap();
            p1.logic = Some(logic::LogicReport {
                state: LogicState::Ready,
                location_levels: Arc::new(
                    [
                        (3, AccessibilityLevel::Normal),
                        (4, AccessibilityLevel::Cleared),
                    ]
                    .into(),
                ),
                cleared_rule_levels: Arc::new([(4, AccessibilityLevel::SequenceBreak)].into()),
                errors: (0..25).map(|n| n.to_string()).collect(),
                error_total: 1000,
                ui: Option::None,
                pack_state: Option::None,
                seen: Default::default(),
            });
        }
        let d = detail(&runner).unwrap();
        assert_eq!(
            d.missing,
            [
                loc(4, "Cave", Some(AccessibilityLevel::Cleared)),
                loc(3, "Route 103", Some(AccessibilityLevel::Normal))
            ]
        );
        assert_eq!(
            d.logic,
            SlotLogic::Ready {
                in_logic: 1,
                pack: "Mini".into(),
                errors: 1000
            }
        );
        assert_eq!(d.pack, Some(mini));
        assert_eq!(d.errors.len(), 20);
        assert_eq!(d.errors[19], "19");

        // Its goal: none, the known one, your pick (location 4 is checked: the level its rules give;
        // 5 has no level), and the known one again once the pick is cleared.
        assert_eq!((d.muted, d.goal), (false, None));
        let goal = |known, muted, pick| {
            runner.shared.lock().unwrap().get_mut("P1").unwrap().goal = known;
            runner.set_slot_prefs("P1", SlotPrefs { muted, goal: pick });
            let d = detail(&runner).unwrap();
            assert_eq!(d.muted, muted);
            d.goal.map(|g| (g.location, g.picked, g.level))
        };
        let normal = Some(AccessibilityLevel::Normal);
        let route = |picked| Some(("Route 103".to_owned(), picked, normal));
        let cave = Some((
            "Cave".to_owned(),
            true,
            Some(AccessibilityLevel::SequenceBreak),
        ));
        assert_eq!(goal(Some(3), false, None), route(false));
        assert_eq!(goal(Some(3), true, Some(4)), cave);
        assert_eq!(goal(None, false, Some(4)), cave);
        assert_eq!(goal(Some(3), false, Some(3)), route(true), "the same one");
        assert_eq!(
            goal(Some(3), false, Some(5)).map(|(_, picked, level)| (picked, level)),
            Some((true, None)),
            "no level"
        );
        assert_eq!(goal(Some(3), false, None), route(false), "cleared");
    }

    #[tokio::test]
    async fn only_the_chat_slot_drops_notext_and_say_reaches_it() {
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
        runner.say("  hello ").unwrap();
        wait_until("say arrives", || !stats.lock().unwrap().says.is_empty()).await;
        let s = stats.lock().unwrap();
        assert_eq!(s.says, [("P2".to_owned(), "hello".to_owned())]);
        let mut tags = s.tags.clone();
        tags.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            tags,
            [
                ("P1".to_owned(), json!(["Tracker", "NoText"])),
                ("P2".to_owned(), json!(["Tracker"])),
                ("P3".to_owned(), json!(["Tracker", "NoText"])),
                ("P4".to_owned(), json!(["Tracker", "NoText"])),
                ("P5".to_owned(), json!(["Tracker", "NoText"])),
            ]
        );
    }

    #[tokio::test]
    async fn say_needs_valid_text_and_a_connected_chat_slot() {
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
            assert_eq!(runner.say(&bad), Err(SayError::Invalid), "{bad:?}");
        }
        // Connecting.
        assert_eq!(runner.say("early"), Err(SayError::NotConnected));
        wait_until("P1 connected", || {
            runner.snapshot().slots[0].state == ConnState::Connected
        })
        .await;
        runner.shared.lock().unwrap().get_mut("P1").unwrap().state = ConnState::Reconnecting {
            attempt: 0,
            retry_at: 0,
        };
        assert_eq!(runner.say("late"), Err(SayError::NotConnected));
        runner.shared.lock().unwrap().get_mut("P1").unwrap().state = ConnState::Connected;
        runner.say(&"é".repeat(2000)).unwrap();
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
        assert_eq!(none.say("hello"), Err(SayError::NotConnected));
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
            BTreeMap::new(),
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
            BTreeMap::new(),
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
            BTreeMap::new(),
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
            BTreeMap::new(),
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
            BTreeMap::new(),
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
    async fn set_slot_prefs_mutes_your_slot_and_pings_subscribers() {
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
        let mute = |muted| SlotPrefs {
            muted,
            ..Default::default()
        };
        runner.set_slot_prefs("P1", mute(true));
        assert!(changed.has_changed().unwrap());
        // P3 is not yours.
        runner.set_slot_prefs("P3", mute(true));
        assert_eq!(muted(), [true, false, false, false, false]);
        runner.set_slot_prefs("P1", mute(false));
        assert_eq!(muted(), [false; 5]);
    }

    #[test]
    fn stuck_is_a_ready_pack_with_nothing_in_logic_and_work_left() {
        let ready = |in_logic| SlotLogic::Ready {
            in_logic,
            pack: "Mini".into(),
            errors: 0,
        };
        let (zero, one) = (ready(0), ready(1));
        let no_pack = SlotLogic::NoPack { errors: 0 };
        let failed = SlotLogic::Failed("x".into());
        for (logic, goal, checked, total, want) in [
            (Some(&zero), None, 0, 4, true),
            (Some(&zero), Some(20), 3, 4, true),
            (Some(&zero), Some(30), 3, 4, false),
            (Some(&zero), None, 4, 4, false),
            (Some(&one), None, 0, 4, false),
            (Some(&no_pack), None, 0, 4, false),
            (Some(&SlotLogic::Loading), None, 0, 4, false),
            (Some(&failed), None, 0, 4, false),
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
        wait_until("P1 connected", || {
            runner.snapshot().slots[0].state == ConnState::Connected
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
        // No pack: never stuck.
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
            logic: Some(SlotLogic::Ready {
                in_logic: 4,
                pack: "Mini".into(),
                errors: 2,
            }),
            hint_points: Some(12),
            hint_cost: Some(5),
            stuck: false,
        };
        let o = Overview {
            room_id: "r".into(),
            runner: 3,
            seed_name: "s".into(),
            banner: Some(RoomBanner::PasswordUnavailable),
            notice: Some(RoomNotice::PortChanged {
                server: "h:2".into(),
            }),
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
            json!({"room_id": "r", "runner": 3, "seed_name": "s", "banner": "PasswordUnavailable",
                "notice": {"kind": "PortChanged", "detail": {"server": "h:2"}},
                "chat_slot": "P1", "slots": [{
                "name": "P1", "game": "G", "mine": true,
                "state": {"kind": "Refused", "detail": ["InvalidSlot"]},
                "checked": 1, "total": 2, "goal_status": 30, "last_sent": 7,
                "logic": {"kind": "Ready", "detail": {"in_logic": 4, "pack": "Mini", "errors": 2}},
                "hint_points": 12, "hint_cost": 5, "stuck": false}],
                "hints": [{"receiving": "P1", "finding": "P2", "item": "Hookshot",
                "location": "P2's spot", "entrance": "Misery Mire", "found": false, "status": 30,
                "item_flags": 1}]})
        );
        for (logic, want) in [
            (SlotLogic::Loading, json!({"kind": "Loading"})),
            (
                SlotLogic::NoPack { errors: 1 },
                json!({"kind": "NoPack", "detail": {"errors": 1}}),
            ),
            (
                SlotLogic::Failed("x".into()),
                json!({"kind": "Failed", "detail": "x"}),
            ),
        ] {
            assert_eq!(serde_json::to_value(logic).unwrap(), want);
        }
        let detail = SlotDetail {
            name: "P1".into(),
            game: "G".into(),
            logic: SlotLogic::NoPack { errors: 1 },
            pack: Some(PackRef {
                uid: "u".into(),
                name: "Mini".into(),
                version: "1.0".into(),
                variant: "ap".into(),
            }),
            choice: SlotChoice::Pack {
                uid: "u".into(),
                variant: "ap".into(),
            },
            muted: true,
            goal: Some(GoalDetail {
                location: "Cave".into(),
                picked: true,
                level: None,
            }),
            pack_dirs: vec!["/packs".into()],
            errors: vec!["e".into()],
            items: vec![ItemCount {
                name: "Potion".into(),
                count: 2,
            }],
            missing: vec![
                MissingLocation {
                    id: 3,
                    name: "Cave".into(),
                    level: Some(AccessibilityLevel::SequenceBreak),
                },
                MissingLocation {
                    id: 4,
                    name: "Route".into(),
                    level: None,
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&detail).unwrap(),
            json!({"name": "P1", "game": "G", "logic": {"kind": "NoPack", "detail": {"errors": 1}},
                "pack": {"uid": "u", "name": "Mini", "version": "1.0", "variant": "ap"},
                "choice": {"kind": "Pack", "detail": {"uid": "u", "variant": "ap"}},
                "muted": true, "goal": {"location": "Cave", "picked": true, "level": null},
                "pack_dirs": ["/packs"], "errors": ["e"],
                "items": [{"name": "Potion", "count": 2}],
                "missing": [{"id": 3, "name": "Cave", "level": "SequenceBreak"},
                    {"id": 4, "name": "Route", "level": null}]})
        );
        // Null, not omitted: a row of someone else's slot and a slot without a pack.
        let other = SlotRow {
            logic: None,
            hint_points: None,
            hint_cost: None,
            ..o.slots[0].clone()
        };
        let v = serde_json::to_value(&other).unwrap();
        for key in ["logic", "hint_points", "hint_cost"] {
            assert_eq!(v[key], Value::Null, "{key}");
        }
        let packless = SlotDetail {
            pack: None,
            goal: None,
            ..detail.clone()
        };
        let v = serde_json::to_value(&packless).unwrap();
        for key in ["pack", "goal"] {
            assert!(v.as_object().unwrap().contains_key(key), "{key}");
            assert_eq!(v[key], Value::Null, "{key}");
        }
        for (choice, want) in [
            (PackChoice::Auto, json!({"kind": "Auto"})),
            (PackChoice::None, json!({"kind": "None"})),
        ] {
            assert_eq!(
                serde_json::to_value(SlotChoice::from(choice)).unwrap(),
                want
            );
        }
        let levels: Vec<Value> = AccessibilityLevel::ALL
            .iter()
            .map(|(_, l)| serde_json::to_value(l).unwrap())
            .collect();
        assert_eq!(
            levels,
            [
                "None",
                "Partial",
                "Inspect",
                "SequenceBreak",
                "Normal",
                "Cleared"
            ]
            .map(Value::from)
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

    /// By hand, against a local AP server only (never a live room): `AMETHYST_LOCAL_SERVER=127.0.0.1:38281
    /// AMETHYST_LOCAL_SLOT=<one slot> AMETHYST_LOCAL_HINT_SLOT=<other slot>
    /// AMETHYST_LOCAL_HINT_ITEM=<item> AMETHYST_LOCAL_HINT_LOCATION=<location> cargo test --lib
    /// room::tests::local_say -- --ignored --nocapture`.
    /// Sends one chat message and `!hint`, and waits for both to come back as chat lines. Then,
    /// from the hint slot (a `NoText` connection), requests an item hint and a location hint
    /// (spends points: unfound item, location of the hint slot's own world) and waits for each in
    /// its hints, with its points lowered by the cost.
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
        tokio::task::block_in_place(|| {
            wait("chat slot connected", &|| {
                r.say("amethyst local test").is_ok()
            });
            wait("echo", &|| {
                r.chat()
                    .iter()
                    .any(|e| text(e).contains("amethyst local test"))
            });
            r.say("!hint").unwrap();
            wait("hint reply", &|| {
                r.chat().iter().any(|e| e.line.kind == "CommandResult")
            });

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
    /// Runs your slots with their auto-picked packs (`AMETHYST_PACKS_DIR` or PopTracker's
    /// folders) and prints each one's hints, points, cost, logic and stuck. Then, per slot, a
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
        let catalog = crate::pack::catalog::scan(&crate::slots::pack_dirs(None));
        let packs = crate::app::slot_packs(&cache_dir("local-hints-config"), &all, &catalog);
        let runner = RoomRunner::start(&all, "", &cache_dir("local-hints"), packs);
        let ov = tokio::task::block_in_place(|| {
            wait("your slots connected, logic settled", &|| {
                runner.snapshot().slots.iter().filter(|r| r.mine).all(|r| {
                    r.state == ConnState::Connected
                        && r.hint_points.is_some()
                        && !matches!(r.logic, Some(SlotLogic::Loading))
                })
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
                wait("solo chat slot connected", &|| solo.say("!hint").is_ok());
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
                "{}: points {:?} cost {:?} logic {:?} stuck {} | app (all, for, against, found) {:?} | server !hint {:?}",
                r.name,
                r.hint_points,
                r.hint_cost,
                r.logic,
                r.stuck,
                count(&ours),
                count(&listed)
            );
            assert_eq!(ours, listed, "{}", r.name);
        }
    }
}
