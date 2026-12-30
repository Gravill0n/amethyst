//! One pack engine per full slot, each on its own OS thread (mlua has no `send`, so a
//! [`PackEngine`] can't live in a tokio task).
//!
//! The worker blocks for a message, drains the queue, then settles and evaluates once, unless
//! `Tracker.BulkUpdate` is on. A release of 500 items is one evaluation.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc::UnboundedSender, watch};

use crate::ap::protocol::ClientMessage;
use crate::ap::session::HandlerEvent;
use crate::engine::PackEngine;
use crate::lua::archipelago::SessionInfo;
use crate::pack::Pack;
use crate::pack::rules::AccessibilityLevel;

/// What the slot feeds its engine.
#[derive(Debug)]
pub enum Msg {
    /// A new connection reached `Connected`; send it before that connection's `Clear`.
    /// Packets the pack queues from then on are tagged with `epoch`.
    Session {
        epoch: u64,
        info: SessionInfo,
    },
    Event(HandlerEvent),
    Stop,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LogicState {
    Loading,
    Ready,
    /// The pack's `LOCATION_MAPPING` resolves no section (e.g. an items-only variant).
    NoPack,
    Failed(String),
}

/// What a report's evaluation had taken in.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Seen {
    /// The connection whose `Clear` ran last (0 before any).
    pub epoch: u64,
    /// How many of that connection's items were dispatched.
    pub items: usize,
    /// How many data-storage keys the pack asked that connection for and has no answer to yet.
    pub waiting: usize,
}

/// What gave a slot's logic. Two logics compare only if it is the same. Saved (see
/// `notify::RoomBaseline`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LogicId {
    /// The versions of Archipelago, of Universal Tracker and of the slot's apworld.
    pub archipelago: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracker: Option<String>,
    pub world: String,
    /// The digest of the YAML the world was built from, if it needs one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yaml: Option<String>,
}

impl LogicId {
    /// A pack's own identity, until the helper gives the logic: no Archipelago has a pack's uid as
    /// its version, so nothing saved from a pack is compared with an apworld's logic.
    fn of(pack: &Pack) -> LogicId {
        LogicId {
            archipelago: pack.manifest.package_uid.clone(),
            tracker: Some(pack.variant.clone()),
            world: pack.manifest.version.clone(),
            yaml: None,
        }
    }
}

/// Levels by AP location id.
pub type Levels = BTreeMap<i64, AccessibilityLevel>;

#[derive(Debug, Clone, PartialEq)]
pub struct LogicReport {
    /// The rest means something only once it is `Ready`.
    pub state: LogicState,
    /// The locations in logic. Checked ones, or some the slot doesn't have, may be among them.
    pub in_logic: Arc<BTreeSet<i64>>,
    /// Whether the slot's goal is in logic. A pack can't tell: always false.
    pub goal: bool,
    pub seen: Seen,
    pub id: LogicId,
    /// AP location id → best level among its `LOCATION_MAPPING` sections (ids whose codes
    /// resolve no section are left out). Like the errors, only for the pages.
    pub location_levels: Arc<Levels>,
    /// The first [`crate::lua::MAX_ERRORS`] distinct pack errors.
    pub errors: Arc<[String]>,
    /// How many pack errors were reported in all, repeats included.
    pub error_total: usize,
}

impl LogicReport {
    pub(crate) fn state(state: LogicState) -> LogicReport {
        LogicReport {
            state,
            in_logic: Arc::default(),
            goal: false,
            seen: Seen::default(),
            id: LogicId::default(),
            location_levels: Arc::default(),
            errors: Arc::default(),
            error_total: 0,
        }
    }
}

/// A packet the pack queued (`Get`/`SetNotify`), with the epoch of the session it was
/// queued under (0 before any [`Msg::Session`]).
pub type Outgoing = (u64, ClientMessage);

/// The worker thread. Dropping it stops the thread without waiting for it.
pub struct EngineHandle {
    tx: Sender<Msg>,
    reports: watch::Receiver<LogicReport>,
    stop: Arc<AtomicBool>,
}

impl EngineHandle {
    /// Queues `msg` (dropped if the worker has ended, e.g. after a failed load).
    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    /// The latest report; `Loading` until the pack has loaded and evaluated once.
    pub fn reports(&self) -> watch::Receiver<LogicReport> {
        self.reports.clone()
    }
}

/// Never joins: packs run uncapped (init, watches, handlers), so a looping one would block the
/// dropping thread, a tokio worker. The stop flag makes its Lua code error at the next check.
// ponytail: a pack looping through `pcall` survives the stop error and leaks its thread (and state) until exit.
impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.tx.send(Msg::Stop);
    }
}

/// Starts a thread that loads the slot's pack and runs it; the pack's packets go to `outgoing`.
pub fn spawn(pack: Pack, outgoing: UnboundedSender<Outgoing>) -> EngineHandle {
    spawn_with(pack, outgoing, |_| {})
}

/// [`spawn`], running `setup` on the engine right after the load (tests).
pub(crate) fn spawn_with(
    pack: Pack,
    outgoing: UnboundedSender<Outgoing>,
    setup: impl FnOnce(&PackEngine) + Send + 'static,
) -> EngineHandle {
    let (tx, rx) = mpsc::channel();
    let (report_tx, reports) = watch::channel(LogicReport::state(LogicState::Loading));
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let id = LogicId::of(&pack);
    std::thread::Builder::new()
        .name(format!("pack {}", pack.manifest.package_uid))
        .spawn(move || {
            // A panic (a bug, or one a pack provoked) must not leave a stale report.
            let ran = catch_unwind(AssertUnwindSafe(|| {
                match PackEngine::load_stoppable(pack, flag) {
                    Ok(engine) => {
                        setup(&engine);
                        let mut w = Worker {
                            engine,
                            id,
                            seen: Seen::default(),
                            asked: BTreeMap::new(),
                        };
                        w.run(&rx, &outgoing, &report_tx);
                    }
                    Err(e) => {
                        report_tx
                            .send_replace(LogicReport::state(LogicState::Failed(e.to_string())));
                    }
                }
            }));
            if let Err(panic) = ran {
                let msg = (panic.downcast_ref::<&str>().copied())
                    .or(panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("unknown panic");
                report_tx.send_replace(LogicReport::state(LogicState::Failed(format!(
                    "pack engine crashed: {msg}"
                ))));
            }
        })
        .expect("spawning a pack engine thread");
    EngineHandle { tx, reports, stop }
}

struct Worker {
    engine: PackEngine,
    id: LogicId,
    /// The next report's; `waiting` is set as it goes out.
    seen: Seen,
    /// The keys the pack asked the current connection for, each with how many of its `Get`s are
    /// not answered yet.
    asked: BTreeMap<String, usize>,
}

impl Worker {
    fn run(
        &mut self,
        rx: &Receiver<Msg>,
        outgoing: &UnboundedSender<Outgoing>,
        reports: &watch::Sender<LogicReport>,
    ) {
        let mut epoch = 0;
        // A message, then the rest of the queue: one evaluation per batch. The first pass
        // (right after the load) has no message.
        let mut first = None;
        loop {
            for msg in first.take().into_iter().chain(rx.try_iter()) {
                match msg {
                    Msg::Session { epoch: e, info } => {
                        // What the old connection's handlers queued keeps the old epoch.
                        self.flush(epoch, outgoing);
                        epoch = e;
                        self.seen.items = 0;
                        self.asked.clear();
                        self.engine.set_session(info);
                    }
                    Msg::Event(ev) => {
                        match &ev {
                            // Not at `Session`: a report in between has the old logic.
                            HandlerEvent::Clear(_) => self.seen.epoch = epoch,
                            HandlerEvent::Item { .. } => self.seen.items += 1,
                            HandlerEvent::Retrieved { key, .. } => self.answered(key),
                            _ => {}
                        }
                        self.engine.dispatch(&ev);
                    }
                    Msg::Stop => return,
                }
            }
            // PackEngine::settle evaluates even under BulkUpdate.
            let bulk = self.engine.bulk_update();
            if !bulk {
                self.engine.settle();
            }
            let report = (!bulk).then(|| report(&self.engine));
            // Counted before the report goes out, sent after it.
            let packets = self.take_outgoing();
            if let Some(mut report) = report {
                self.seen.waiting = self.asked.len();
                report.seen = self.seen.clone();
                report.id = self.id.clone();
                reports.send_replace(report);
            }
            for m in packets {
                let _ = outgoing.send((epoch, m));
            }
            match rx.recv() {
                Ok(msg) => first = Some(msg),
                Err(_) => return,
            }
        }
    }

    /// The packets the pack queued, for the caller to send, with their keys counted in `asked`.
    /// The server answers each `Get` once, whatever keys it repeats.
    fn take_outgoing(&mut self) -> Vec<ClientMessage> {
        let packets = self.engine.take_outgoing();
        for m in &packets {
            if let ClientMessage::Get(get) = m {
                for key in get.keys.iter().collect::<BTreeSet<_>>() {
                    *self.asked.entry(key.clone()).or_default() += 1;
                }
            }
        }
        packets
    }

    fn flush(&mut self, epoch: u64, outgoing: &UnboundedSender<Outgoing>) {
        for m in self.take_outgoing() {
            let _ = outgoing.send((epoch, m));
        }
    }

    /// Takes one answer to `key` in. Keys only our own session asked for are not in `asked`; one
    /// both asked for counts as answered at the first answer, which the pack gets too.
    fn answered(&mut self, key: &str) {
        if let Some(gets) = self.asked.get_mut(key) {
            *gets -= 1;
            if *gets == 0 {
                self.asked.remove(key);
            }
        }
    }
}

fn report(engine: &PackEngine) -> LogicReport {
    let (state, levels) = match location_levels(engine) {
        Ok(levels) if levels.is_empty() => (LogicState::NoPack, levels),
        Ok(levels) => (LogicState::Ready, levels),
        Err(e) => (
            LogicState::Failed(format!("reading LOCATION_MAPPING: {e}")),
            Default::default(),
        ),
    };
    let normal = levels
        .iter()
        .filter(|(_, level)| **level == AccessibilityLevel::Normal);
    LogicReport {
        in_logic: Arc::new(normal.map(|(id, _)| *id).collect()),
        location_levels: Arc::new(levels),
        errors: engine.errors().into(),
        error_total: engine.error_count(),
        ..LogicReport::state(state)
    }
}

/// Each `LOCATION_MAPPING` id's best section level, as of the last evaluation.
pub fn location_levels(engine: &PackEngine) -> mlua::Result<Levels> {
    let mut levels = Levels::new();
    for (id, codes) in engine.location_mapping()?.unwrap_or_default() {
        let sections = codes.iter().filter_map(|c| engine.section_for_code(c));
        if let Some(level) = sections.map(|s| s.level).max() {
            levels.insert(id, level);
        }
    }
    Ok(levels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};
    use tokio::sync::mpsc::{UnboundedReceiver, error::TryRecvError, unbounded_channel};

    use crate::ap::protocol::{GameData, Get};
    use crate::ap::session::Session;

    const WAIT: Duration = Duration::from_secs(60);

    fn minipack() -> Pack {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        Pack::open(&dir).unwrap()
    }

    /// Test handlers: each item toggles `sword`; `Retrieved("bulk", v)` sets BulkUpdate,
    /// `("set", v)` sets `X`, `("ping")` queues `Get {"<evaluations> <X>"}`. Evaluations are
    /// counted through `$has|lamp|2` (`$func` results are memoised per evaluation).
    const HANDLERS: &str = r#"
        EVALS = 0
        local has0 = has
        function has(code, n)
            if code == "lamp" then EVALS = EVALS + 1 end
            return has0(code, n)
        end
        LOCATION_MAPPING = { [1] = { "@Overworld/Cave/Chest", "@Nowhere/Chest" }, [2] = "@Nowhere/Chest" }
        Archipelago:AddItemHandler("toggle", function()
            local s = Tracker:FindObjectForCode("sword")
            s.Active = not s.Active
        end)
        Archipelago:AddRetrievedHandler("test", function(key, value)
            if key == "bulk" then Tracker.BulkUpdate = value
            elseif key == "set" then X = value
            elseif key == "ping" then Archipelago:Get({ EVALS .. " " .. tostring(X) }) end
        end)"#;

    fn retrieved(key: &str, value: Value) -> Msg {
        Msg::Event(HandlerEvent::Retrieved {
            key: key.into(),
            value,
        })
    }

    fn item(index: i64) -> Msg {
        Msg::Event(HandlerEvent::Item {
            index,
            id: 100,
            name: "Sword".into(),
            player: 1,
        })
    }

    fn session(epoch: u64) -> Msg {
        Msg::Session {
            epoch,
            info: SessionInfo {
                slot: 1,
                ..SessionInfo::default()
            },
        }
    }

    /// A handle with [`HANDLERS`] whose worker waits for `go` before its first pass.
    fn handle(go: Receiver<()>) -> (EngineHandle, UnboundedReceiver<Outgoing>) {
        let (tx, rx) = unbounded_channel();
        let h = spawn_with(minipack(), tx, move |e| {
            e.lua().load(HANDLERS).exec().unwrap();
            go.recv_timeout(WAIT).unwrap();
        });
        (h, rx)
    }

    /// Sends a ping and returns the `(epoch, key)` it answers with.
    fn ping(h: &EngineHandle, rx: &mut UnboundedReceiver<Outgoing>) -> (u64, String) {
        h.send(retrieved("ping", Value::Null));
        let deadline = Instant::now() + WAIT;
        loop {
            match rx.try_recv() {
                Ok((epoch, ClientMessage::Get(Get { keys }))) => return (epoch, keys.join(",")),
                Ok(other) => panic!("unexpected {other:?}"),
                Err(TryRecvError::Empty) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("no ping answer: {e:?}"),
            }
        }
    }

    fn wait_report(h: &EngineHandle, done: impl Fn(&LogicReport) -> bool) -> LogicReport {
        let rx = h.reports();
        let deadline = Instant::now() + WAIT;
        loop {
            let r = rx.borrow().clone();
            if done(&r) {
                return r;
            }
            assert!(Instant::now() < deadline, "last report: {r:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn queued_items_are_one_evaluation_and_none_under_bulk_update() {
        let (go, wait) = mpsc::channel();
        let (h, mut rx) = handle(wait);
        h.send(session(1));
        for i in 0..200 {
            h.send(item(i));
        }
        go.send(()).unwrap();
        let report = wait_report(&h, |r| r.state != LogicState::Loading);
        assert_eq!(report.state, LogicState::Ready);
        assert_eq!(report.location_levels.keys().collect::<Vec<_>>(), [&1]);
        assert_eq!(
            ping(&h, &mut rx),
            (1, "1 nil".into()),
            "one batch, one evaluation"
        );

        h.send(retrieved("bulk", json!(true)));
        for i in 200..400 {
            h.send(item(i));
            if i % 50 == 0 {
                // Separate batches: each would evaluate without the BulkUpdate check.
                assert_eq!(ping(&h, &mut rx).1, "1 nil");
            }
        }
        assert_eq!(
            ping(&h, &mut rx).1,
            "1 nil",
            "nothing evaluated under BulkUpdate"
        );

        h.send(retrieved("bulk", json!(false)));
        h.send(session(2));
        let (epoch, key) = ping(&h, &mut rx);
        assert_eq!(epoch, 2);
        // The ping may share the batch of BulkUpdate = false (answered before its evaluation).
        assert!(matches!(key.as_str(), "1 nil" | "2 nil"), "{key}");
        assert_eq!(ping(&h, &mut rx).1, "2 nil");
    }

    #[test]
    fn handles_have_independent_globals_and_drop_stops_the_thread() {
        let (go_a, wait_a) = mpsc::channel();
        let (go_b, wait_b) = mpsc::channel();
        let (a, mut rx_a) = handle(wait_a);
        let (b, mut rx_b) = handle(wait_b);
        go_a.send(()).unwrap();
        go_b.send(()).unwrap();
        a.send(session(1));
        b.send(session(1));
        wait_report(&a, |r| r.state == LogicState::Ready);
        wait_report(&b, |r| r.state == LogicState::Ready);
        a.send(retrieved("set", json!("a")));
        assert_eq!(ping(&a, &mut rx_a).1, "1 a");
        assert_eq!(ping(&b, &mut rx_b).1, "1 nil");

        // Dropping the handle stops the worker; its end drops the outgoing sender.
        let (dropped, done) = mpsc::channel();
        std::thread::spawn(move || {
            drop(a);
            dropped.send(()).unwrap();
        });
        done.recv_timeout(WAIT).expect("drop returns");
        let deadline = Instant::now() + WAIT;
        while rx_a.try_recv() != Err(TryRecvError::Disconnected) {
            assert!(Instant::now() < deadline, "the worker never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            ping(&b, &mut rx_b).1,
            "1 nil",
            "the other handle still runs"
        );
    }

    #[test]
    fn a_pack_without_location_mapping_is_no_pack() {
        let (tx, _rx) = unbounded_channel();
        let h = spawn(minipack(), tx);
        let r = wait_report(&h, |r| r.state != LogicState::Loading);
        assert_eq!(r.state, LogicState::NoPack);
        assert!(r.location_levels.is_empty());
        assert_eq!(r.errors.len(), 2, "init.lua's: {:?}", r.errors);
        assert_eq!(r.error_total, 2);
    }

    #[test]
    fn a_report_has_the_packs_normal_locations_in_logic_and_names_the_pack() {
        use AccessibilityLevel::{Cleared, None as Out, Normal};
        let (tx, _rx) = unbounded_channel();
        let pack = minipack();
        let (uid, version) = (
            pack.manifest.package_uid.clone(),
            pack.manifest.version.clone(),
        );
        let variant = pack.variant.clone();
        // Str and Arr need `sword`, Pot nothing. 3 is half checked; 5 has no section.
        let h = spawn_with(pack, tx, |e| {
            let lua = r#"
                LOCATION_MAPPING = {
                    [1] = "@Forms/Str/S",
                    [2] = "@Forms/Arr/S",
                    [3] = { "@Forms/Str/S", "@Map/Hut/Pot" },
                    [4] = "@Map/Hut/Pot",
                    [5] = "@Nowhere/Chest",
                }
                Tracker:FindObjectForCode("sword").Active = false
                Tracker:FindObjectForCode("@Forms/Str/S").AvailableChestCount = 0"#;
            e.lua().load(lua).exec().unwrap();
        });
        let r = wait_report(&h, |r| r.state != LogicState::Loading);
        let levels = [(1, Cleared), (2, Out), (3, Cleared), (4, Normal)];
        assert_eq!(*r.location_levels, levels.into());
        assert_eq!(*r.in_logic, [4].into());
        assert!(!r.goal);
        let id = LogicId {
            archipelago: uid,
            tracker: Some(variant),
            world: version,
            yaml: None,
        };
        assert_eq!(r.id, id);
    }

    /// Drops `h` on another thread; panics unless that returns within a second.
    fn drop_quickly(h: EngineHandle) {
        let (dropped, done) = mpsc::channel();
        std::thread::spawn(move || {
            drop(h);
            dropped.send(()).unwrap();
        });
        done.recv_timeout(Duration::from_secs(1))
            .expect("dropping the handle blocked");
    }

    #[test]
    fn dropping_a_hung_engine_returns_at_once_and_stops_its_thread() {
        let (tx, mut rx) = unbounded_channel();
        let h = spawn(crate::engine::temp_pack("hang", "while true do end"), tx);
        std::thread::sleep(Duration::from_millis(100)); // inside init.lua's loop
        assert_eq!(h.reports().borrow().state, LogicState::Loading);
        drop_quickly(h);
        // The stop flag ends the loop, so the thread ends and drops its outgoing sender.
        let deadline = Instant::now() + WAIT;
        while rx.try_recv() != Err(TryRecvError::Disconnected) {
            assert!(Instant::now() < deadline, "the worker never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_panicking_worker_reports_failed() {
        let (tx, _rx) = unbounded_channel();
        let h = spawn_with(minipack(), tx, |_| panic!("setup boom"));
        let r = wait_report(&h, |r| r.state != LogicState::Loading);
        match r.state {
            LogicState::Failed(e) => assert!(e.contains("setup boom"), "{e}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_failing_location_mapping_reports_failed() {
        let (tx, _rx) = unbounded_channel();
        let h = spawn_with(minipack(), tx, |e| {
            e.lua()
                .load(r#"LOCATION_MAPPING = setmetatable({}, {__pairs = function() error("boom") end})"#)
                .exec()
                .unwrap()
        });
        let r = wait_report(&h, |r| r.state != LogicState::Loading);
        match r.state {
            LogicState::Failed(e) => assert!(e.contains("LOCATION_MAPPING"), "{e}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_error_on_every_item_keeps_the_first_distinct_messages_and_counts_all() {
        let (tx, _rx) = unbounded_channel();
        let h = spawn_with(minipack(), tx, |e| {
            e.lua()
                .load(r#"Archipelago:AddItemHandler("bad", function(i) error("item " .. i) end)"#)
                .exec()
                .unwrap()
        });
        h.send(session(1));
        for i in 0..1000 {
            h.send(item(i));
        }
        // init.lua reports 2 errors of its own.
        let r = wait_report(&h, |r| r.error_total == 1002);
        assert_eq!(r.errors.len(), crate::lua::MAX_ERRORS);
        assert!(r.errors[2].contains("item 0"), "{:?}", r.errors[2]);
    }

    /// A connection: `Session`, `Clear`, then `items` items.
    fn connect(h: &EngineHandle, epoch: u64, items: i64) {
        h.send(session(epoch));
        h.send(Msg::Event(HandlerEvent::Clear(Value::Null)));
        for i in 0..items {
            h.send(item(i));
        }
    }

    fn wait_seen(h: &EngineHandle, want: Seen) {
        wait_report(h, |r| r.seen == want);
    }

    #[test]
    fn seen_follows_the_connection_and_its_items() {
        let (go, wait) = mpsc::channel();
        let (h, mut rx) = handle(wait);
        go.send(()).unwrap();
        let seen = |epoch, items| Seen {
            epoch,
            items,
            waiting: 0,
        };
        connect(&h, 1, 3);
        wait_seen(&h, seen(1, 3));

        // Not before `Clear`: a report in between still shows the old connection's logic. (The
        // ping's own key is asked for on connection 2, and never answered.)
        h.send(session(2));
        ping(&h, &mut rx);
        assert_eq!(h.reports().borrow().seen.epoch, 1);

        connect(&h, 3, 2);
        wait_seen(&h, seen(3, 2));
        h.send(item(2));
        wait_seen(&h, seen(3, 3));
    }

    /// `Clear` asks for `a` (twice) and `b` in one `Get`, then for `a` again; the answer to `b`
    /// asks for `c`; `Retrieved("lost")` makes the next frame handler ask for `d`.
    const ASK_HANDLERS: &str = r#"
        LOCATION_MAPPING = { [1] = "@Overworld/Cave/Chest" }
        Archipelago:AddClearHandler("ask", function()
            Archipelago:Get({ "a", "b", "a" })
            Archipelago:Get({ "a" })
            Archipelago:SetNotify({ "n" })
        end)
        Archipelago:AddRetrievedHandler("ask", function(key)
            if key == "b" then Archipelago:Get({ "c" }) end
            if key == "lost" then LOST = true end
        end)
        ScriptHost:AddOnFrameHandler("ask", function()
            if LOST then Archipelago:Get({ "d" }) end
            LOST = false
        end)"#;

    #[test]
    fn waiting_counts_the_keys_the_pack_asked_for_until_each_get_is_answered() {
        let (tx, _rx) = unbounded_channel();
        let h = spawn_with(minipack(), tx, |e| {
            e.lua().load(ASK_HANDLERS).exec().unwrap()
        });
        // What `waiting` is after `keys` are answered: the item marks the report to read.
        let answer = |keys: &[&str]| {
            for key in keys {
                h.send(retrieved(key, Value::Null));
            }
            let items = h.reports().borrow().seen.items + 1;
            h.send(item(0));
            wait_report(&h, |r| r.seen.items == items).seen.waiting
        };
        connect(&h, 1, 0);
        let first = wait_report(&h, |r| r.seen.epoch == 1);
        assert_eq!(first.seen.waiting, 2, "a and b, in Clear's own report");
        assert_eq!(answer(&["_read_hints_0_1"]), 2, "not the pack's");
        assert_eq!(answer(&["a"]), 2, "a was asked for by a second Get");
        assert_eq!(answer(&["b"]), 2, "a, and c from b's handler");
        assert_eq!(answer(&["a"]), 1);
        assert_eq!(answer(&["c"]), 0);
        assert_eq!(answer(&["a", "b"]), 1, "c only: never below 0");
        assert_eq!(answer(&["lost"]), 2, "c, and d from the frame handler");

        connect(&h, 2, 0);
        let second = wait_report(&h, |r| r.seen.epoch == 2);
        assert_eq!(second.seen.waiting, 2, "c and d went with connection 1");
        assert_eq!(answer(&["a", "a", "b"]), 1);
    }

    /// The Emerald `mid` recording fed through a handle (as `run_slot` will: `Session` before
    /// `Clear`, then every event) gives the levels `dump::replay` gives.
    #[test]
    #[ignore = "needs AMETHYST_EMERALD_PACK"]
    fn emerald_mid_through_a_handle_matches_dump_replay() {
        let dir = PathBuf::from(
            std::env::var_os("AMETHYST_EMERALD_PACK").expect("set AMETHYST_EMERALD_PACK"),
        );
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/emerald");
        let frames = std::fs::read_to_string(fixtures.join("mid.jsonl")).unwrap();
        let dp = std::fs::read_to_string(fixtures.join("datapackage.json")).unwrap();
        let cache = std::env::temp_dir().join(format!("amethyst-logic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);

        let reference = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
        crate::dump::replay(&reference, &frames, &dp, &cache).unwrap();
        reference.settle();
        let want = location_levels(&reference).unwrap();
        assert!(!want.is_empty());

        let (tx, mut rx) = unbounded_channel();
        let h = spawn_with(Pack::open(&dir).unwrap(), tx, |e| {
            e.lua()
                .load(
                    r#"Archipelago:AddRetrievedHandler("amethyst test", function(key)
                        if key == "amethyst_test_done" then Archipelago:Get({ "done" }) end
                    end)"#,
                )
                .exec()
                .unwrap();
        });
        let games: BTreeMap<String, GameData> = serde_json::from_str(&dp).unwrap();
        let mut session = Session::new("", "", "", &cache);
        for (game, data) in &games {
            session.preload_datapackage(game, data);
        }
        for line in frames.lines().filter(|l| !l.trim().is_empty()) {
            session
                .handle_frame(line, |s, ev| {
                    if let (HandlerEvent::Clear(_), Some(info)) = (ev, SessionInfo::of(s)) {
                        h.send(Msg::Session { epoch: 1, info });
                    }
                    h.send(Msg::Event(ev.clone()));
                })
                .unwrap();
        }
        let _ = std::fs::remove_dir_all(&cache);
        // The marker is answered in the last pass, after that pass's report.
        h.send(retrieved("amethyst_test_done", Value::Null));
        let deadline = Instant::now() + WAIT;
        loop {
            match rx.try_recv() {
                Ok((_, ClientMessage::Get(Get { keys }))) if keys == ["done"] => break,
                Ok(_) => {}
                Err(TryRecvError::Empty) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("no marker answer: {e:?}"),
            }
        }
        let got = h.reports().borrow().clone();
        assert_eq!(got.state, LogicState::Ready);
        assert_eq!(*got.location_levels, want);
    }
}
