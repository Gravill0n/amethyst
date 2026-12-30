//! The helper process: one per room, started through the installed Archipelago, which computes the
//! logic of all your slots with their apworlds (see `helper/__init__.py`).
//!
//! One task owns the process and speaks JSON lines with it. It asks one thing at a time, since the
//! helper answers in order anyway, and newer states of a slot replace each other while they wait. A
//! slot is loaded once, then only updated until its [`SlotInfo`] changes.
//!
//! What the helper says is not trusted: lines have a limit, and one that isn't an answer to the
//! current question is ignored.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::watch;

use crate::ap::protocol::NetworkItem;

/// The longest answer read, in bytes. A `loaded` with 3,000 checks, each in a region of its own with
/// a 60-character name, takes 0.25 MB, or 1.1 MB when JSON has to escape the names.
const MAX_LINE: usize = 4 << 20;
/// The longest [`Report::Failed`] detail, in characters: the helper's own limit.
const MAX_DETAIL: usize = 1000;

/// What a slot's world is built from. When it changes, the slot is loaded again.
#[derive(Debug, PartialEq, Eq)]
pub struct SlotInfo {
    pub game: String,
    pub number: i64,
    pub team: i64,
    // ponytail: serde_json reads an integer over 64 bits as a float; keep the raw JSON if a world
    // ever sends one.
    pub slot_data: Value,
    /// The slot's own folder, where the helper keeps the YAML it uses.
    pub yaml_dir: PathBuf,
}

/// A slot as one connection sees it. Cheap to clone.
#[derive(Debug, Clone)]
pub struct State {
    /// Kept for the whole connection, so that comparing it is free.
    pub info: Arc<SlotInfo>,
    /// The connection's number, given back in [`Report::Ready`].
    pub epoch: u64,
    /// Every item received on this connection.
    pub items: Arc<Vec<NetworkItem>>,
    /// All of the slot's locations, checked ones too.
    pub locations: Arc<BTreeSet<i64>>,
}

/// A slot's logic, as last known.
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    Loading,
    Ready {
        /// The [`State::epoch`] and the number of items this was computed from.
        epoch: u64,
        items: usize,
        /// Among [`State::locations`], checked ones too; whatever else the helper may have added is
        /// for the reader to drop.
        in_logic: Arc<BTreeSet<i64>>,
        goal: bool,
        world: Arc<World>,
    },
    Failed {
        why: Why,
        detail: Option<String>,
    },
}

/// A loaded slot's world, and all that its logic depends on besides the slot's state.
#[derive(Debug, Clone, PartialEq)]
pub struct World {
    pub archipelago: String,
    /// Universal Tracker's version. None when it is missing: then no slot loads.
    pub tracker: Option<String>,
    /// The apworld's version.
    pub version: String,
    /// Of the YAML the world was built from, if it needs one.
    pub yaml_digest: Option<String>,
    /// Whether the world takes its options from slot data. If not, they come from the YAML.
    pub restores_options: bool,
    /// Location ID → its region's name.
    pub regions: BTreeMap<i64, Arc<str>>,
}

/// Why a slot has no logic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    NoApworld,
    /// No YAML for the slot, or several (detail `several`).
    NeedsYaml,
    /// The detail is `wrong_name`, `wrong_game`, `unreadable`, `too_large` or `several`.
    BadYaml,
    /// The world's author opted out.
    Disabled,
    Generator,
    Crash,
}

/// A room's helper. It ends once this and every [`SlotHandle`] are dropped.
pub struct Helper {
    tx: UnboundedSender<Msg>,
}

/// One slot's side of the [`Helper`].
pub struct SlotHandle {
    name: String,
    tx: UnboundedSender<Msg>,
    reports: watch::Receiver<Report>,
}

enum Msg {
    Slot(String, watch::Sender<Report>),
    State(String, State),
}

impl Helper {
    /// `command` starts the process, with pipes on stdin and stdout (see
    /// [`crate::archipelago::command`]). It is first called when a slot has a state.
    pub fn new(command: impl Fn() -> Command + Send + 'static) -> Helper {
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(command, rx));
        Helper { tx }
    }

    /// Adds the slot `name`. Once per slot.
    pub fn slot(&self, name: &str) -> SlotHandle {
        let (reports_tx, reports) = watch::channel(Report::Loading);
        let _ = self.tx.send(Msg::Slot(name.into(), reports_tx));
        SlotHandle {
            name: name.into(),
            tx: self.tx.clone(),
            reports,
        }
    }
}

impl SlotHandle {
    /// Asks for the logic of `state`, instead of any earlier one still waiting.
    pub fn send(&self, state: State) {
        let _ = self.tx.send(Msg::State(self.name.clone(), state));
    }

    /// The latest report; `Loading` until the first answer, and while the slot is loaded again.
    pub fn reports(&self) -> watch::Receiver<Report> {
        self.reports.clone()
    }
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request<'a> {
    Load {
        slot: &'a str,
        game: &'a str,
        number: i64,
        name: &'a str,
        team: i64,
        slot_data: &'a Value,
        yaml_dir: &'a Path,
    },
    Update {
        slot: &'a str,
        rev: Rev,
        items: Vec<(i64, i64, i64, i64)>,
        locations: &'a BTreeSet<i64>,
    },
}

/// A state's epoch and number of items.
type Rev = (u64, usize);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Answer {
    Hello {
        versions: Versions,
    },
    Loaded {
        slot: String,
        world_version: String,
        regions: BTreeMap<String, Vec<i64>>,
        yaml_digest: Option<String>,
        restores_options: bool,
    },
    Logic {
        slot: String,
        rev: Rev,
        in_logic: BTreeSet<i64>,
        goal: bool,
    },
    Failed {
        slot: String,
        why: Why,
        detail: Option<String>,
    },
}

#[derive(Deserialize)]
struct Versions {
    archipelago: String,
    tracker: Option<String>,
}

struct Slot {
    reports: watch::Sender<Report>,
    /// The newest one.
    state: Option<State>,
    /// What it was last loaded with, whether that worked or not.
    info: Option<Arc<SlotInfo>>,
    /// None unless it is loaded.
    world: Option<Arc<World>>,
}

/// What to ask next, and what the answers mean.
#[derive(Default)]
struct Slots {
    /// None until the helper has said hello.
    versions: Option<Versions>,
    slots: BTreeMap<String, Slot>,
    /// Slots with something to ask, each once, the longest waiting first.
    waiting: VecDeque<String>,
    /// The slot whose answer is awaited, and the rev of its update (None for a load).
    asked: Option<(String, Option<Rev>)>,
}

impl Slots {
    fn take(&mut self, msg: Msg) {
        match msg {
            Msg::Slot(name, reports) => {
                let slot = Slot {
                    reports,
                    state: None,
                    info: None,
                    world: None,
                };
                self.slots.insert(name, slot);
            }
            Msg::State(name, state) => {
                if let Some(slot) = self.slots.get_mut(&name) {
                    slot.state = Some(state);
                    self.wait(name);
                }
            }
        }
    }

    fn wait(&mut self, name: String) {
        if !self.waiting.contains(&name) {
            self.waiting.push_back(name);
        }
    }

    /// The next line to send. None while an answer is awaited.
    fn next(&mut self) -> Option<Vec<u8>> {
        if self.versions.is_none() || self.asked.is_some() {
            return None;
        }
        while let Some(name) = self.waiting.pop_front() {
            let Some(slot) = self.slots.get_mut(&name) else {
                continue;
            };
            let Some(state) = &slot.state else { continue };
            let load = slot.info.as_ref() != Some(&state.info);
            slot.info = Some(state.info.clone());
            let (rev, request) = if load {
                slot.world = None;
                slot.reports.send_replace(Report::Loading);
                let info = &state.info;
                let load = Request::Load {
                    slot: &name,
                    game: &info.game,
                    number: info.number,
                    name: &name,
                    team: info.team,
                    slot_data: &info.slot_data,
                    yaml_dir: &info.yaml_dir,
                };
                (None, load)
            } else if slot.world.is_some() {
                let rev = (state.epoch, state.items.len());
                let update = Request::Update {
                    slot: &name,
                    rev,
                    items: (state.items.iter())
                        .map(|i| (i.item, i.location, i.player, i.flags))
                        .collect(),
                    locations: &state.locations,
                };
                (Some(rev), update)
            } else {
                // Its load failed, and would again.
                continue;
            };
            match serde_json::to_vec(&request) {
                Ok(mut line) => {
                    line.push(b'\n');
                    self.asked = Some((name, rev));
                    return Some(line);
                }
                // Only a `yaml_dir` that isn't UTF-8.
                Err(e) => {
                    slot.reports.send_replace(Report::Failed {
                        why: Why::Crash,
                        detail: Some(e.to_string()),
                    });
                }
            }
        }
        None
    }

    /// Takes in an answer, unless it is not to what was asked.
    fn answer(&mut self, answer: Answer) {
        let asked = (self.asked.as_ref()).map(|(name, rev)| (name.as_str(), *rev));
        match answer {
            Answer::Hello { versions } => {
                self.versions.get_or_insert(versions);
                return;
            }
            Answer::Loaded {
                slot: name,
                world_version,
                regions,
                yaml_digest,
                restores_options,
            } if asked == Some((&name, None)) => {
                if let (Some(slot), Some(versions)) = (self.slots.get_mut(&name), &self.versions) {
                    let regions = regions.into_iter().flat_map(|(region, ids)| {
                        let region: Arc<str> = region.into();
                        ids.into_iter().map(move |id| (id, region.clone()))
                    });
                    slot.world = Some(Arc::new(World {
                        archipelago: versions.archipelago.clone(),
                        tracker: versions.tracker.clone(),
                        version: world_version,
                        yaml_digest,
                        restores_options,
                        regions: regions.collect(),
                    }));
                }
                self.wait(name);
            }
            Answer::Logic {
                slot: name,
                rev,
                in_logic,
                goal,
            } if asked == Some((&name, Some(rev))) => {
                if let Some(slot) = self.slots.get(&name)
                    && let Some(world) = &slot.world
                {
                    slot.reports.send_replace(Report::Ready {
                        epoch: rev.0,
                        items: rev.1,
                        in_logic: Arc::new(in_logic),
                        goal,
                        world: world.clone(),
                    });
                }
            }
            Answer::Failed {
                slot: name,
                why,
                detail,
            } if asked.is_some_and(|(slot, _)| slot == name) => {
                if let Some(slot) = self.slots.get(&name) {
                    let detail = detail.map(|d| d.chars().take(MAX_DETAIL).collect());
                    slot.reports.send_replace(Report::Failed { why, detail });
                }
            }
            _ => return,
        }
        self.asked = None;
    }
}

/// Ends when every handle is dropped, which closes the helper's stdin, or with the process.
async fn run(command: impl Fn() -> Command, mut msgs: UnboundedReceiver<Msg>) {
    let mut slots = Slots::default();
    // No process before a slot has connected.
    while slots.waiting.is_empty() {
        let Some(msg) = msgs.recv().await else { return };
        slots.take(msg);
    }
    let mut command = tokio::process::Command::from(command());
    // It may quote the user's YAMLs.
    command.stderr(Stdio::null());
    let Ok(mut process) = command.spawn() else {
        return;
    };
    let mut stdin = process.stdin.take().expect("the command pipes stdin");
    let mut lines = Lines::new(process.stdout.take().expect("the command pipes stdout"));
    let mut out = VecDeque::new();
    loop {
        // Only the newest state of a slot is worth asking about.
        while let Ok(msg) = msgs.try_recv() {
            slots.take(msg);
        }
        if out.is_empty()
            && let Some(line) = slots.next()
        {
            out = line.into();
        }
        // Reads while it writes, so that neither side can block the other.
        tokio::select! {
            msg = msgs.recv() => match msg {
                Some(msg) => slots.take(msg),
                None => return,
            },
            line = lines.next() => match line {
                Ok(Some(line)) => {
                    // Archipelago logs on stdout too.
                    if let Ok(answer) = serde_json::from_slice(&line) {
                        slots.answer(answer);
                    }
                }
                Ok(None) | Err(_) => return,
            },
            sent = stdin.write_buf(&mut out), if !out.is_empty() => {
                if sent.is_err() {
                    return;
                }
            }
        }
    }
}

/// Reads lines of at most [`MAX_LINE`] bytes. A longer one is skipped without being kept.
struct Lines<R> {
    from: BufReader<R>,
    line: Vec<u8>,
    too_long: bool,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    fn new(from: R) -> Lines<R> {
        Lines {
            from: BufReader::new(from),
            line: Vec::new(),
            too_long: false,
        }
    }

    /// The next line, without its newline; None at the end, where a line without one is dropped.
    /// Cancel safe: what is read of a line stays in `self`.
    async fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            let read = self.from.fill_buf().await?;
            if read.is_empty() {
                return Ok(None);
            }
            let end = read.iter().position(|b| *b == b'\n');
            let part = &read[..end.unwrap_or(read.len())];
            if self.too_long || self.line.len() + part.len() > MAX_LINE {
                self.too_long = true;
                self.line = Vec::new();
            } else {
                self.line.extend_from_slice(part);
            }
            let used = part.len() + usize::from(end.is_some());
            self.from.consume(used);
            if end.is_some() {
                let line = std::mem::take(&mut self.line);
                if !std::mem::take(&mut self.too_long) {
                    return Ok(Some(line));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    /// A helper on the fake one in `tests/`, which logs what it is asked.
    struct Fake {
        helper: Helper,
        log: PathBuf,
        starts: Arc<AtomicUsize>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.log);
        }
    }

    fn fake(test: &str) -> Fake {
        let log =
            std::env::temp_dir().join(format!("amethyst-helper-{}-{test}", std::process::id()));
        let _ = fs::remove_file(&log);
        let starts = Arc::new(AtomicUsize::new(0));
        let (path, count) = (log.clone(), starts.clone());
        let helper = Helper::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            let mut command = Command::new("python3");
            command
                .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_helper.py"))
                .arg(&path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            command
        });
        Fake {
            helper,
            log,
            starts,
        }
    }

    impl Fake {
        /// What it was asked, for `slot`.
        fn asked(&self, slot: &str) -> Vec<Value> {
            (fs::read_to_string(&self.log).unwrap().lines())
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|m| m["slot"] == slot)
                .collect()
        }

        fn ops(&self, slot: &str) -> Vec<String> {
            (self.asked(slot).iter())
                .map(|m| m["op"].as_str().unwrap().to_owned())
                .collect()
        }
    }

    fn info(game: &str, slot_data: Value) -> Arc<SlotInfo> {
        Arc::new(SlotInfo {
            game: game.into(),
            number: 2,
            team: 0,
            slot_data,
            yaml_dir: "/yamls/slot".into(),
        })
    }

    /// Locations are 1 to 3; each item is its own number.
    fn state(info: &Arc<SlotInfo>, epoch: u64, items: i64) -> State {
        let item = |item| NetworkItem {
            item,
            location: 10,
            player: 1,
            flags: 4,
        };
        State {
            info: info.clone(),
            epoch,
            items: Arc::new((1..=items).map(item).collect()),
            locations: Arc::new([1, 2, 3].into()),
        }
    }

    async fn wait_for(slot: &SlotHandle, ok: impl FnMut(&Report) -> bool) -> Report {
        let mut reports = slot.reports();
        let report = tokio::time::timeout(Duration::from_secs(10), reports.wait_for(ok)).await;
        report.expect("timed out").expect("helper ended").clone()
    }

    /// The report on `epoch` with `items`: its locations in logic and its goal.
    async fn logic(slot: &SlotHandle, epoch: u64, items: usize) -> (Vec<i64>, bool) {
        let rev = |r: &Report| matches!(r, Report::Ready { epoch: e, items: i, .. } if (*e, *i) == (epoch, items));
        let Report::Ready { in_logic, goal, .. } = wait_for(slot, rev).await else {
            unreachable!()
        };
        (in_logic.iter().copied().collect(), goal)
    }

    #[tokio::test]
    async fn slots_get_their_own_answers() {
        let fake = fake("own");
        let [alice, bob, carol] = ["Alice", "Bob", "Carol"].map(|name| fake.helper.slot(name));
        tokio::task::yield_now().await;
        assert_eq!(fake.starts.load(Ordering::Relaxed), 0, "nobody connected");

        alice.send(state(&info("Plain", json!({"b": 1, "a": 2})), 1, 1));
        bob.send(state(&info("No World", json!(null)), 1, 1));
        carol.send(state(&info("Plain", json!({})), 7, 3));
        assert_eq!(logic(&alice, 1, 1).await, (vec![1], false));
        assert_eq!(logic(&carol, 7, 3).await, (vec![1, 2, 3], true));
        let failed = Report::Failed {
            why: Why::NoApworld,
            detail: None,
        };
        assert_eq!(wait_for(&bob, |r| *r != Report::Loading).await, failed);
        assert_eq!(fake.starts.load(Ordering::Relaxed), 1, "one for all");

        let Report::Ready { world, .. } = alice.reports().borrow().clone() else {
            unreachable!()
        };
        let expected = World {
            archipelago: "0.6.8".into(),
            tracker: Some("0.3.9".into()),
            version: "1.2.3".into(),
            yaml_digest: None,
            restores_options: true,
            regions: [(1, "Cave".into()), (2, "Cave".into()), (3, "Town".into())].into(),
        };
        assert_eq!(*world, expected);
        // What the real helper reads.
        let load = json!({
            "op": "load", "slot": "Alice", "game": "Plain", "number": 2, "name": "Alice", "team": 0,
            "slot_data": {"b": 1, "a": 2}, "yaml_dir": "/yamls/slot",
        });
        let update = json!({
            "op": "update", "slot": "Alice", "rev": [1, 1], "items": [[1, 10, 1, 4]],
            "locations": [1, 2, 3],
        });
        assert_eq!(fake.asked("Alice"), [load, update]);
    }

    #[tokio::test]
    async fn quick_states_replace_each_other() {
        let fake = fake("quick");
        let slot = fake.helper.slot("Alice");
        let info = info("Plain", json!({}));
        slot.send(state(&info, 1, 0));
        logic(&slot, 1, 0).await;
        for items in 1..=500 {
            slot.send(state(&info, 1, items));
            // The first one goes out alone.
            if items == 1 {
                tokio::task::yield_now().await;
            }
        }
        logic(&slot, 1, 500).await;
        let asked = fake.asked("Alice");
        // The load, no item, one item, then all.
        assert!(asked.len() <= 4, "{} requests", asked.len());
        assert_eq!(asked.last().unwrap()["rev"], json!([1, 500]));
    }

    #[tokio::test]
    async fn wrong_answers_are_ignored() {
        let fake = fake("noisy");
        let slot = fake.helper.slot("Alice");
        let info = info("Noisy", json!({}));
        for items in 1..=2 {
            slot.send(state(&info, 1, items));
            let expected = (1..=items).collect();
            assert_eq!(logic(&slot, 1, items as usize).await, (expected, false));
        }
    }

    #[tokio::test]
    async fn a_slot_loads_again_only_when_its_world_changes() {
        let fake = fake("reconnect");
        let slot = fake.helper.slot("Alice");
        slot.send(state(&info("Plain", json!({"seed": 1})), 1, 1));
        logic(&slot, 1, 1).await;
        slot.send(state(&info("Plain", json!({"seed": 1})), 2, 1));
        logic(&slot, 2, 1).await;
        assert_eq!(fake.ops("Alice"), ["load", "update", "update"]);
        slot.send(state(&info("Plain", json!({"seed": 2})), 3, 1));
        logic(&slot, 3, 1).await;
        assert_eq!(fake.ops("Alice")[3..], ["load", "update"]);
    }

    #[tokio::test]
    async fn a_failed_update_keeps_the_slot_loaded_and_a_failed_load_is_not_repeated() {
        let fake = fake("failed");
        let [alice, bob] = ["Alice", "Bob"].map(|name| fake.helper.slot(name));
        let (fails_once, no_world) = (info("Fails Once", json!({})), info("No World", json!({})));
        let failed = |r: &Report| matches!(r, Report::Failed { .. });
        alice.send(state(&fails_once, 1, 1));
        bob.send(state(&no_world, 1, 1));
        let crash = Report::Failed {
            why: Why::Crash,
            detail: Some("Traceback".into()),
        };
        assert_eq!(wait_for(&alice, failed).await, crash);
        wait_for(&bob, failed).await;
        bob.send(state(&no_world, 1, 2));
        alice.send(state(&fails_once, 1, 2));
        assert_eq!(logic(&alice, 1, 2).await, (vec![1, 2], false));
        assert_eq!(fake.ops("Alice"), ["load", "update", "update"]);
        assert_eq!(fake.ops("Bob"), ["load"]);
    }

    #[tokio::test]
    async fn a_line_over_the_limit_is_skipped_without_being_kept() {
        let mut text = b"first\n".to_vec();
        text.extend(vec![b'x'; MAX_LINE]);
        text.push(b'\n');
        text.extend(vec![b'y'; MAX_LINE + 1]);
        text.extend(b"\n\nlast\n");
        text.extend(vec![b'z'; MAX_LINE + 1]);
        let mut lines = Lines::new(&text[..]);
        assert_eq!(lines.next().await.unwrap().unwrap(), b"first");
        assert_eq!(lines.next().await.unwrap().unwrap().len(), MAX_LINE);
        assert_eq!(lines.next().await.unwrap().unwrap(), b"");
        assert_eq!(lines.next().await.unwrap().unwrap(), b"last");
        assert_eq!(lines.next().await.unwrap(), None);
        assert_eq!(lines.line.capacity(), 0, "the start of a line without end");
    }
}
