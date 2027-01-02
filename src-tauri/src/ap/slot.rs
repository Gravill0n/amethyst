//! One slot's connection: reconnects with backoff and keeps the slot's [`SlotStatus`] in a map
//! shared by the whole room.
//!
//! Goal status comes from data storage. The protocol doc
//! (<https://github.com/ArchipelagoMW/Archipelago/blob/main/docs/network%20protocol.md>, § Get,
//! § SetNotify, § SetReply, § ClientStatus) lists `client_status_{team}_{slot}` among the special
//! keys, all of which take the `_read_` prefix; a `ClientStatus` is 0/5/10/20/30 (30 = goal), and
//! SetReply carries no `original_value` on `_read_` keys. The push itself is in
//! `MultiServer.py` (<https://github.com/ArchipelagoMW/Archipelago/blob/main/MultiServer.py>,
//! `on_client_status_change`): it sends `SetReply` for `f"_read_client_status_{team}_{slot}"` to
//! every client that `SetNotify`'d that key. Full slots therefore `SetNotify` + `Get` these keys
//! (see [`Session::watch_client_status`]) and write the answer into the matching roster entry.
//!
//! Hints come the same way: `_read_hints_{team}_{slot}` holds a `list[Hint]` of every hint where
//! the slot finds or receives the item (protocol doc § Get), and `MultiServer.py`
//! `on_changed_hints` pushes the whole list again as a `SetReply` on every change. Each full slot
//! watches its own key and keeps the list, named, in [`SlotStatus::hints`].
//!
//! All your slots receive text (see [`TextLink`]), because the server answers a command only on the
//! connection that sent it, and a hint only on those of the slots it is about. They share one
//! [`ChatBuffer`], where each line shows once: what goes to everyone is taken from one of them
//! ([`TextLink::listens`]), and equal lines of several connections are one entry
//! ([`ChatBuffer::push`]). `ItemSend` is broadcast to the whole team (`MultiServer.py`
//! `broadcast_team`), so any of them sees every slot's sends for `last_sent`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

use super::datapackage::GameNames;
use super::net::{self, NetError};
use super::print::{self, ChatLine};
use super::protocol::{ClientMessage, Hint, PrintJson};
use super::session::{HandlerEvent, Session, hints_key};
use crate::helper::Report;
use crate::logic::LogicHandle;

/// Connection state of one slot. Serialised as `{"kind": "Connecting"}`,
/// `{"kind": "Reconnecting", "detail": {"attempt", "retry_at"}}`,
/// `{"kind": "Refused", "detail": [reasons]}`, `{"kind": "WebTracker", "detail": {"updated_at"}}`.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum ConnState {
    #[default]
    Connecting,
    Connected,
    /// `attempt` counts retries since the last stable connection (0 = first retry); `retry_at` is
    /// unix ms.
    Reconnecting {
        attempt: u32,
        retry_at: u64,
    },
    /// Terminal: the server refused the slot (or the address is malformed).
    Refused(Vec<String>),
    /// The room closed, or can't be reached: it is for the user to open it again (see
    /// [`SlotConfig::sleeps`]).
    Closed,
    /// No connection: the row comes from the WebHost tracker API, last read at `updated_at` (unix
    /// ms).
    WebTracker {
        updated_at: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SlotStatus {
    pub state: ConnState,
    pub checked: usize,
    pub total: usize,
    /// `ClientStatus` from data storage, written by any full slot of the room.
    pub goal_status: Option<i64>,
    /// Unix ms of the slot's last `ItemSend` (self-finds included), as your slots see it.
    pub last_sent: Option<u64>,
    /// Failed attempts in a row (as `Reconnecting.attempt` + 1), kept while the next attempt is
    /// `Connecting`; 0 once connected. Read by `RoomRunner::stuck`.
    pub failures: u32,
    /// The slot's missing locations (full slots), as of the last `Connected` or `RoomUpdate`.
    pub missing: Arc<BTreeSet<i64>>,
    /// Its checked ones, `checked` of them, always from the same moment as `missing`.
    pub done: Arc<BTreeSet<i64>>,
    /// Received item ids in order (full slots), as of the current connection.
    pub items: Arc<Vec<i64>>,
    /// `items` by name.
    pub counts: Arc<BTreeMap<String, ItemCount>>,
    /// Changes with what the slot's page shows, apart from its hints.
    pub revision: u64,
    /// The slot game's names, set at each `Connected` (full slots).
    pub names: GameNames,
    /// The slot's latest logic (full slots); `Loading` for the others.
    pub logic: Report,
    /// Epoch of the current connection (set at `Connected`): what [`SlotConfig::outbound`]
    /// packets for it are tagged with.
    pub epoch: u64,
    /// Unix ms of the last `Connected`.
    pub connected_at: u64,
    /// Every hint where this slot finds or receives the item (full slots), as last read.
    pub hints: Arc<Vec<HintRow>>,
    /// Whether a hint list was ever read: until then an empty `hints` means nothing.
    pub hints_read: bool,
    /// The slot's hint points (full slots), as of the last `Connected` or `RoomUpdate`.
    pub hint_points: i64,
    /// `RoomInfo.hint_cost` (percent), set at each `Connected` (full slots); see [`hint_cost`].
    pub hint_cost_pct: i64,
    /// For a [`SLOTLOCK`] slot, the names of the slots it locked when the seed was made, set at each
    /// `Connected` (full slots). None before, and for any other game.
    pub locks: Option<Arc<BTreeSet<String>>>,
}

/// The game that locks other slots of its room until it receives their [`unlock_item`]
/// (github.com/gjgfuj/SlotLock). Nothing enforces it: the server and the logic ignore the locks.
pub const SLOTLOCK: &str = "SlotLock";

/// What a [`SLOTLOCK`] slot must receive, once, for `slot` to be played.
pub fn unlock_item(slot: &str) -> String {
    format!("Unlock {slot}")
}

/// The slots that `slot_data` says are locked. Only that is read from it: it also says where each
/// unlock is, which would spoil the game.
fn locked_slots(slot_data: &serde_json::Value) -> BTreeSet<String> {
    let names = slot_data["locked_slots"].as_array();
    (names.into_iter().flatten())
        .filter_map(|n| n.as_str().map(str::to_owned))
        .collect()
}

/// A received item, named, with how many came. The rest is about the last of them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemCount {
    pub name: String,
    pub count: usize,
    /// Its place among all the received items.
    pub index: usize,
    /// Who found it (their number when unknown); null for one the server itself gave, such as the
    /// start inventory.
    pub sender: Option<String>,
    /// Those of all of them together.
    pub flags: i64,
    /// Unix ms of its arrival; null if it came before Amethyst connected, or while it was away: the
    /// server gives no time.
    pub time: Option<u64>,
}

/// A hint's price in points, as MultiServer `get_hint_cost` computes it: `pct` percent of the
/// slot's `total` locations, truncated, at least 1 (0 when hints are free).
pub fn hint_cost(pct: i64, total: usize) -> i64 {
    if pct != 0 {
        1.max((pct as f64 * 0.01 * total as f64) as i64)
    } else {
        0
    }
}

/// One hint, named: players from the roster (their number when unknown), the item from the
/// receiver's game, the location from the finder's game. `Eq` lets two clones of one `Arc` of a long
/// list compare by pointer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HintRow {
    pub receiving: String,
    pub finding: String,
    pub item: String,
    pub location: String,
    pub entrance: String,
    pub found: bool,
    /// `HintStatus` (see [`Hint`]).
    pub status: i64,
    pub item_flags: i64,
}

/// Every slot's status, keyed by slot name. The caller creates the entries.
pub type Shared = Arc<Mutex<BTreeMap<String, SlotStatus>>>;

/// Chat buffer size, in lines.
// ponytail: a game's chat is filtered from these, so a release of more lines than this empties it;
// keep lines per slot if that matters.
pub const CHAT_LINES: usize = 2000;

/// Equal lines that different connections receive within this time are one line.
// ponytail: a copy that comes later shows twice, and two slots that get the same answer this close
// share one entry; the server numbers no line, so there is nothing better to compare.
const MERGE_MS: u64 = 2000;

/// One chat line with its per-runner `id` and unix-ms arrival `time`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChatEntry {
    pub id: u64,
    pub time: u64,
    pub line: ChatLine,
    /// Names of your slots it is about (see [`print::concerned`]).
    pub slots: BTreeSet<String>,
}

/// An entry with what [`ChatBuffer::push`] compares. A hash, so that no received text is kept.
#[derive(Debug, Clone)]
struct Kept {
    entry: ChatEntry,
    hash: u64,
    /// Numbers of your slots that received it.
    received: Vec<i64>,
    /// [`ChatBuffer::changes`] when it was last changed.
    change: u64,
}

/// The newest [`CHAT_LINES`] lines. `next_id` keeps counting across reconnects.
#[derive(Debug, Clone, Default)]
pub struct ChatBuffer {
    next_id: u64,
    /// Grows with each new or changed entry.
    pub changes: u64,
    lines: VecDeque<Kept>,
    hasher: RandomState,
}

impl ChatBuffer {
    /// Adds the line `raw`, which your slot `from` received at `now`. If another of your slots
    /// received the same less than [`MERGE_MS`] ago, it is that entry. `raw` is compared and not
    /// `line`: sessions can name the same player differently. False if nothing changed.
    fn push(
        &mut self,
        raw: &PrintJson,
        line: ChatLine,
        slots: BTreeSet<String>,
        from: i64,
        now: u64,
    ) -> bool {
        let hash = self.hasher.hash_one(raw);
        let recent = self.lines.iter_mut().rev();
        // The oldest, so that two equal lines stay two on every connection.
        let same = recent
            .take_while(|k| now.saturating_sub(k.entry.time) < MERGE_MS)
            .filter(|k| k.hash == hash && !k.received.contains(&from))
            .last();
        if let Some(k) = same {
            k.received.push(from);
            let before = k.entry.slots.len();
            k.entry.slots.extend(slots);
            if k.entry.slots.len() == before {
                return false;
            }
            self.changes += 1;
            k.change = self.changes;
            return true;
        }
        if self.lines.len() == CHAT_LINES {
            self.lines.pop_front();
        }
        self.changes += 1;
        self.lines.push_back(Kept {
            entry: ChatEntry {
                id: self.next_id,
                time: now,
                line,
                slots,
            },
            hash,
            received: vec![from],
            change: self.changes,
        });
        self.next_id += 1;
        true
    }

    /// The entries added or changed since [`Self::changes`] was `change`, oldest first; all for 0.
    pub fn since(&self, change: u64) -> Vec<ChatEntry> {
        let new = self.lines.iter().filter(|k| k.change > change);
        new.map(|k| k.entry.clone()).collect()
    }
}

/// What a connection that receives text (your slots, all full) needs on top of its config.
#[derive(Debug)]
pub struct TextLink {
    /// The user's slot numbers, for `mine` marks.
    pub mine: BTreeSet<i64>,
    /// Your slots' names: the chat slot, then the others in the room's order.
    pub order: Arc<[String]>,
    /// The room's chat, shared by these connections.
    pub chat: watch::Sender<ChatBuffer>,
}

impl TextLink {
    /// Whether lines sent to everyone are taken from your slot `name`'s connection: the first
    /// connected one of `order`. One that connected less than [`MERGE_MS`] ago doesn't silence those
    /// after it yet: they may still be reading lines sent before it was there, and what both get is
    /// merged.
    // ponytail: lines sent between a connection's loss and its noticing are lost, as with one
    // connection; keep the dropped lines of the others for a while if that matters.
    fn listens(&self, map: &BTreeMap<String, SlotStatus>, name: &str, now: u64) -> bool {
        let silences = |n: &String| {
            map.get(n).is_some_and(|s| {
                s.state == ConnState::Connected && now.saturating_sub(s.connected_at) >= MERGE_MS
            })
        };
        !(self.order.iter().take_while(|n| *n != name)).any(silences)
    }
}

/// A packet to send, with the epoch of the connection it is for ([`SlotStatus::epoch`]).
pub type Outgoing = (u64, ClientMessage);

pub struct SlotConfig {
    pub server: String,
    pub name: String,
    pub password: String,
    /// Full Tracker connection (items, data package, goal statuses); else status-only.
    pub full: bool,
    pub cache_dir: PathBuf,
    /// The room's seed: a server with another one is the wrong room and gets nothing.
    pub seed_name: String,
    /// Hosted rooms: `InvalidSlot` may be another room on a reused port, so it is retried with
    /// backoff (the port refresh can fix it) instead of being terminal.
    pub retry_invalid_slot: bool,
    /// The host closes the room when nobody plays, and each connection counts as activity there. So
    /// once the room has closed, or after [`GIVE_UP_AFTER`] failures in a row, the slot doesn't
    /// connect again by itself.
    pub sleeps: bool,
    /// Some: receives text (no `NoText`). Full slots only.
    pub text: Option<TextLink>,
    /// Packets to send (`Say`); those for another connection are dropped. Full slots only.
    pub outbound: Option<mpsc::UnboundedReceiver<Outgoing>>,
    /// Fed what each connection knows; its reports land in [`SlotStatus::logic`]. Full slots only.
    pub logic: Option<LogicHandle>,
}

/// No password in debug output.
impl std::fmt::Debug for SlotConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlotConfig")
            .field("server", &self.server)
            .field("name", &self.name)
            .field("password", &"<redacted>")
            .field("full", &self.full)
            .finish_non_exhaustive()
    }
}

/// Failed attempts in a row after which a room that [`SlotConfig::sleeps`] counts as closed: about
/// 15 s.
const GIVE_UP_AFTER: u32 = 4;

/// A connection that lasted this long resets the backoff.
const STABLE: Duration = Duration::from_secs(30);

/// Delay before retry `attempt`: 1 s × 2^attempt, capped at 60 s, then ±20% from `seed`.
pub fn backoff(attempt: u32, seed: u64) -> Duration {
    let base = 1000u64.saturating_mul(1 << attempt.min(6)).min(60_000);
    let jitter = 800 + seed % 401; // 800..=1200 per mille
    Duration::from_millis(base * jitter / 1000)
}

/// The backoff attempt after a connection that was up for `connected_for` (None: never connected).
fn next_attempt(attempt: u32, connected_for: Option<Duration>) -> u32 {
    if connected_for.is_some_and(|d| d >= STABLE) {
        0
    } else {
        attempt
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// [`backoff`] jittered from the clock: the production retry delay.
pub fn jittered(attempt: u32) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    backoff(attempt, nanos.into())
}

/// Runs `cfg`'s slot until it is refused or `cancel` completes, waiting `delay(attempt)` between
/// attempts. Every status update pings `changed`. Each attempt holds a `gate` permit from
/// connecting until `Connected` or failure, which caps concurrent handshakes.
pub fn spawn_slot(
    cfg: SlotConfig,
    shared: Shared,
    changed: watch::Sender<()>,
    gate: Arc<Semaphore>,
    cancel: impl Future<Output = ()> + Send + 'static,
    delay: fn(u32) -> Duration,
) -> JoinHandle<()> {
    tokio::spawn(run_slot(cfg, shared, changed, gate, cancel, delay))
}

async fn run_slot(
    cfg: SlotConfig,
    shared: Shared,
    changed: watch::Sender<()>,
    gate: Arc<Semaphore>,
    cancel: impl Future<Output = ()>,
    delay: impl Fn(u32) -> Duration,
) {
    let mut cancel = std::pin::pin!(cancel);
    let uuid = super::run_uuid();
    let mut session = if cfg.full {
        Session::new(&cfg.name, &cfg.password, &uuid, &cfg.cache_dir).watch_client_status()
    } else {
        Session::status_only(&cfg.name, &cfg.password, &uuid)
    }
    .expect_seed(&cfg.seed_name);
    if let Some(t) = &cfg.text {
        session = session.with_text(t.mine.clone());
    }
    // Status-only connections send nothing after Connect and have no logic.
    let mut outbound = cfg.outbound.filter(|_| cfg.full);
    let mut logic = cfg.logic.filter(|_| cfg.full);
    // Ends with this function (returned or aborted), not with the helper, which others may keep.
    let _copier = logic.as_ref().map(|l| {
        AbortOnDrop(tokio::spawn(copy_reports(
            l.reports(),
            shared.clone(),
            cfg.name.clone(),
            changed.clone(),
        )))
    });
    let mut tracker = Tracker::default();
    let mut attempt = 0;
    // One per connection attempt: packets queued for an earlier one are never sent.
    let mut epoch = 0;
    loop {
        epoch += 1;
        tracker.connected_at = None;
        let mut permit = tokio::select! {
            p = gate.clone().acquire_owned() => Some(p.expect("the gate is never closed")),
            () = cancel.as_mut() => return,
        };
        // A new attempt: no stale "reconnecting in 0s" (`failures` is kept for `stuck`).
        shared
            .lock()
            .unwrap()
            .entry(cfg.name.clone())
            .or_default()
            .state = ConnState::Connecting;
        changed.send_replace(());
        let res = net::run(
            &cfg.server,
            &mut session,
            outbound.as_mut().map(|rx| (rx, epoch)),
            |s, events| {
                let connected = events.contains(&HandlerEvent::Clear);
                if connected {
                    permit = None;
                }
                let now = now_ms();
                if let (Some(text), Some(slot)) = (&cfg.text, s.slot()) {
                    let listens = text.listens(&shared.lock().unwrap(), &cfg.name, now);
                    let takes = |raw: &PrintJson| match raw.kind.as_deref() {
                        // Each connection is greeted when it joins: the chat slot's is enough.
                        Some("Tutorial") => text.order.first() == Some(&cfg.name),
                        _ => listens || print::is_own(raw, slot),
                    };
                    for ev in events {
                        if let HandlerEvent::Print { raw, line } = ev
                            && takes(raw)
                        {
                            let slots = print::concerned(raw, slot, &text.mine);
                            (text.chat).send_if_modified(|c| {
                                c.push(raw, line.clone(), slots, slot.slot, now)
                            });
                        }
                    }
                }
                if let Some(l) = &mut logic {
                    l.feed(epoch, s, connected);
                }
                // Locked once, so that a reader can't make each event copy the lists it holds.
                let mut map = shared.lock().unwrap();
                tracker.frame(&mut map, &cfg.name, s, events, now);
                if let (true, Some(st)) = (connected, map.get_mut(&cfg.name)) {
                    st.epoch = epoch;
                }
                drop(map);
                changed.send_replace(());
            },
            cancel.as_mut(),
        )
        .await;
        drop(permit);
        let hung_up = tracker.connected_at.is_some() && matches!(res, Err(NetError::Closed));
        let err = match res {
            Ok(()) => return, // cancelled
            Err(NetError::Refused(r))
                if cfg.retry_invalid_slot
                    && !r.is_empty()
                    && r.iter().all(|e| e == "InvalidSlot") =>
            {
                None
            }
            Err(NetError::Refused(r)) => Some(r),
            Err(NetError::Address(msg)) => Some(vec![msg]),
            Err(_) => None,
        };
        attempt = next_attempt(attempt, tracker.connected_at.map(|t| t.elapsed()));
        let wait = delay(attempt);
        let refused = err.is_some();
        {
            let mut map = shared.lock().unwrap();
            let status = map.entry(cfg.name.clone()).or_default();
            status.state = match err {
                Some(reasons) => ConnState::Refused(reasons),
                None => {
                    status.failures = attempt + 1;
                    ConnState::Reconnecting {
                        attempt,
                        retry_at: now_ms() + wait.as_millis() as u64,
                    }
                }
            };
        }
        changed.send_replace(());
        if refused {
            return;
        }
        attempt = attempt.saturating_add(1);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = cancel.as_mut() => return,
        }
        if cfg.sleeps && (hung_up || attempt >= GIVE_UP_AFTER) && close(&shared, &cfg.name) {
            changed.send_replace(());
            return;
        }
    }
}

/// Makes `name` [`ConnState::Closed`], unless another slot is connected: the room is still open then,
/// and only this connection was lost.
fn close(shared: &Shared, name: &str) -> bool {
    let mut map = shared.lock().unwrap();
    let closed = !map.values().any(|s| s.state == ConnState::Connected);
    if closed {
        map.entry(name.to_owned()).or_default().state = ConnState::Closed;
    }
    closed
}

/// Aborts its task when dropped.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Copies every report into `name`'s status until the helper ends (or the slot task aborts it).
async fn copy_reports(
    mut reports: watch::Receiver<Report>,
    shared: Shared,
    name: String,
    changed: watch::Sender<()>,
) {
    loop {
        let r = reports.borrow_and_update().clone();
        {
            let mut map = shared.lock().unwrap();
            let status = map.entry(name.clone()).or_default();
            status.logic = r;
            status.revision += 1;
        }
        changed.send_replace(());
        if reports.changed().await.is_err() {
            return;
        }
    }
}

/// Turns session events into status updates.
#[derive(Default)]
struct Tracker {
    connected_at: Option<Instant>,
}

impl Tracker {
    /// The events of one server frame, which arrived at `now`, with the session as it is after it.
    fn frame(
        &mut self,
        map: &mut BTreeMap<String, SlotStatus>,
        name: &str,
        s: &Session,
        events: &[HandlerEvent],
        now: u64,
    ) {
        let before = map.get(name).map_or(0, |st| st.items.len());
        for ev in events {
            self.apply(map, name, s, ev, now);
        }
        let Some(status) = map.get_mut(name) else {
            return;
        };
        // MultiServer (`process_client_cmd`, "Connect") sends the items to replay in the same frame
        // as `Connected`: when they arrived is unknown.
        let connected = events.contains(&HandlerEvent::Clear);
        if connected || status.items.len() != before {
            let arrival = (!connected).then_some(now);
            count_items(s, &mut status.counts, before, arrival);
        }
    }

    fn apply(
        &mut self,
        map: &mut BTreeMap<String, SlotStatus>,
        name: &str,
        s: &Session,
        ev: &HandlerEvent,
        now: u64,
    ) {
        let Some(slot) = s.slot() else { return };
        let status = map.entry(name.to_owned()).or_default();
        match ev {
            HandlerEvent::Clear => {
                self.connected_at = Some(Instant::now());
                status.state = ConnState::Connected;
                status.failures = 0;
                status.connected_at = now;
                // `Connected` replays every item from index 0.
                status.items = Arc::default();
                status.names = s.names(&slot.game);
                status.hint_cost_pct = s.hint_cost();
                status.locks =
                    (slot.game == SLOTLOCK).then(|| Arc::new(locked_slots(&slot.slot_data)));
            }
            HandlerEvent::HintPoints(n) => {
                status.hint_points = *n;
                return;
            }
            HandlerEvent::Item(id) => Arc::make_mut(&mut status.items).push(*id),
            HandlerEvent::Retrieved { key, value } | HandlerEvent::SetReply { key, value, .. }
                if *key == hints_key(slot.team, slot.slot) =>
            {
                match serde_json::from_value::<Vec<Hint>>(value.clone()) {
                    Ok(hints) => {
                        status.hints = Arc::new(hints.iter().map(|h| name_hint(s, h)).collect());
                        status.hints_read = true;
                    }
                    Err(e) => eprintln!("{name}: unreadable {key} ({e}): hints kept"),
                }
                return;
            }
            HandlerEvent::Retrieved { key, value } | HandlerEvent::SetReply { key, value, .. } => {
                let prefix = format!("_read_client_status_{}_", slot.team);
                let target = key
                    .strip_prefix(&prefix)
                    .and_then(|n| n.parse().ok())
                    .and_then(|n: i64| slot.slot_info.get(&n));
                if let Some(entry) = target.and_then(|t| map.get_mut(&t.name)) {
                    entry.goal_status = value.as_i64();
                    entry.revision += 1;
                }
                return;
            }
            HandlerEvent::Print { line, .. } => {
                let sender = line
                    .item_send
                    .and_then(|(from, _)| slot.slot_info.get(&from));
                if let Some(entry) = sender.and_then(|p| map.get_mut(&p.name)) {
                    entry.last_sent = Some(now);
                }
                return;
            }
            _ => {}
        }
        status.revision += 1;
        // `s` may be ahead of `ev`. On one connection locations only go from missing to checked.
        let checked = slot.checked.len();
        if *ev == HandlerEvent::Clear || status.done.len() != checked {
            status.missing = Arc::new(slot.missing.clone());
            status.done = Arc::new(slot.checked.clone());
        }
        status.checked = checked;
        status.total = checked + slot.missing.len();
    }
}

/// Adds `s`'s items from place `before` on, which arrived at `arrival`, to `counts`. Without an
/// arrival they are those of a new connection: all are counted again, and a last item that is still
/// the same one keeps its time, since an item's place never changes.
fn count_items(
    s: &Session,
    counts: &mut Arc<BTreeMap<String, ItemCount>>,
    before: usize,
    arrival: Option<u64>,
) {
    let Some(slot) = s.slot() else { return };
    let (known, before) = match arrival {
        Some(_) => (Arc::default(), before),
        None => (std::mem::take(counts), 0),
    };
    let names = s.names(&slot.game);
    let player = |n: i64| {
        let known = slot.slot_info.get(&n);
        known.map_or_else(|| n.to_string(), |p| p.name.clone())
    };
    let counts = Arc::make_mut(counts);
    for (index, it) in s.items().iter().enumerate().skip(before) {
        let name = names.item_name(it.item);
        let old = counts.get(&name);
        let item = ItemCount {
            count: old.map_or(0, |c| c.count) + 1,
            flags: old.map_or(0, |c| c.flags) | it.flags,
            index,
            sender: (it.player != 0).then(|| player(it.player)),
            time: arrival,
            name: name.clone(),
        };
        counts.insert(name, item);
    }
    for c in counts.values_mut() {
        // Another item there: the server went back to an older save.
        let same = known.get(&c.name);
        let same = same.filter(|k| (k.index, &k.sender) == (c.index, &c.sender));
        c.time = same.map_or(c.time, |k| k.time);
    }
}

/// Names `h` from `s`'s roster and data packages.
fn name_hint(s: &Session, h: &Hint) -> HintRow {
    let roster = s.slot().map(|slot| &slot.slot_info);
    let player = |n: i64| roster.and_then(|r| r.get(&n));
    let name = |n: i64| player(n).map_or_else(|| n.to_string(), |p| p.name.clone());
    let names = |n: i64| s.names(player(n).map_or("", |p| p.game.as_str()));
    HintRow {
        receiving: name(h.receiving_player),
        finding: name(h.finding_player),
        item: names(h.receiving_player).item_name(h.item),
        location: names(h.finding_player).location_name(h.location),
        entrance: h.entrance.clone(),
        found: h.found,
        status: h.status,
        item_flags: h.item_flags,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::helper::tests::{Log, Unread, command};
    use crate::helper::{Helper, State, Why};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    type Seen = Arc<Mutex<Vec<(usize, Value)>>>;

    /// Mock server accepting any number of connections. Each gets RoomInfo, then every client
    /// packet is answered from `reply(connection number, packet)`; `None` closes the socket, and so
    /// does a `null` in the reply, after sending what came before it. Records
    /// `(connection number, packet)`.
    async fn mock(reply: fn(usize, &Value) -> Option<Vec<Value>>) -> (String, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("ws://{}", listener.local_addr().unwrap());
        let seen = Seen::default();
        let log = seen.clone();
        tokio::spawn(async move {
            for conn in 0.. {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let log = log.clone();
                tokio::spawn(async move {
                    ws.send(Message::text(json!([room_info()]).to_string()))
                        .await
                        .unwrap();
                    while let Some(Ok(Message::Text(t))) = ws.next().await {
                        let packets: Vec<Value> = serde_json::from_str(t.as_str()).unwrap();
                        let mut out = Vec::new();
                        for p in packets {
                            let r = reply(conn, &p);
                            log.lock().unwrap().push((conn, p));
                            match r {
                                Some(r) => out.extend(r),
                                None => return,
                            }
                        }
                        let close = out.iter().position(Value::is_null);
                        out.truncate(close.unwrap_or(out.len()));
                        if !out.is_empty() {
                            let _ = ws.send(Message::text(Value::Array(out).to_string())).await;
                        }
                        if close.is_some() {
                            let _ = ws.close(None).await;
                            return;
                        }
                    }
                });
            }
        });
        (addr, seen)
    }

    pub(crate) fn room_info() -> Value {
        json!({
            "cmd": "RoomInfo", "password": false, "games": ["Pokemon Emerald"], "tags": ["AP"],
            "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "generator_version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "permissions": {}, "hint_cost": 10, "location_check_points": 1,
            "datapackage_checksums": {"Archipelago": "a1", "Pokemon Emerald": "e1"},
            "seed_name": "1", "time": 1.0
        })
    }

    pub(crate) fn data_package() -> Value {
        json!({"cmd": "DataPackage", "data": {"games": {
            "Archipelago": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "a1"},
            "Pokemon Emerald": {"item_name_to_id": {"Potion": 13, "Badge": 20},
                "location_name_to_id": {"Route 103": 3, "Cave": 4}, "checksum": "e1"}}}})
    }

    /// Alice (slot 1) and Bob (slot 2) play; slot 3 is an item-link group.
    fn connected(slot: i64) -> Value {
        json!({"cmd": "Connected", "team": 0, "slot": slot, "players": [],
        "checked_locations": [1, 2], "missing_locations": [3, 4],
        "slot_info": {
            "1": {"name": "Alice", "game": "Pokemon Emerald", "type": 1},
            "2": {"name": "Bob", "game": "Pokemon Emerald", "type": 1},
            "3": {"name": "Group", "game": "Pokemon Emerald", "type": 2}
        }})
    }

    fn cfg(server: &str, name: &str, full: bool) -> SlotConfig {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cache_dir = std::env::temp_dir().join(format!(
            "amethyst-slot-{}-{n}-{name}-{full}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&cache_dir);
        SlotConfig {
            server: server.into(),
            name: name.into(),
            password: String::new(),
            full,
            cache_dir,
            seed_name: "1".into(),
            retry_invalid_slot: false,
            sleeps: false,
            text: None,
            outbound: None,
            logic: None,
        }
    }

    fn shared(names: &[&str]) -> Shared {
        Arc::new(Mutex::new(
            names
                .iter()
                .map(|n| (n.to_string(), SlotStatus::default()))
                .collect(),
        ))
    }

    /// Polls `shared` until `ok` holds (5 s at most) and returns that slot's status.
    async fn wait_for(shared: &Shared, name: &str, ok: impl Fn(&SlotStatus) -> bool) -> SlotStatus {
        let start = Instant::now();
        loop {
            let s = shared.lock().unwrap()[name].clone();
            if ok(&s) {
                return s;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "timed out: {s:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn cmds(seen: &Seen) -> Vec<(usize, String)> {
        seen.lock()
            .unwrap()
            .iter()
            .map(|(c, p)| (*c, p["cmd"].as_str().unwrap().to_owned()))
            .collect()
    }

    #[test]
    fn debug_hides_the_password() {
        let mut c = cfg("h:1", "P1", false);
        c.password = "s3cr3t".into();
        assert!(!format!("{c:?}").contains("s3cr3t"));
    }

    #[test]
    fn backoff_doubles_caps_and_jitters() {
        let mid = 200; // seed % 401 == 200: no jitter
        let secs: Vec<u64> = (0..9).map(|n| backoff(n, mid).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(backoff(40, mid), Duration::from_secs(60));
        assert_eq!(backoff(0, 0), Duration::from_millis(800));
        assert_eq!(backoff(0, 400), Duration::from_millis(1200));
        for seed in [0, 7, 123_456_789, u64::MAX] {
            let d = backoff(3, seed).as_millis();
            assert!((6400..=9600).contains(&d), "{d}");
        }
    }

    #[test]
    fn backoff_resets_after_a_stable_connection() {
        assert_eq!(next_attempt(5, None), 5);
        assert_eq!(next_attempt(5, Some(Duration::from_secs(29))), 5);
        assert_eq!(next_attempt(5, Some(Duration::from_secs(30))), 0);
    }

    #[tokio::test]
    async fn dropped_socket_reconnects() {
        // The first two connections are dropped on Connect; the third one is accepted.
        let (addr, seen) = mock(|conn, p| match (conn, p["cmd"].as_str().unwrap()) {
            (0 | 1, "Connect") => None,
            (_, "Connect") => Some(vec![connected(2)]),
            _ => Some(vec![]),
        })
        .await;
        let shared = shared(&["Bob"]);
        let task = tokio::spawn(run_slot(
            cfg(&addr, "Bob", false),
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(300),
        ));
        let retry = |s: &SlotStatus| match s.state {
            ConnState::Reconnecting { attempt, retry_at } => Some((attempt, retry_at)),
            _ => None,
        };
        let s = wait_for(&shared, "Bob", |s| retry(s).is_some()).await;
        let (attempt, first) = retry(&s).unwrap();
        assert_eq!((attempt, s.failures), (0, 1), "{s:?}");
        assert!(first > now_ms(), "{s:?}");
        let s = wait_for(&shared, "Bob", |s| retry(s).is_some_and(|(a, _)| a == 1)).await;
        let (_, second) = retry(&s).unwrap();
        assert_eq!(s.failures, 2);
        assert!(second > first, "{first} then {second}");
        let s = wait_for(&shared, "Bob", |s| s.state == ConnState::Connected).await;
        assert_eq!((s.checked, s.total), (2, 4));
        let connects: Vec<_> = (0..3).map(|c| (c, "Connect".to_owned())).collect();
        assert_eq!(cmds(&seen), connects);
        task.abort();
    }

    #[tokio::test]
    async fn a_new_attempt_shows_connecting_and_keeps_failures() {
        // Connection 0 drops on Connect; connection 1 never answers it.
        let (addr, _) = mock(|conn, p| match (conn, p["cmd"].as_str().unwrap()) {
            (0, "Connect") => None,
            _ => Some(vec![]),
        })
        .await;
        let shared = shared(&["Bob"]);
        let (tx, mut rx) = watch::channel(());
        let task = tokio::spawn(run_slot(
            cfg(&addr, "Bob", false),
            shared.clone(),
            tx,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(100),
        ));
        let s = wait_for(&shared, "Bob", |s| s.state != ConnState::Connecting).await;
        assert!(matches!(s.state, ConnState::Reconnecting { .. }), "{s:?}");
        assert_eq!(s.failures, 1);
        rx.borrow_and_update();
        tokio::time::timeout(Duration::from_secs(5), rx.changed())
            .await
            .unwrap()
            .unwrap();
        let s = shared.lock().unwrap()["Bob"].clone();
        assert_eq!((s.state, s.failures), (ConnState::Connecting, 1));
        task.abort();
    }

    #[tokio::test]
    async fn invalid_slot_is_retried_when_asked() {
        let (addr, seen) = mock(|_, _| {
            Some(vec![
                json!({"cmd": "ConnectionRefused", "errors": ["InvalidSlot"]}),
            ])
        })
        .await;
        let shared = shared(&["Nobody"]);
        let mut cfg = cfg(&addr, "Nobody", false);
        cfg.retry_invalid_slot = true;
        let task = tokio::spawn(run_slot(
            cfg,
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(1),
        ));
        let s = wait_for(&shared, "Nobody", |s| s.failures >= 2).await;
        assert!(!matches!(s.state, ConnState::Refused(_)), "{s:?}");
        assert!(cmds(&seen).len() >= 2);
        task.abort();
    }

    #[tokio::test]
    async fn refusal_is_terminal() {
        let (addr, seen) = mock(|_, _| {
            Some(vec![
                json!({"cmd": "ConnectionRefused", "errors": ["InvalidSlot"]}),
            ])
        })
        .await;
        let shared = shared(&["Nobody"]);
        let task = run_slot(
            cfg(&addr, "Nobody", false),
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(1),
        );
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("the slot task ends");
        assert_eq!(
            shared.lock().unwrap()["Nobody"].state,
            ConnState::Refused(vec!["InvalidSlot".into()])
        );
        assert_eq!(cmds(&seen), [(0, "Connect".to_owned())]);
    }

    #[tokio::test]
    async fn bad_address_is_refused() {
        let shared = shared(&["Bob"]);
        run_slot(
            cfg("ws://h:1/path", "Bob", false),
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::ZERO,
        )
        .await;
        assert!(matches!(
            &shared.lock().unwrap()["Bob"].state,
            ConnState::Refused(r) if r.len() == 1
        ));
    }

    #[tokio::test]
    async fn status_only_slot_sends_only_connect_per_connection() {
        // The server pushes a few packets in reply to Connect; connection 0 is then closed.
        let (addr, seen) = mock(|conn, p| match p["cmd"].as_str().unwrap() {
            "Connect" => {
                let mut v = vec![
                    connected(2),
                    json!({"cmd": "RoomUpdate", "checked_locations": [3, 3 + conn]}),
                    json!({"cmd": "ReceivedItems", "index": 0,
                        "items": [{"item": 13, "location": 1, "player": 1}]}),
                ];
                if conn == 0 {
                    v.push(Value::Null);
                }
                Some(v)
            }
            _ => Some(vec![]),
        })
        .await;
        let shared = shared(&["Bob"]);
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(run_slot(
            cfg(&addr, "Bob", false),
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            async move {
                let _ = stopped.await;
            },
            |_| Duration::from_millis(1),
        ));
        // Connection 1's own RoomUpdate: anything sent after Connect would be sent by now.
        let s = wait_for(&shared, "Bob", |s| s.checked == 4).await;
        assert_eq!((s.state, s.last_sent), (ConnState::Connected, None));
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("the slot task stops")
            .unwrap();
        assert_eq!(
            cmds(&seen),
            [(0, "Connect".to_owned()), (1, "Connect".to_owned())]
        );
    }

    #[tokio::test]
    async fn full_slot_watches_every_player_status() {
        let (addr, seen) = mock(|_, p| {
            Some(match p["cmd"].as_str().unwrap() {
                "GetDataPackage" => vec![data_package()],
                "Connect" => vec![connected(1)],
                "Get" => vec![
                    json!({"cmd": "Retrieved", "keys": {
                        "_read_client_status_0_1": 20, "_read_client_status_0_2": 5}}),
                    json!({"cmd": "SetReply", "key": "_read_client_status_0_2", "value": 30}),
                ],
                _ => vec![],
            })
        })
        .await;
        let shared = shared(&["Alice", "Bob"]);
        let task = spawn_slot(
            cfg(&addr, "Alice", true),
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            jittered,
        );
        let bob = wait_for(&shared, "Bob", |s| s.goal_status == Some(30)).await;
        assert_eq!(bob.state, ConnState::Connecting, "only the goal is written");
        assert_eq!(shared.lock().unwrap()["Alice"].goal_status, Some(20));
        let keys = json!([
            "_read_client_status_0_1",
            "_read_client_status_0_2",
            "_read_hints_0_1"
        ]);
        let seen = seen.lock().unwrap().clone();
        let tail: Vec<_> = seen
            .into_iter()
            .map(|(_, p)| p)
            .filter(|p| p["cmd"] == "SetNotify" || p["cmd"] == "Get")
            .collect();
        assert_eq!(
            tail,
            [
                json!({"cmd": "SetNotify", "keys": keys}),
                json!({"cmd": "Get", "keys": keys})
            ]
        );
        task.abort();
    }

    /// How many missing locations are in logic, for the latest state of the slot.
    fn in_logic(s: &SlotStatus) -> Option<usize> {
        match &s.logic {
            Report::Ready {
                epoch,
                items,
                in_logic,
                ..
            } if (*epoch, *items) == (s.epoch, s.items.len()) => {
                Some(s.missing.intersection(in_logic).count())
            }
            _ => None,
        }
    }

    #[tokio::test]
    async fn full_slot_feeds_the_helper_and_drops_packets_of_an_older_connection() {
        // `Say` drives the server: "items" sends three Potions, "check" checks location 3, "drop"
        // closes the connection.
        let (addr, seen) = mock(|_, p| match p["cmd"].as_str().unwrap() {
            "GetDataPackage" => Some(vec![data_package()]),
            "Connect" => Some(vec![connected(1)]),
            "Get" => Some(vec![json!({"cmd": "Retrieved", "keys": {}})]),
            "Say" if p["text"] == "items" => Some(vec![items(0, &[(13, 2), (13, 2), (13, 1)])]),
            "Say" if p["text"] == "check" => {
                Some(vec![json!({"cmd": "RoomUpdate", "checked_locations": [3]})])
            }
            "Say" if p["text"] == "drop" => None,
            _ => Some(vec![]),
        })
        .await;
        let (tx, outbound) = mpsc::unbounded_channel();
        let log = Log::new("slot");
        let path = log.0.clone();
        let helper = Helper::new(move || Ok(command("python3", &path, "")));
        let mut cfg = cfg(&addr, "Alice", true);
        cfg.outbound = Some(outbound);
        cfg.logic = Some(LogicHandle::new(&helper, "Alice", "/yamls/alice".into()));
        let shared = shared(&["Alice", "Bob"]);
        let task = tokio::spawn(run_slot(
            cfg,
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(1),
        ));
        let say = |text: &str| ClientMessage::Say { text: text.into() };

        // The first locations are in logic, one per item: 1 and 2 are checked, 3 is not.
        let s = wait_for(&shared, "Alice", |s| in_logic(s).is_some()).await;
        assert_eq!((s.epoch, in_logic(&s)), (1, Some(0)));
        tx.send((1, say("items"))).unwrap();
        wait_for(&shared, "Alice", |s| in_logic(s) == Some(1)).await;
        let asked = log.asked("Alice");
        assert_eq!(
            asked[0],
            json!({"op": "load", "slot": "Alice", "game": "Pokemon Emerald", "number": 1,
                "name": "Alice", "team": 0, "slot_data": null, "yaml_dir": "/yamls/alice"})
        );
        assert_eq!(
            asked[asked.len() - 1],
            json!({"op": "update", "slot": "Alice", "rev": [1, 3], "locations": [1, 2, 3, 4],
                "items": [[13, 9, 2, 0], [13, 9, 2, 0], [13, 9, 1, 0]]})
        );

        // A checked location leaves the count at once: the helper isn't asked.
        tx.send((1, say("check"))).unwrap();
        let s = wait_for(&shared, "Alice", |s| s.missing.len() == 1).await;
        assert_eq!(in_logic(&s), Some(0));

        // Forced reconnect: what was queued for connection 1 never reaches connection 2.
        tx.send((1, say("drop"))).unwrap();
        let s = wait_for(&shared, "Alice", |s| s.epoch == 2 && in_logic(s).is_some()).await;
        assert_eq!(s.state, ConnState::Connected);
        tx.send((1, say("stale"))).unwrap();
        tx.send((2, say("fresh"))).unwrap();
        wait_for(&shared, "Alice", |_| {
            seen.lock()
                .unwrap()
                .iter()
                .any(|(_, p)| p["text"] == "fresh")
        })
        .await;
        task.abort();
        let ops = log.ops("Alice");
        assert_eq!(ops, ["load", "update", "update", "update"], "loaded once");

        // Nothing but our own reads and `Say` goes out.
        let log: Vec<(usize, String)> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(c, p)| {
                let what = p["text"].as_str().or(p["keys"][0].as_str()).unwrap_or("");
                (*c, format!("{} {what}", p["cmd"].as_str().unwrap()))
            })
            .collect();
        let want: Vec<(usize, String)> = [
            (0, "GetDataPackage "),
            (0, "Connect "),
            (0, "SetNotify _read_client_status_0_1"),
            (0, "Get _read_client_status_0_1"),
            (0, "Say items"),
            (0, "Say check"),
            (0, "Say drop"),
            (1, "Connect "),
            (1, "SetNotify _read_client_status_0_1"),
            (1, "Get _read_client_status_0_1"),
            (1, "Say fresh"),
        ]
        .iter()
        .map(|(c, w)| (*c, w.to_string()))
        .collect();
        assert_eq!(log, want);
    }

    /// Runs Alice's slot on `server` with a helper that never reads, and gives the status once it has
    /// `items` on connection `epoch`, then all the states the helper was sent.
    async fn sent_states(server: &str, epoch: u64, items: usize) -> (SlotStatus, Vec<State>) {
        let (helper, mut unread) = Unread::new();
        let mut cfg = cfg(server, "Alice", true);
        cfg.logic = Some(LogicHandle::new(&helper, "Alice", PathBuf::new()));
        let shared = shared(&["Alice"]);
        let (changed, mut changes) = watch::channel(());
        let task = tokio::spawn(run_slot(
            cfg,
            shared.clone(),
            changed,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(1),
        ));
        let mut states = Vec::new();
        let status = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                changes.changed().await.unwrap();
                states.append(&mut unread.states());
                let status = shared.lock().unwrap()["Alice"].clone();
                if (status.epoch, status.items.len()) == (epoch, items) {
                    return status;
                }
            }
        });
        let status = status.await.expect("timed out");
        task.abort();
        (status, states)
    }

    #[tokio::test]
    async fn a_frame_of_many_packets_gives_the_helper_one_state() {
        // Then a frame with nothing new, and one with an item.
        let (addr, _) = mock(|_, p| match p["cmd"].as_str().unwrap() {
            "GetDataPackage" => Some(vec![data_package()]),
            "Connect" => {
                let mut packets = vec![connected(1), items(0, &[(13, 2); 1000])];
                packets.extend((1000..1500).map(|n| items(n, &[(20, 2)])));
                Some(packets)
            }
            "SetNotify" => Some(vec![items(0, &[(13, 2)]), items(1500, &[])]),
            "Get" => Some(vec![items(1500, &[(20, 1)])]),
            _ => Some(vec![]),
        })
        .await;
        let (status, states) = sent_states(&addr, 1, 1501).await;
        assert_eq!(status.items[999..1001], [13, 20]);
        let sent: Vec<_> = states.iter().map(|s| (s.epoch, s.items.len())).collect();
        assert_eq!(sent, [(1, 1500), (1, 1501)]);
        assert_eq!(*states[1].locations, [1, 2, 3, 4].into());
    }

    #[tokio::test]
    async fn each_connection_gives_the_helper_its_state_once() {
        // Without items on the second one, and closed after each `Connected` but the last.
        let (addr, _) = mock(|conn, p| match p["cmd"].as_str().unwrap() {
            "GetDataPackage" => Some(vec![data_package()]),
            "Connect" => Some(match conn {
                1 => vec![connected(1), Value::Null],
                0 => vec![connected(1), items(0, &[(13, 2)]), Value::Null],
                _ => vec![connected(1), items(0, &[(13, 2), (20, 2)])],
            }),
            _ => Some(vec![]),
        })
        .await;
        let (_, states) = sent_states(&addr, 3, 2).await;
        let sent: Vec<_> = states.iter().map(|s| (s.epoch, s.items.len())).collect();
        assert_eq!(sent, [(1, 1), (2, 0), (3, 2)]);
    }

    #[tokio::test]
    async fn the_report_copier_ends_with_the_slot_task() {
        // The helper stays, so its reports never close.
        let helper = Helper::new(|| Err(Why::NoTracker));
        let mut cfg = cfg("ws://127.0.0.1:1", "Alice", true);
        cfg.logic = Some(LogicHandle::new(&helper, "Alice", PathBuf::new()));
        let shared = shared(&["Alice"]);
        let (changed, mut changes) = watch::channel(());
        let (stop, cancel) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(run_slot(
            cfg,
            shared.clone(),
            changed,
            Arc::new(Semaphore::new(4)),
            async {
                let _ = cancel.await;
            },
            |_| Duration::from_secs(60),
        ));
        wait_for(&shared, "Alice", |s| s.logic != Report::Loading).await;
        stop.send(()).unwrap();
        task.await.unwrap();
        // Every `changed` sender is gone once the copier ended too.
        tokio::time::timeout(Duration::from_secs(5), async {
            while changes.changed().await.is_ok() {}
        })
        .await
        .expect("the report copier outlived its slot");
        drop(helper);
    }

    #[tokio::test]
    async fn a_reconnect_replays_items_without_double_counting() {
        // Every Connected comes with the whole item list from index 0; "drop" closes the socket.
        let (addr, _) = mock(|_, p| match p["cmd"].as_str().unwrap() {
            "GetDataPackage" => Some(vec![data_package()]),
            "Connect" => Some(vec![connected(1), items(0, &[(13, 2), (13, 2), (20, 1)])]),
            "Say" if p["text"] == "drop" => None,
            _ => Some(vec![]),
        })
        .await;
        let (tx, outbound) = mpsc::unbounded_channel();
        let mut cfg = cfg(&addr, "Alice", true);
        cfg.outbound = Some(outbound);
        let shared = shared(&["Alice"]);
        let task = tokio::spawn(run_slot(
            cfg,
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(1),
        ));
        let counted = |s: &SlotStatus| {
            let mut ids = s.items.to_vec();
            ids.sort();
            ids
        };
        let s = wait_for(&shared, "Alice", |s| s.epoch == 1 && s.items.len() == 3).await;
        assert_eq!(counted(&s), [13, 13, 20]);
        tx.send((
            1,
            ClientMessage::Say {
                text: "drop".into(),
            },
        ))
        .unwrap();
        let s = wait_for(&shared, "Alice", |s| s.epoch == 2 && s.items.len() >= 3).await;
        // Give a double count the time to show.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let s2 = shared.lock().unwrap()["Alice"].clone();
        assert_eq!(counted(&s2), [13, 13, 20], "{s:?}");
        let names: Vec<String> = s2.items.iter().map(|&id| s2.names.item_name(id)).collect();
        assert_eq!(names.iter().filter(|n| *n == "Potion").count(), 2);
        assert_eq!(names.iter().filter(|n| *n == "Badge").count(), 1);
        task.abort();
    }

    fn chat_line(n: usize) -> Value {
        json!({"cmd": "PrintJSON", "type": "Chat", "slot": 2, "team": 0, "message": n.to_string(),
            "data": [{"text": format!("Bob: {n}")}]})
    }

    fn item_send(from: i64, to: i64) -> Value {
        json!({"cmd": "PrintJSON", "type": "ItemSend", "receiving": to,
            "item": {"item": 13, "location": 9, "player": from, "flags": 0},
            "data": [{"text": from.to_string(), "type": "player_id"}, {"text": " sent an item"}]})
    }

    #[tokio::test]
    async fn text_slot_keeps_newest_chat_lines_and_last_sent_across_a_reconnect() {
        // Connection 0: 1200 lines, then Bob (2) sends to Alice (1), then the socket drops.
        // Connection 1: 1200 more lines, then Alice finds her own item.
        let (addr, seen) = mock(|conn, p| match p["cmd"].as_str().unwrap() {
            "GetDataPackage" => Some(vec![data_package()]),
            "Connect" => {
                let mut v = vec![connected(1)];
                v.extend((0..1200).map(|n| chat_line(conn * 1200 + n)));
                v.push(if conn == 0 {
                    item_send(2, 1)
                } else {
                    item_send(1, 1)
                });
                Some(v)
            }
            "Get" if conn == 0 => None,
            "Get" => Some(vec![json!({"cmd": "Retrieved", "keys": {}})]),
            _ => Some(vec![]),
        })
        .await;
        let shared = shared(&["Alice", "Bob"]);
        let (chat, chat_rx) = watch::channel(ChatBuffer::default());
        let mut cfg = cfg(&addr, "Alice", true);
        cfg.text = Some(TextLink {
            mine: BTreeSet::from([1]),
            order: ["Alice".to_owned()].into(),
            chat,
        });
        let task = tokio::spawn(run_slot(
            cfg,
            shared.clone(),
            watch::channel(()).0,
            Arc::new(Semaphore::new(4)),
            std::future::pending(),
            |_| Duration::from_millis(1),
        ));
        let alice = wait_for(&shared, "Alice", |s| s.last_sent.is_some()).await;
        let bob = shared.lock().unwrap()["Bob"].clone();
        assert!(bob.last_sent.is_some_and(|t| t <= alice.last_sent.unwrap()));
        let buf = chat_rx.borrow().clone();
        assert_eq!(buf.next_id, 2402);
        let lines = buf.since(0);
        let ids: Vec<u64> = lines.iter().map(|e| e.id).collect();
        assert_eq!(ids, (402..2402).collect::<Vec<_>>());
        assert_eq!(ids.len(), CHAT_LINES);
        assert_eq!(lines[0].line.parts[0].text, "Bob: 402");
        assert_eq!(lines[CHAT_LINES - 1].line.item_send, Some((1, 1)));
        assert!(lines.iter().all(|e| e.time > 0));
        // Both connections were text connections.
        let tags: Vec<Value> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| p["cmd"] == "Connect")
            .map(|(_, p)| p["tags"].clone())
            .collect();
        assert_eq!(tags, [json!(["Tracker"]), json!(["Tracker"])]);
        task.abort();
    }

    /// Pushes `text` as received by slot `from`, which it is about.
    pub(crate) fn push(c: &mut ChatBuffer, text: &str, from: i64, now: u64) -> bool {
        let raw: PrintJson = serde_json::from_value(json!({"data": [{"text": text}]})).unwrap();
        let line = ChatLine {
            kind: String::new(),
            parts: vec![],
            item_send: None,
        };
        c.push(&raw, line, [format!("P{from}")].into(), from, now)
    }

    /// Each entry's id and slots.
    pub(crate) fn about(entries: &[ChatEntry]) -> Vec<(u64, String)> {
        let slots = |e: &ChatEntry| e.slots.iter().cloned().collect::<Vec<_>>().join(",");
        entries.iter().map(|e| (e.id, slots(e))).collect()
    }

    #[test]
    fn equal_lines_of_several_slots_are_one_entry_for_a_while() {
        let mut c = ChatBuffer::default();
        // Twice on slot 1 is two lines, on slot 2 as well.
        for (from, now) in [(1, 1000), (1, 1001), (2, 1002), (2, 1003)] {
            assert!(push(&mut c, "a", from, now));
        }
        let both = |id| (id, "P1,P2".to_owned());
        assert_eq!(about(&c.since(0)), [both(0), both(1)]);
        // Another line, then the same one just in time and too late.
        push(&mut c, "b", 3, 1004);
        push(&mut c, "a", 3, 2999);
        push(&mut c, "a", 4, 3001);
        assert_eq!(
            about(&c.since(0)),
            [
                (0, "P1,P2,P3".to_owned()),
                both(1),
                (2, "P3".to_owned()),
                (3, "P4".to_owned())
            ]
        );
    }

    #[test]
    fn an_entry_changed_after_it_was_sent_is_sent_again() {
        let mut c = ChatBuffer::default();
        push(&mut c, "a", 1, 0);
        push(&mut c, "b", 1, 0);
        let sent = c.changes;
        assert!(c.since(sent).is_empty());
        push(&mut c, "a", 2, 1);
        assert_eq!(about(&c.since(sent)), [(0, "P1,P2".to_owned())]);
        // A copy that says nothing new isn't.
        let sent = c.changes;
        let raw = serde_json::from_value(json!({"data": [{"text": "b"}]})).unwrap();
        let line = c.since(0)[1].line.clone();
        assert!(!c.push(&raw, line, BTreeSet::new(), 3, 1));
        assert!(c.since(sent).is_empty());
    }

    #[test]
    fn lines_to_everyone_come_from_the_first_connected_slot() {
        let link = TextLink {
            mine: BTreeSet::new(),
            order: ["P3", "P1", "P2"].map(str::to_owned).into(),
            chat: watch::channel(ChatBuffer::default()).0,
        };
        let now = 10_000;
        // Who listens, with these slots connected for this long.
        let listening = |connected: &[(&str, u64)]| -> String {
            let mut map = shared(&["P1", "P2", "P3"]).lock().unwrap().clone();
            for (n, ms) in connected {
                let st = map.get_mut(*n).unwrap();
                (st.state, st.connected_at) = (ConnState::Connected, now - ms);
            }
            let names = connected.iter().map(|(n, _)| *n);
            (names
                .filter(|n| link.listens(&map, n, now))
                .collect::<Vec<_>>())
            .join(",")
        };
        assert_eq!(listening(&[("P1", 9000), ("P2", 9000), ("P3", 9000)]), "P3");
        assert_eq!(listening(&[("P1", 9000), ("P2", 9000)]), "P1");
        assert_eq!(listening(&[("P2", 9000)]), "P2");
        // P3 is just back: P1 goes on for a while, P2 stays silent.
        assert_eq!(
            listening(&[("P1", 9000), ("P2", 9000), ("P3", 1999)]),
            "P1,P3"
        );
        assert_eq!(listening(&[("P1", 9000), ("P2", 9000), ("P3", 2000)]), "P3");
    }

    #[test]
    fn item_send_sets_last_sent_of_the_sender() {
        let map = track(&[
            json!([data_package()]),
            json!([connected(1)]),
            json!([item_send(2, 1)]),
        ]);
        assert_eq!(map["Bob"].last_sent, Some(3));
        assert_eq!(map["Alice"].last_sent, None);
    }

    #[test]
    fn a_slotlock_slot_says_what_it_locks_and_no_other_game_does() {
        let data =
            json!({"locked_slots": ["Bob", "Cy"], "item_locations": {"Unlock Bob": [[1, 3]]}});
        let locks = |game: &str, data: &Value| {
            let mut c = connected(1);
            c["slot_data"] = data.clone();
            c["slot_info"]["1"]["game"] = json!(game);
            track(&[json!([data_package()]), json!([c])])["Alice"]
                .locks
                .clone()
        };
        let names = |l: &[&str]| Some(Arc::new(l.iter().map(|n| n.to_string()).collect()));
        assert_eq!(locks("SlotLock", &data), names(&["Bob", "Cy"]));
        assert_eq!(locks("SlotLock", &json!({"locked_slots": "?"})), names(&[]));
        assert_eq!(locks("Pokemon Emerald", &data), None);
    }

    fn frame(packets: Value) -> String {
        packets.to_string()
    }

    /// Feeds `frames` through a watching full session for Alice and the tracker.
    fn track(frames: &[Value]) -> BTreeMap<String, SlotStatus> {
        let mut session = Session::new("Alice", "", "u", cfg("", "track", true).cache_dir)
            .watch_client_status()
            .with_text(BTreeSet::from([1]));
        let mut tracker = Tracker::default();
        let mut map = BTreeMap::from([
            ("Alice".to_owned(), SlotStatus::default()),
            ("Bob".to_owned(), SlotStatus::default()),
        ]);
        for (t, f) in (1u64..).zip(frames) {
            let mut events = vec![];
            session
                .handle_frame(&frame(f.clone()), |_, ev| events.push(ev.clone()))
                .unwrap();
            tracker.frame(&mut map, "Alice", &session, &events, t);
        }
        map
    }

    /// Alice (1) receives a Potion from Bob's (2) Route 103; Alice's Cave holds Bob's Badge, behind
    /// an entrance; slot 9 and item/location 99 are unknown.
    fn hints_reply(key: &str) -> Value {
        json!({"cmd": "SetReply", "key": key, "value": [
            {"receiving_player": 1, "finding_player": 2, "location": 3, "item": 13,
             "found": false, "class": "Hint"},
            {"receiving_player": 2, "finding_player": 1, "location": 4, "item": 20, "found": true,
             "entrance": "Cave Door", "item_flags": 1, "status": 40, "class": "Hint"},
            {"receiving_player": 9, "finding_player": 1, "location": 99, "item": 99,
             "found": false, "status": 30}
        ]})
    }

    fn hint(receiving: &str, finding: &str, item: &str, location: &str) -> HintRow {
        HintRow {
            receiving: receiving.into(),
            finding: finding.into(),
            item: item.into(),
            location: location.into(),
            entrance: String::new(),
            found: false,
            status: 0,
            item_flags: 0,
        }
    }

    #[test]
    fn own_hints_key_fills_named_hint_rows() {
        let map = track(&[
            json!([room_info()]),
            json!([data_package()]),
            json!([connected(1)]),
            json!([hints_reply("_read_hints_0_1")]),
        ]);
        let want = vec![
            hint("Alice", "Bob", "Potion", "Route 103"),
            HintRow {
                entrance: "Cave Door".into(),
                found: true,
                status: 40,
                item_flags: 1,
                ..hint("Bob", "Alice", "Badge", "Cave")
            },
            HintRow {
                status: 30,
                ..hint("9", "Alice", "Unknown", "Unknown")
            },
        ];
        assert_eq!(*map["Alice"].hints, want);
        assert!(map["Bob"].hints.is_empty());
    }

    #[test]
    fn a_new_hints_list_replaces_the_old_one() {
        // MultiServer re-sends the whole list: here the Potion is now found and the rest are gone.
        let update = json!({"cmd": "SetReply", "key": "_read_hints_0_1", "value": [
            {"receiving_player": 1, "finding_player": 2, "location": 3, "item": 13,
             "found": true, "class": "Hint"}
        ]});
        let map = track(&[
            json!([room_info()]),
            json!([data_package()]),
            json!([connected(1)]),
            json!([hints_reply("_read_hints_0_1")]),
            json!([update]),
        ]);
        let want = vec![HintRow {
            found: true,
            ..hint("Alice", "Bob", "Potion", "Route 103")
        }];
        assert_eq!(*map["Alice"].hints, want);
    }

    #[test]
    fn hints_count_as_read_from_the_first_list_that_parses() {
        let alice = |frames: &[Value]| {
            let mut all = vec![
                json!([room_info()]),
                json!([data_package()]),
                json!([connected(1)]),
            ];
            all.extend_from_slice(frames);
            track(&all)["Alice"].hints_read
        };
        let reply = |v: Value| json!([{"cmd": "Retrieved", "keys": {"_read_hints_0_1": v}}]);
        assert!(!alice(&[]));
        assert!(!alice(&[reply(json!(null)), reply(json!({"oops": 1}))]));
        assert!(!alice(&[json!([hints_reply("_read_hints_0_2")])]), "Bob's");
        assert!(alice(&[reply(json!([]))]), "an empty list is a list");
        assert!(alice(&[reply(json!([])), reply(json!(null))]), "kept");
        assert!(alice(&[reply(json!([])), json!([connected(1)])]), "kept");
    }

    #[test]
    fn other_keys_and_malformed_hints_change_nothing() {
        let rows = |frames: &[Value]| {
            let mut all = vec![
                json!([room_info()]),
                json!([data_package()]),
                json!([connected(1)]),
            ];
            all.extend_from_slice(frames);
            track(&all)["Alice"].hints.clone()
        };
        let good = rows(&[json!([hints_reply("_read_hints_0_1")])]);
        assert_eq!(good.len(), 3);
        // Bob's key, or another team's, is not Alice's.
        assert!(rows(&[json!([hints_reply("_read_hints_0_2")])]).is_empty());
        assert!(rows(&[json!([hints_reply("_read_hints_1_1")])]).is_empty());
        // A value that is not a hint list keeps the rows before it.
        let bad = json!({"cmd": "Retrieved", "keys": {"_read_hints_0_1": {"oops": 1}}});
        assert_eq!(
            rows(&[json!([hints_reply("_read_hints_0_1")]), json!([bad])]),
            good
        );
    }

    #[test]
    fn hint_points_follow_connected_and_every_room_update() {
        let mut c = connected(1);
        c["hint_points"] = json!(4);
        let base = [json!([room_info()]), json!([data_package()]), json!([c])];
        let alice = |extra: &[Value]| {
            let mut all = base.to_vec();
            all.extend_from_slice(extra);
            track(&all).remove("Alice").unwrap()
        };
        let at_connect = alice(&[]);
        assert_eq!((at_connect.hint_points, at_connect.hint_cost_pct), (4, 10));
        // A check earns points; a spent hint sends the points alone.
        let after = alice(&[
            json!([{"cmd": "RoomUpdate", "checked_locations": [3], "hint_points": 5}]),
            json!([{"cmd": "RoomUpdate", "hint_points": 1}]),
        ]);
        assert_eq!((after.hint_points, after.checked), (1, 3));
    }

    #[test]
    fn hint_cost_matches_multiserver() {
        assert_eq!(hint_cost(0, 500), 0);
        assert_eq!(hint_cost(10, 230), 23);
        // int() truncates the float product (0.29 * 100 = 28.999…).
        assert_eq!(hint_cost(29, 100), 28);
        assert_eq!(hint_cost(1, 5), 1);
    }

    fn items(index: i64, ids: &[(i64, i64)]) -> Value {
        let items: Vec<Value> = ids
            .iter()
            .map(|(item, player)| json!({"item": item, "location": 9, "player": player}))
            .collect();
        json!({"cmd": "ReceivedItems", "index": index, "items": items})
    }

    #[test]
    fn counts_follow_connected_and_room_updates_without_double_counting() {
        let map = track(&[
            json!([data_package()]),
            json!([connected(1), items(0, &[(13, 2)])]),
            json!([{"cmd": "Retrieved", "keys": {}}]),
            json!([{"cmd": "RoomUpdate", "checked_locations": [2]}]),
            json!([{"cmd": "RoomUpdate", "checked_locations": [2, 3]}]),
            // Reconnect: the fresh Connected recomputes.
            json!([connected(1), items(0, &[(13, 2)])]),
            json!([{"cmd": "Retrieved", "keys": {}}]),
            json!([items(1, &[(20, 1)])]),
        ]);
        let alice = &map["Alice"];
        assert_eq!((alice.checked, alice.total), (2, 4));
        assert_eq!(alice.last_sent, None);
    }

    #[test]
    fn a_checked_location_moves_from_missing_to_done() {
        let after = |frames: &[Value]| {
            let alice = track(frames).remove("Alice").unwrap();
            let ids = |set: &BTreeSet<i64>| set.iter().copied().collect::<Vec<_>>();
            assert_eq!(alice.checked, alice.done.len());
            (ids(&alice.done), ids(&alice.missing))
        };
        let update = json!([{"cmd": "RoomUpdate", "checked_locations": [2, 3]}]);
        let mut frames = vec![json!([data_package()]), json!([connected(1)])];
        assert_eq!(after(&frames), (vec![1, 2], vec![3, 4]));
        frames.push(update);
        assert_eq!(after(&frames), (vec![1, 2, 3], vec![4]));
        // The server went back to an older save.
        frames.push(json!([connected(1)]));
        assert_eq!(after(&frames), (vec![1, 2], vec![3, 4]));
        // A server that lists a location as both.
        let mut both = connected(1);
        both["missing_locations"] = json!([2, 3, 4]);
        frames.push(json!([both]));
        assert_eq!(after(&frames), (vec![1, 2], vec![3, 4]));
    }

    /// Alice's items after `frames` (the first is frame 2), newest first: (name, sender, time).
    fn recent(frames: &[Value]) -> Vec<(String, Option<String>, Option<u64>)> {
        let mut all = vec![json!([room_info(), data_package()])];
        all.extend_from_slice(frames);
        let mut items: Vec<_> = track(&all)["Alice"].counts.values().cloned().collect();
        items.sort_by_key(|i| std::cmp::Reverse(i.index));
        items
            .into_iter()
            .map(|i| (i.name, i.sender, i.time))
            .collect()
    }

    fn got(name: &str, sender: &str, time: Option<u64>) -> (String, Option<String>, Option<u64>) {
        (name.into(), Some(sender.into()), time)
    }

    #[test]
    fn only_items_that_arrive_while_connected_have_a_time() {
        let replay = json!([connected(1), items(0, &[(13, 2)])]);
        assert_eq!(
            recent(std::slice::from_ref(&replay)),
            [got("Potion", "Bob", None)]
        );
        assert_eq!(
            recent(&[replay, json!([items(1, &[(20, 1)])])]),
            [got("Badge", "Alice", Some(3)), got("Potion", "Bob", None)]
        );
        // The first item ever, on a connection that had none to replay.
        assert_eq!(
            recent(&[json!([connected(1)]), json!([items(0, &[(13, 9)])])]),
            [got("Potion", "9", Some(3))]
        );
    }

    #[test]
    fn an_item_from_the_server_has_no_sender() {
        let start = json!([connected(1), items(0, &[(13, 0)])]);
        assert_eq!(recent(&[start]), [("Potion".into(), None, None)]);
    }

    #[test]
    fn items_are_counted_by_name_with_the_flags_of_all_of_them() {
        let mut useful = items(6, &[(13, 1)]);
        useful["items"][0]["flags"] = json!(2);
        let map = track(&[
            json!([room_info(), data_package()]),
            json!([
                connected(1),
                items(0, &[(13, 2), (20, 1), (13, 2), (13, 2), (13, 2), (13, 2)])
            ]),
            json!([useful]),
            json!([items(7, &[(13, 2)])]),
        ]);
        let counts: Vec<_> = (map["Alice"].counts.values())
            .map(|i| (i.name.as_str(), i.count, i.index, i.flags))
            .collect();
        assert_eq!(counts, [("Badge", 1, 1, 0), ("Potion", 7, 7, 2)]);
    }

    #[test]
    fn a_reconnection_keeps_the_known_times_and_makes_up_none() {
        let first = json!([connected(1), items(0, &[(13, 2)])]);
        let live = json!([items(1, &[(20, 1)])]);
        // The last one was sent while Alice was away.
        let again = json!([connected(1), items(0, &[(13, 2), (20, 1), (13, 2)])]);
        let replayed = [got("Potion", "Bob", None), got("Badge", "Alice", Some(3))];
        let frames = [first.clone(), live.clone(), again.clone()];
        assert_eq!(recent(&frames), replayed);
        assert_eq!(recent(&[&frames[..], &[again]].concat()), replayed, "twice");
        // Nothing to replay, then a server that went back to an older save.
        assert_eq!(
            recent(&[first.clone(), live.clone(), json!([connected(1)])]),
            []
        );
        let other = json!([connected(1), items(0, &[(13, 2), (13, 1)])]);
        assert_eq!(
            recent(&[first, live, other]),
            [got("Potion", "Alice", None)],
            "another item than the one received then"
        );
    }
}
