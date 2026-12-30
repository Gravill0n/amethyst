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

use tokio::sync::{mpsc::UnboundedSender, watch};

use crate::ap::protocol::ClientMessage;
use crate::ap::session::HandlerEvent;
use crate::engine::PackEngine;
use crate::lua::archipelago::SessionInfo;
use crate::lua::tracker;
use crate::pack::Pack;
use crate::pack::items::{Action, ItemPin};
use crate::pack::rules::AccessibilityLevel;
use crate::packui::{self, PackState, PackUi, UiCache};
use crate::slots::Overrides;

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
    /// A manual click on the item a layout code finds; a JSON item's new state is pinned.
    ClickItem {
        code: String,
        action: Action,
    },
    /// A manual click on section `index` of location ID `loc`: `clear` clears a chest, else
    /// un-clears one. What it changes is pinned.
    ClickSection {
        loc: String,
        index: usize,
        clear: bool,
    },
    /// "Reset to AP data": drops the pins and rebuilds the Lua state from the AP messages
    /// since the last [`Msg::Session`]. Packets the replay queues are never sent.
    ResetOverrides,
    Stop,
}

/// Where a slot's overrides are saved after each change.
pub type SaveOverrides = Box<dyn Fn(&Overrides) + Send>;

/// A slot's pack, with its saved overrides.
pub struct SlotPack {
    pub pack: Pack,
    pub overrides: Overrides,
    pub save: SaveOverrides,
}

/// No overrides, and changes are not saved.
impl From<Pack> for SlotPack {
    fn from(pack: Pack) -> Self {
        SlotPack {
            pack,
            overrides: Overrides::default(),
            save: Box::new(|_| {}),
        }
    }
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
    /// How many clicks and resets were handled since the start, those without effect included.
    pub manual: u64,
    /// The pins applied.
    pub overrides: Arc<Overrides>,
}

/// Levels by AP location id.
pub type Levels = BTreeMap<i64, AccessibilityLevel>;

#[derive(Debug, Clone, PartialEq)]
pub struct LogicReport {
    pub state: LogicState,
    /// AP location id → best level among its `LOCATION_MAPPING` sections (ids whose codes
    /// resolve no section are left out).
    pub location_levels: Arc<Levels>,
    /// See [`Self::rule_level`]: of the locations at `Cleared` only, since it is the level above
    /// for the others.
    pub cleared_rule_levels: Arc<Levels>,
    /// The first [`crate::lua::MAX_ERRORS`] distinct pack errors.
    pub errors: Arc<[String]>,
    /// How many pack errors were reported in all, repeats included.
    pub error_total: usize,
    /// What the Tracker tab shows, as of the last evaluation (none before it).
    pub ui: Option<Arc<PackUi>>,
    pub pack_state: Option<Arc<PackState>>,
    pub seen: Seen,
}

impl LogicReport {
    fn state(state: LogicState) -> LogicReport {
        LogicReport {
            state,
            location_levels: Arc::default(),
            cleared_rule_levels: Arc::default(),
            errors: Arc::default(),
            error_total: 0,
            ui: None,
            pack_state: None,
            seen: Seen::default(),
        }
    }

    /// The best level the access rules give location `id`'s sections, checked or not: never
    /// `Cleared`. None where `location_levels` has none.
    pub fn rule_level(&self, id: i64) -> Option<AccessibilityLevel> {
        let levels = [&self.cleared_rule_levels, &self.location_levels];
        levels.iter().find_map(|l| l.get(&id)).copied()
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

    /// A sender for clicks and resets (sends fail once the worker has ended).
    pub fn commands(&self) -> Sender<Msg> {
        self.tx.clone()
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

/// Starts a thread that loads the slot's pack and runs it, its pins on top of AP data; the
/// pack's packets go to `outgoing`.
pub fn spawn(slot: impl Into<SlotPack>, outgoing: UnboundedSender<Outgoing>) -> EngineHandle {
    spawn_with(slot, outgoing, |_| {})
}

/// [`spawn`], running `setup` on the engine right after each load (tests).
pub(crate) fn spawn_with(
    slot: impl Into<SlotPack>,
    outgoing: UnboundedSender<Outgoing>,
    setup: impl Fn(&PackEngine) + Send + 'static,
) -> EngineHandle {
    let slot = slot.into();
    let pack = slot.pack.clone();
    let smooth = pack.smooth();
    let disabled_filter = pack.disabled_filter();
    let (tx, rx) = mpsc::channel();
    let (report_tx, reports) = watch::channel(LogicReport::state(LogicState::Loading));
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name(format!("pack {}", pack.manifest.package_uid))
        .spawn(move || {
            // A panic (a bug, or one a pack provoked) must not leave a stale report.
            let ran = catch_unwind(AssertUnwindSafe(|| {
                let load = || {
                    let engine = PackEngine::load_stoppable(slot.pack.clone(), flag.clone())?;
                    setup(&engine);
                    Ok(engine)
                };
                match load() {
                    Ok(engine) => {
                        let mut w = Worker {
                            engine,
                            overrides: slot.overrides,
                            save: slot.save,
                            missing: BTreeSet::new(),
                            ui: UiCache::new(smooth, disabled_filter),
                            seen: Seen::default(),
                            asked: BTreeMap::new(),
                        };
                        w.run(&load, &rx, &outgoing, &report_tx);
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
    overrides: Overrides,
    save: SaveOverrides,
    /// Pinned codes and section IDs the pack doesn't have, logged once.
    missing: BTreeSet<String>,
    ui: UiCache,
    /// The next report's; `waiting` and `overrides` are set as it goes out.
    seen: Seen,
    /// The keys the pack asked the current connection for, each with how many of its `Get`s are
    /// not answered yet.
    asked: BTreeMap<String, usize>,
}

impl Worker {
    fn run(
        &mut self,
        load: &dyn Fn() -> mlua::Result<PackEngine>,
        rx: &Receiver<Msg>,
        outgoing: &UnboundedSender<Outgoing>,
        reports: &watch::Sender<LogicReport>,
    ) {
        let mut epoch = 0;
        // What a reset replays: the current connection's session and AP events.
        let mut session = None;
        let mut log = Vec::new();
        // The hints before a reset: its replay's watches call `Tracker:UiHint` again, which
        // must not move the user's view.
        let mut kept_hints = None;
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
                        self.engine.set_session(info.clone());
                        session = Some(info);
                        log.clear();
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
                        log.push(ev);
                    }
                    Msg::ClickItem { code, action } => {
                        self.seen.manual += 1;
                        if let Some((key, pin)) = self.engine.click_item(&code, action) {
                            self.pin_item(key, pin);
                            (self.save)(&self.overrides);
                        }
                    }
                    Msg::ClickSection { loc, index, clear } => {
                        self.seen.manual += 1;
                        let click = self.engine.click_section(&loc, index, clear);
                        if !click.items.is_empty() || click.section.is_some() {
                            for (key, pin) in click.items {
                                self.pin_item(key, pin);
                            }
                            self.overrides.sections.extend(click.section);
                            (self.save)(&self.overrides);
                        }
                    }
                    Msg::ResetOverrides => {
                        self.seen.manual += 1;
                        self.flush(epoch, outgoing);
                        self.overrides = Overrides::default();
                        (self.save)(&self.overrides);
                        self.missing.clear();
                        self.ui.clear();
                        kept_hints.get_or_insert_with(|| tracker::hints(self.engine.lua()));
                        self.engine = match load() {
                            Ok(engine) => engine,
                            Err(e) => {
                                reports.send_replace(LogicReport::state(LogicState::Failed(
                                    e.to_string(),
                                )));
                                return;
                            }
                        };
                        if let Some(info) = &session {
                            self.engine.set_session(info.clone());
                        }
                        for ev in &log {
                            self.engine.dispatch(ev);
                        }
                        // Sent once already, on this connection.
                        self.engine.take_outgoing();
                    }
                    Msg::Stop => return,
                }
            }
            self.apply_pins();
            // PackEngine::settle evaluates even under BulkUpdate.
            let bulk = self.engine.bulk_update();
            if !bulk {
                self.engine.settle();
            }
            if let Some(hints) = kept_hints.take() {
                tracker::set_hints(self.engine.lua(), hints);
            }
            let report = (!bulk).then(|| self.report());
            // Counted before the report goes out, sent after it.
            let packets = self.take_outgoing();
            if let Some(mut report) = report {
                self.seen.waiting = self.asked.len();
                if *self.seen.overrides != self.overrides {
                    self.seen.overrides = Arc::new(self.overrides.clone());
                }
                report.seen = self.seen.clone();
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

    /// Pins `key`, dropping the pins it would fight (other codes of that item, a linked
    /// composite or part), so the latest click stands.
    fn pin_item(&mut self, key: String, pin: ItemPin) {
        let engine = &self.engine;
        (self.overrides.items).retain(|k, _| !engine.pins_overlap(k, &key));
        self.overrides.items.insert(key, pin);
    }

    /// Re-applies every pin through the setters Lua uses, so watches fire. Pins the pack
    /// doesn't have are kept (a pack update may bring them back).
    fn apply_pins(&mut self) {
        for (code, pin) in &self.overrides.items {
            if self.engine.apply_item_pin(code, *pin).is_none() && self.missing.insert(code.clone())
            {
                eprintln!("manual override: the pack has no item {code:?} (kept)");
            }
        }
        for (id, cleared) in &self.overrides.sections {
            if self.engine.apply_section_pin(id, *cleared).is_none()
                && self.missing.insert(format!("@{id}"))
            {
                eprintln!("manual override: the pack has no section {id:?} (kept)");
            }
        }
    }
}

impl Worker {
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

    fn report(&mut self) -> LogicReport {
        let ui = self.ui.get(&self.engine);
        let pack_state = packui::build_state(&self.engine, &ui, &self.overrides);
        LogicReport {
            ui: Some(ui),
            pack_state: Some(Arc::new(pack_state)),
            ..report(&self.engine)
        }
    }
}

fn report(engine: &PackEngine) -> LogicReport {
    let (state, (levels, cleared_rules)) = match location_levels(engine) {
        Ok(levels) if levels.0.is_empty() => (LogicState::NoPack, levels),
        Ok(levels) => (LogicState::Ready, levels),
        Err(e) => (
            LogicState::Failed(format!("reading LOCATION_MAPPING: {e}")),
            Default::default(),
        ),
    };
    LogicReport {
        state,
        location_levels: Arc::new(levels),
        cleared_rule_levels: Arc::new(cleared_rules),
        errors: engine.errors().into(),
        error_total: engine.error_count(),
        ui: None,
        pack_state: None,
        seen: Seen::default(),
    }
}

/// Each `LOCATION_MAPPING` id's best section level, as of the last evaluation, and the best rule
/// level of those at `Cleared` (see [`LogicReport`]).
pub fn location_levels(engine: &PackEngine) -> mlua::Result<(Levels, Levels)> {
    let (mut levels, mut cleared_rules) = (Levels::new(), Levels::new());
    for (id, codes) in engine.location_mapping()?.unwrap_or_default() {
        let sections = codes.iter().filter_map(|c| engine.section_for_code(c));
        let best = sections
            .map(|s| (s.level, s.reach))
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)));
        let Some((level, reach)) = best else { continue };
        levels.insert(id, level);
        if level == AccessibilityLevel::Cleared {
            cleared_rules.insert(id, reach);
        }
    }
    Ok((levels, cleared_rules))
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

    /// A location checked for you (`collect`) can still be out of reach.
    #[test]
    fn a_checked_location_keeps_the_level_its_rules_give() {
        use AccessibilityLevel::{Cleared, None as Out, Normal};
        let engine = PackEngine::load(minipack()).unwrap();
        let run = |lua: &str| {
            engine.lua().load(lua).exec().unwrap();
            engine.settle();
            report(&engine)
        };
        // Str and Arr need `sword`, Pot nothing. 3 is half checked; 4 has no section.
        let r = run(r#"
            LOCATION_MAPPING = {
                [1] = "@Forms/Str/S",
                [2] = "@Forms/Arr/S",
                [3] = { "@Forms/Str/S", "@Map/Hut/Pot" },
                [4] = "@Nowhere/Chest",
            }
            Tracker:FindObjectForCode("sword").Active = false
            Tracker:FindObjectForCode("@Forms/Str/S").AvailableChestCount = 0"#);
        let levels = [(1, Cleared), (2, Out), (3, Cleared)];
        assert_eq!(*r.location_levels, levels.into());
        let rules = |r: &LogicReport| [1, 2, 3, 4].map(|id| r.rule_level(id));
        assert_eq!(rules(&r), [Some(Out), Some(Out), Some(Normal), None]);
        assert_eq!(
            r.cleared_rule_levels.keys().collect::<Vec<_>>(),
            [&1, &3],
            "only where it differs"
        );

        let r = run(r#"Tracker:FindObjectForCode("sword").Active = true"#);
        let levels = [(1, Cleared), (2, Normal), (3, Cleared)];
        assert_eq!(*r.location_levels, levels.into());
        let normal = Some(Normal);
        assert_eq!(rules(&r), [normal, normal, normal, None]);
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

    /// Pin test handlers: `Clear` resets `sword` and the cave chest, each item sets `sword`
    /// and queues `Get {"item"}`, `Retrieved("probe")` makes the next settle (after the pins)
    /// queue `Get {"probe:<sword.Active> <chest available>"}`.
    const PIN_HANDLERS: &str = r#"
        LOCATION_MAPPING = { [1] = { "@Overworld/Cave/Chest" } }
        Archipelago:AddClearHandler("pins", function()
            Tracker:FindObjectForCode("sword").Active = false
            Tracker:FindObjectForCode("@Overworld/Cave/Chest").AvailableChestCount = 3
        end)
        Archipelago:AddItemHandler("pins", function()
            Tracker:FindObjectForCode("sword").Active = true
            Archipelago:Get({ "item" })
        end)
        Archipelago:AddRetrievedHandler("pins", function(key)
            if key == "probe" then PROBE = true end
        end)
        ScriptHost:AddOnFrameHandler("pins", function()
            if not PROBE then return end
            PROBE = false
            local sword = Tracker:FindObjectForCode("sword").Active
            local chest = Tracker:FindObjectForCode("@Overworld/Cave/Chest").AvailableChestCount
            Archipelago:Get({ "probe:" .. tostring(sword) .. " " .. chest })
        end)"#;

    type Saved = Arc<std::sync::Mutex<Overrides>>;

    /// A minipack handle with [`PIN_HANDLERS`] and `overrides`; saves land in the returned cell.
    fn pin_handle(overrides: Overrides) -> (EngineHandle, UnboundedReceiver<Outgoing>, Saved) {
        let saved = Saved::default();
        let cell = saved.clone();
        let slot = SlotPack {
            pack: minipack(),
            overrides,
            save: Box::new(move |o| *cell.lock().unwrap() = o.clone()),
        };
        let (tx, rx) = unbounded_channel();
        let h = spawn_with(slot, tx, |e| e.lua().load(PIN_HANDLERS).exec().unwrap());
        (h, rx, saved)
    }

    /// Sends a probe; returns the other packets that came before its answer, and the answer.
    fn probe(h: &EngineHandle, rx: &mut UnboundedReceiver<Outgoing>) -> (Vec<String>, String) {
        h.send(retrieved("probe", Value::Null));
        let mut before = Vec::new();
        let deadline = Instant::now() + WAIT;
        loop {
            match rx.try_recv() {
                Ok((_, ClientMessage::Get(Get { keys }))) => match keys[0].strip_prefix("probe:") {
                    Some(answer) => return (before, answer.to_owned()),
                    None => before.push(keys.join(",")),
                },
                Ok(other) => panic!("unexpected {other:?}"),
                Err(TryRecvError::Empty) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("no probe answer: {e:?}"),
            }
        }
    }

    /// A connection: `Session`, `Clear`, then `items` items.
    fn connect(h: &EngineHandle, epoch: u64, items: i64) {
        h.send(session(epoch));
        h.send(Msg::Event(HandlerEvent::Clear(Value::Null)));
        for i in 0..items {
            h.send(item(i));
        }
    }

    fn cave() -> String {
        "Overworld/Cave".into()
    }

    fn sword_off_one_chest() -> Overrides {
        Overrides {
            items: [(
                "sword".to_owned(),
                crate::pack::items::ItemPin {
                    active: false,
                    stage: 0,
                    count: 0,
                },
            )]
            .into(),
            sections: [("Overworld/Cave/Chest".to_owned(), 1)].into(),
        }
    }

    #[test]
    fn a_click_survives_ap_items_a_reconnect_and_a_fresh_engine() {
        let (h, mut rx, saved) = pin_handle(Overrides::default());
        connect(&h, 1, 1);
        assert_eq!(probe(&h, &mut rx).1, "true 3", "AP data alone");

        let clicks = h.commands();
        clicks
            .send(Msg::ClickItem {
                code: "sword".into(),
                action: Action::Secondary,
            })
            .unwrap();
        clicks
            .send(Msg::ClickSection {
                loc: cave(),
                index: 0,
                clear: true,
            })
            .unwrap();
        assert_eq!(probe(&h, &mut rx).1, "false 2");
        assert_eq!(*saved.lock().unwrap(), sword_off_one_chest(), "saved");

        h.send(item(1));
        assert_eq!(probe(&h, &mut rx).1, "false 2", "a later AP item");
        connect(&h, 2, 3);
        assert_eq!(probe(&h, &mut rx).1, "false 2", "a reconnect");

        let (fresh, mut rx, _) = pin_handle(saved.lock().unwrap().clone());
        connect(&fresh, 1, 2);
        assert_eq!(probe(&fresh, &mut rx).1, "false 2", "a fresh engine");
    }

    #[test]
    fn reports_carry_the_pack_snapshot_and_its_overrides() {
        let (h, mut rx, _) = pin_handle(Overrides::default());
        connect(&h, 1, 0);
        probe(&h, &mut rx);
        let before = h.reports().borrow().clone();
        let (ui, state) = (before.ui.unwrap(), before.pack_state.unwrap());
        assert_eq!(state.ui_rev, ui.rev);
        assert!(!state.items["sword"].overridden);

        h.send(Msg::ClickItem {
            code: "sword".into(),
            action: Action::Primary,
        });
        let after = wait_report(&h, |r| r.pack_state.as_ref().unwrap().overrides == 1);
        let got = after.pack_state.unwrap();
        assert!(got.items["sword"].overridden);
        assert!(got.rev > state.rev);
        // The click swapped the layouts (the `sword` watch): a new PackUi.
        assert!(after.ui.unwrap().rev > ui.rev);

        probe(&h, &mut rx);
        let same = h.reports().borrow().clone();
        assert!(same.pack_state.unwrap().rev > got.rev);
        assert_eq!(
            same.ui.unwrap().rev,
            got.ui_rev,
            "no registry change, same PackUi"
        );
    }

    #[test]
    fn reset_equals_a_fresh_engine_on_the_same_log_and_sends_nothing() {
        let (h, mut rx, saved) = pin_handle(sword_off_one_chest());
        *saved.lock().unwrap() = sword_off_one_chest();
        connect(&h, 1, 1); // an older connection, not replayed
        connect(&h, 2, 2);
        let (sent, pinned) = probe(&h, &mut rx);
        assert_eq!((sent.len(), pinned.as_str()), (3, "false 2"));

        h.send(Msg::ResetOverrides);
        let (sent, reset) = probe(&h, &mut rx);
        assert_eq!(sent, Vec::<String>::new(), "the replay sends nothing");
        assert_eq!(*saved.lock().unwrap(), Overrides::default());

        let (fresh, mut fresh_rx, _) = pin_handle(Overrides::default());
        connect(&fresh, 2, 2);
        assert_eq!(reset, probe(&fresh, &mut fresh_rx).1);
        assert_eq!(reset, "true 3");
        assert_eq!(
            h.reports().borrow().location_levels,
            fresh.reports().borrow().location_levels
        );

        // Still the same connection: new AP data goes on as before.
        h.send(item(2));
        assert_eq!(probe(&h, &mut rx).0, ["item"]);
    }

    fn wait_seen(h: &EngineHandle, want: Seen) {
        wait_report(h, |r| r.seen == want);
    }

    #[test]
    fn seen_follows_the_connection_its_items_and_each_manual_change() {
        let (go, wait) = mpsc::channel();
        let (h, mut rx) = handle(wait);
        // The first load, and the reset's.
        go.send(()).unwrap();
        go.send(()).unwrap();
        let seen = |epoch, items, manual| Seen {
            epoch,
            items,
            waiting: 0,
            manual,
            overrides: Arc::default(),
        };
        let pins = || h.reports().borrow().seen.overrides.clone();
        connect(&h, 1, 3);
        wait_seen(&h, seen(1, 3, 0));

        // Not before `Clear`: a report in between still shows the old connection's logic. (The
        // ping's own key is asked for on connection 2, and never answered.)
        h.send(session(2));
        ping(&h, &mut rx);
        assert_eq!(h.reports().borrow().seen.epoch, 1);

        connect(&h, 3, 2);
        wait_seen(&h, seen(3, 2, 0));
        click(&h, "sword", Action::Secondary);
        wait_report(&h, |r| r.seen.manual == 1);
        let sword = pins();
        assert_eq!((sword.items.len(), sword.sections.len()), (1, 0));
        click(&h, "no such item", Action::Primary);
        let overrides = sword.clone();
        wait_seen(
            &h,
            Seen {
                overrides,
                ..seen(3, 2, 2)
            },
        );
        h.send(Msg::ClickSection {
            loc: cave(),
            index: 0,
            clear: true,
        });
        wait_report(&h, |r| r.seen.manual == 3);
        assert_eq!((&pins().items, pins().sections.len()), (&sword.items, 1));
        h.send(Msg::ResetOverrides);
        wait_seen(&h, seen(3, 2, 4));
        h.send(item(2));
        wait_seen(&h, seen(3, 3, 4));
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
        // The replay asks for a, b and c again, but sends nothing.
        h.send(Msg::ResetOverrides);
        let reset = wait_report(&h, |r| r.seen.manual == 1);
        assert_eq!(reset.seen.waiting, 1);
        assert_eq!(answer(&["c"]), 0);
    }

    /// Loads `types.json` (the `grab` composite); `Retrieved("probe")` makes the next settle
    /// (after the pins) queue
    /// `Get {"probe:<shield.Active> <l_grab.Active> <shield watches> <grab watches>"}`.
    const LINK_HANDLERS: &str = r#"
        Tracker:AddItems("items/types.json")
        SW, GW = 0, 0
        ScriptHost:AddWatchForCode("w", "*", function(codes)
            if codes:sub(1, 6) == "shield" then SW = SW + 1 end
            if codes:sub(1, 4) == "grab" then GW = GW + 1 end
        end)
        Archipelago:AddRetrievedHandler("link", function(key)
            if key == "probe" then PROBE = true end
        end)
        ScriptHost:AddOnFrameHandler("link", function()
            if not PROBE then return end
            PROBE = false
            local function on(c) return tostring(Tracker:FindObjectForCode(c).Active) end
            Archipelago:Get({ "probe:" .. on("shield") .. " " .. on("l_grab") .. " " .. SW .. " " .. GW })
        end)"#;

    fn link_handle() -> (EngineHandle, UnboundedReceiver<Outgoing>, Saved) {
        let saved = Saved::default();
        let cell = saved.clone();
        let slot = SlotPack {
            pack: minipack(),
            overrides: Overrides::default(),
            save: Box::new(move |o| *cell.lock().unwrap() = o.clone()),
        };
        let (tx, rx) = unbounded_channel();
        let h = spawn_with(slot, tx, |e| e.lua().load(LINK_HANDLERS).exec().unwrap());
        (h, rx, saved)
    }

    fn click(h: &EngineHandle, code: &str, action: Action) {
        h.send(Msg::ClickItem {
            code: code.into(),
            action,
        });
    }

    /// `shield` and `Mirror_Shield` find one item: the latest click wins every batch after.
    #[test]
    fn two_codes_of_one_item_keep_one_pin() {
        let (h, mut rx, saved) = link_handle();
        connect(&h, 1, 0);
        assert_eq!(probe(&h, &mut rx).1, "true false 0 0");
        click(&h, "shield", Action::Secondary); // off
        click(&h, "Mirror_Shield", Action::Primary); // on again
        assert_eq!(probe(&h, &mut rx).1, "true false 2 0", "the latest click");
        assert_eq!(
            probe(&h, &mut rx).1,
            "true false 2 0",
            "re-applied, no watch"
        );
        let keys: Vec<String> = saved.lock().unwrap().items.keys().cloned().collect();
        assert_eq!(keys, ["shield"]);
    }

    /// A composite click replaces the pin of a part it moved, and the other way round.
    #[test]
    fn a_composite_and_its_parts_keep_the_latest_pin() {
        let (h, mut rx, saved) = link_handle();
        connect(&h, 1, 0);
        click(&h, "l_grab", Action::Primary); // left on: stage 3
        click(&h, "grab", Action::Primary); // left bit off: stage 2
        assert_eq!(probe(&h, &mut rx).1, "true false 0 2");
        assert_eq!(probe(&h, &mut rx).1, "true false 0 2", "re-applied");
        let keys: Vec<String> = saved.lock().unwrap().items.keys().cloned().collect();
        assert_eq!(keys, ["grab"]);

        click(&h, "l_grab", Action::Primary); // left on again
        assert_eq!(probe(&h, &mut rx).1, "true true 0 3");
        assert_eq!(probe(&h, &mut rx).1, "true true 0 3", "re-applied");
        let keys: Vec<String> = saved.lock().unwrap().items.keys().cloned().collect();
        assert_eq!(keys, ["l_grab"]);
    }

    /// A reset's replay fires the pack's watches again; their `UiHint`s must not move the view.
    #[test]
    fn reset_exposes_no_new_ui_hints() {
        let (tx, mut rx) = unbounded_channel();
        let h = spawn_with(minipack(), tx, |e| {
            e.lua().load(PIN_HANDLERS).exec().unwrap();
            e.lua()
                .load(
                    r#"Tracker:UiHint("ActivateTab", "Load")
                    ScriptHost:AddWatchForCode("hint", "sword", function()
                        Tracker:UiHint("ActivateTab", "Cave")
                    end)"#,
                )
                .exec()
                .unwrap();
        });
        connect(&h, 1, 1);
        probe(&h, &mut rx);
        let hints = |h: &EngineHandle| {
            h.reports()
                .borrow()
                .pack_state
                .clone()
                .unwrap()
                .hints
                .clone()
        };
        let before = hints(&h);
        let values: Vec<_> = before.iter().map(|x| x.value.as_str()).collect();
        assert_eq!(values, ["Load", "Cave"], "the first load's hints");

        h.send(Msg::ResetOverrides);
        probe(&h, &mut rx);
        assert_eq!(hints(&h), before);
    }

    #[test]
    fn a_pinned_option_item_fires_watches_and_missing_pins_are_kept() {
        let engine = PackEngine::load(minipack()).unwrap();
        let rev = crate::lua::tracker::ui_rev(engine.lua());
        let mut pins = sword_off_one_chest();
        pins.items.get_mut("sword").unwrap().active = true;
        pins.sections.insert("Nowhere/Chest".into(), 1);
        let mut w = Worker {
            engine,
            overrides: pins.clone(),
            save: Box::new(|_| panic!("applying pins saves nothing")),
            missing: BTreeSet::new(),
            ui: UiCache::new(minipack().smooth(), "grey".into()),
            seen: Seen::default(),
            asked: BTreeMap::new(),
        };
        w.apply_pins();
        let lua = w.engine.lua();
        assert!(crate::lua::tracker::ui_rev(lua) > rev);
        assert_eq!(
            crate::lua::tracker::layouts(lua)["tracker_default"]["type"],
            "tabbed"
        );
        w.apply_pins();
        assert_eq!(w.missing, BTreeSet::from(["@Nowhere/Chest".to_owned()]));
        assert_eq!(w.overrides, pins, "kept");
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
        let (want, _) = location_levels(&reference).unwrap();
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
