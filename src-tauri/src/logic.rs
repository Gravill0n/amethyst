//! One pack engine per full slot, each on its own OS thread (mlua has no `send`, so a
//! [`PackEngine`] can't live in a tokio task).
//!
//! The worker blocks for a message, drains the queue, then settles and evaluates once, unless
//! `Tracker.BulkUpdate` is on. A release of 500 items is one evaluation.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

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

#[derive(Debug, Clone, PartialEq)]
pub struct LogicReport {
    pub state: LogicState,
    /// AP location id → best level among its `LOCATION_MAPPING` sections (ids whose codes
    /// resolve no section are left out).
    pub location_levels: Arc<BTreeMap<i64, AccessibilityLevel>>,
    pub errors: Vec<String>,
}

impl LogicReport {
    fn state(state: LogicState) -> LogicReport {
        LogicReport {
            state,
            location_levels: Arc::default(),
            errors: Vec::new(),
        }
    }
}

/// A packet the pack queued (`Get`/`SetNotify`), with the epoch of the session it was
/// queued under (0 before any [`Msg::Session`]).
pub type Outgoing = (u64, ClientMessage);

/// The worker thread. Dropping it stops and joins the thread.
pub struct EngineHandle {
    tx: Sender<Msg>,
    reports: watch::Receiver<LogicReport>,
    thread: Option<JoinHandle<()>>,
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

impl Drop for EngineHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts a thread that loads `pack` and runs it; the pack's packets go to `outgoing`.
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
    let thread = std::thread::Builder::new()
        .name(format!("pack {}", pack.manifest.package_uid))
        .spawn(move || match PackEngine::load(pack) {
            Ok(engine) => {
                setup(&engine);
                run(&engine, &rx, &outgoing, &report_tx);
            }
            Err(e) => {
                report_tx.send_replace(LogicReport::state(LogicState::Failed(e.to_string())));
            }
        })
        .expect("spawning a pack engine thread");
    EngineHandle {
        tx,
        reports,
        thread: Some(thread),
    }
}

fn run(
    engine: &PackEngine,
    rx: &Receiver<Msg>,
    outgoing: &UnboundedSender<Outgoing>,
    reports: &watch::Sender<LogicReport>,
) {
    let mut epoch = 0;
    // A message, then the rest of the queue: one evaluation per batch. The first pass (right
    // after the load) has no message.
    let mut first = None;
    loop {
        for msg in first.take().into_iter().chain(rx.try_iter()) {
            match msg {
                Msg::Session { epoch: e, info } => {
                    // What the old connection's handlers queued keeps the old epoch.
                    flush(engine, epoch, outgoing);
                    epoch = e;
                    engine.set_session(info);
                }
                Msg::Event(ev) => engine.dispatch(&ev),
                Msg::Stop => return,
            }
        }
        // PackEngine::settle evaluates even under BulkUpdate.
        if !engine.bulk_update() {
            engine.settle();
            reports.send_replace(report(engine));
        }
        flush(engine, epoch, outgoing);
        match rx.recv() {
            Ok(msg) => first = Some(msg),
            Err(_) => return,
        }
    }
}

fn flush(engine: &PackEngine, epoch: u64, outgoing: &UnboundedSender<Outgoing>) {
    for m in engine.take_outgoing() {
        let _ = outgoing.send((epoch, m));
    }
}

fn report(engine: &PackEngine) -> LogicReport {
    let errors = engine.errors();
    match location_levels(engine) {
        Ok(levels) if levels.is_empty() => LogicReport {
            errors,
            ..LogicReport::state(LogicState::NoPack)
        },
        Ok(levels) => LogicReport {
            state: LogicState::Ready,
            location_levels: Arc::new(levels),
            errors,
        },
        Err(e) => LogicReport {
            errors,
            ..LogicReport::state(LogicState::Failed(format!("reading LOCATION_MAPPING: {e}")))
        },
    }
}

/// Each `LOCATION_MAPPING` id's best section level, as of the last evaluation.
pub fn location_levels(engine: &PackEngine) -> mlua::Result<BTreeMap<i64, AccessibilityLevel>> {
    let mapping = engine.location_mapping()?.unwrap_or_default();
    Ok(mapping
        .into_iter()
        .filter_map(|(id, codes)| {
            let best = codes
                .iter()
                .filter_map(|c| engine.section_for_code(c))
                .map(|s| s.level)
                .max_by_key(|&l| l as i64)?;
            Some((id, best))
        })
        .collect())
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
    fn handles_have_independent_globals_and_drop_joins_the_thread() {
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
        done.recv_timeout(WAIT).expect("drop joins the worker");
        assert_eq!(rx_a.try_recv(), Err(TryRecvError::Disconnected));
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
