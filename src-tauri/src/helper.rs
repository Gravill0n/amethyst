//! The helper process: one per room, started through the installed Archipelago, which computes the
//! logic of all your slots with their apworlds (see `helper/__init__.py`).
//!
//! One task owns the process and speaks JSON lines with it. It asks one thing at a time, since the
//! helper answers in order anyway, and newer states of a slot replace each other while they wait. A
//! slot is loaded once, then only updated until its [`SlotInfo`] changes.
//!
//! A process that dies or doesn't answer is replaced, and what its slots had loaded is loaded again. The
//! slot it was working on is left out if that was its fault, so that it can't stop the others.
//!
//! What the helper says is not trusted: lines have a limit, and one that isn't an answer to the
//! current question is ignored.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::{oneshot, watch};
use tokio::time::{Instant, sleep_until, timeout};

use crate::ap::protocol::NetworkItem;

/// The longest answer read, in bytes. A `loaded` with 3,000 checks, each in a region of its own with
/// a 60-character name, takes 0.25 MB, or 1.1 MB when JSON has to escape the names.
const MAX_LINE: usize = 4 << 20;
/// The longest [`Report::Failed`] detail, in characters: the helper's own limit.
const MAX_DETAIL: usize = 1000;
/// How many times in [`Limits::window`] a process is replaced before the logic stops, not counting the
/// slots that were left out for it.
const MAX_RESTARTS: usize = 3;

/// How long the process may take, shorter in tests.
#[derive(Clone, Copy)]
struct Limits {
    /// To say hello. Reading the AppImage from a cold disk is slow.
    start: Duration,
    /// To read a question and answer it.
    answer: Duration,
    /// To end after its stdin is closed. The helper itself gives up after 2 s.
    close: Duration,
    /// How long a restart counts.
    window: Duration,
}

const LIMITS: Limits = Limits {
    start: Duration::from_secs(90),
    answer: Duration::from_secs(30),
    close: Duration::from_secs(4),
    window: Duration::from_secs(5 * 60),
};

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
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Report {
    #[default]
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

impl Report {
    /// Whether it was `Failed`, and is now `Loading`.
    fn load_if_failed(&mut self) -> bool {
        let failed = matches!(self, Report::Failed { .. });
        if failed {
            *self = Report::Loading;
        }
        failed
    }
}

/// A loaded slot's world, and all that its logic depends on besides the slot's state.
#[derive(Debug, Clone, PartialEq)]
pub struct World {
    pub archipelago: String,
    /// Universal Tracker's version. None when it is missing: then no slot loads.
    pub tracker: Option<String>,
    /// The apworld's version and its file's digest, as in `1.2.0+0123456789ab`. Without the digest for a
    /// world that isn't one file.
    pub version: String,
    /// Of the YAML the world was built from, if it needs one.
    pub yaml_digest: Option<String>,
    /// Whether the world takes its options from slot data. If not, they come from the YAML.
    pub restores_options: bool,
    /// Location ID → its region's name.
    pub regions: BTreeMap<i64, Arc<str>>,
}

/// Why a slot has no logic. The page gets it as it is (`LogicWhy` in ipc.ts); the helper can only say
/// the ones it finds itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    NoApworld,
    /// No YAML for the slot, or several (detail `several`).
    NeedsYaml,
    /// The detail is `wrong_name`, `wrong_game`, `unreadable`, `too_large`, `several` or `not_saved`.
    BadYaml,
    /// The world's author opted out.
    Disabled,
    Generator,
    /// The helper failed on this slot, with a detail, or died twice while it worked on it.
    Crash,
    /// No answer in time. [`Helper::retry`] or another YAML ends it; only the former ends the next two.
    /// The helper can't say any of the three.
    #[serde(skip_deserializing)]
    Timeout,
    /// The helper had to be restarted too often.
    #[serde(skip_deserializing)]
    Stopped,
    /// The launcher doesn't run, or ended or did nothing before our helper started. The detail is the
    /// system's error, or the end of the launcher's stderr.
    #[serde(skip_deserializing)]
    NoStart,
    /// No Archipelago was found. Like the next two, it is known before any start.
    #[serde(skip_deserializing)]
    NoArchipelago,
    /// The user hasn't set Archipelago up, or our helper there is missing or outdated.
    #[serde(skip_deserializing)]
    NotSetUp,
    /// Universal Tracker isn't installed.
    #[serde(skip_deserializing)]
    NoTracker,
}

/// Why a picked YAML isn't used. Serialised as `{"kind": "Refused", "detail": "wrong_name"}` or
/// `{"kind": "NotRunning"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum YamlError {
    /// The helper's code, see [`Why::BadYaml`]. The slot keeps its YAML and its logic.
    Refused(String),
    /// The slot, its room or the helper is gone, or was before the file was read.
    NotRunning,
}

/// What comes of a picked YAML. Closed without an answer: [`YamlError::NotRunning`].
pub type YamlAnswer = oneshot::Receiver<Result<(), YamlError>>;

/// A room's helper. It ends once this and every [`SlotHandle`] are dropped.
pub struct Helper {
    tx: UnboundedSender<Msg>,
    /// Each slot's first report.
    first: Report,
}

/// One slot's side of the [`Helper`].
pub struct SlotHandle {
    name: String,
    tx: UnboundedSender<Msg>,
    newest: Newest,
    reports: watch::Receiver<Report>,
}

/// A slot's newest state, until the actor takes it. Not in the queue: states can come faster than they
/// are read, and each may hold a long list of its own.
type Newest = Arc<Mutex<Option<State>>>;

enum Msg {
    Slot(String, watch::Sender<Report>, Newest),
    /// The slot's [`Newest`] was empty and no longer is.
    State(String),
    Yaml(String, Pick),
    Retry,
}

/// A YAML the user picked for a slot.
struct Pick {
    file: String,
    answer: oneshot::Sender<Result<(), YamlError>>,
    /// Whether the load that was asked is this one's.
    asked: bool,
}

impl Helper {
    /// `command` starts the process, with pipes on stdin and stdout (see
    /// [`crate::archipelago::command`]), or says why it can't be: then no slot has logic until
    /// [`Helper::retry`]. It is called here, so that every slot says so before it connects, then at
    /// each start. The first start is when a slot has a state. Call this inside a tokio runtime.
    pub fn new(command: impl Fn() -> Result<Command, Why> + Send + 'static) -> Helper {
        Helper::with_limits(command, LIMITS)
    }

    fn with_limits(
        command: impl Fn() -> Result<Command, Why> + Send + 'static,
        limits: Limits,
    ) -> Helper {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut slots = Slots::default();
        if let Err(why) = command() {
            slots.stop(why, None);
        }
        let first = slots.stopped.clone().unwrap_or_default();
        tokio::spawn(run(command, rx, limits, slots));
        Helper { tx, first }
    }

    /// Starts a new process, in place of any running one, and loads every slot again, whatever stopped
    /// it before. Slots with logic keep their report meanwhile.
    pub fn retry(&self) {
        let _ = self.tx.send(Msg::Retry);
    }

    /// Loads the slot `name` with the YAML `file`, from now on its own. The other slots and the process
    /// stay. Answers once the file is taken or refused; what logic it gives is in the slot's reports.
    pub fn choose_yaml(&self, name: &str, file: String) -> YamlAnswer {
        let (answer, answered) = oneshot::channel();
        let pick = Pick {
            file,
            answer,
            asked: false,
        };
        let _ = self.tx.send(Msg::Yaml(name.into(), pick));
        answered
    }

    /// Adds the slot `name`. Once per slot.
    pub fn slot(&self, name: &str) -> SlotHandle {
        let (reports_tx, reports) = watch::channel(self.first.clone());
        let newest = Newest::default();
        let _ = (self.tx).send(Msg::Slot(name.into(), reports_tx, newest.clone()));
        SlotHandle {
            name: name.into(),
            tx: self.tx.clone(),
            newest,
            reports,
        }
    }
}

impl SlotHandle {
    /// Asks for the logic of `state`, instead of any earlier one still waiting.
    pub fn send(&self, state: State) {
        if self.newest.lock().unwrap().replace(state).is_none() {
            let _ = self.tx.send(Msg::State(self.name.clone()));
        }
    }

    /// The latest report. The first one is `Loading`, or `Failed` if the helper is known not to run.
    /// It is `Loading` again while the slot gets another world.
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
        #[serde(skip_serializing_if = "Option::is_none")]
        yaml: Option<&'a str>,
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
    newest: Newest,
    /// The last one taken from `newest`.
    state: Option<State>,
    /// What it was last loaded with, whether that worked or not.
    info: Option<Arc<SlotInfo>>,
    /// None unless it is loaded.
    world: Option<Arc<World>>,
    /// Whether to load it again though its [`SlotInfo`] is the same.
    again: bool,
    /// Kept until the helper says what it does with it, also through a restart.
    pick: Option<Pick>,
    /// Whether the process died on it, and it has had no answer since.
    killed: bool,
    /// Never asked about until [`Helper::retry`] or another YAML.
    blocked: bool,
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
    /// Every slot's report since the logic stopped.
    stopped: Option<Report>,
    /// Whether a new process was asked for.
    retry: bool,
}

impl Slots {
    fn take(&mut self, msg: Msg) {
        match msg {
            Msg::Slot(name, reports, newest) => {
                if let Some(stopped) = &self.stopped {
                    reports.send_replace(stopped.clone());
                }
                let slot = Slot {
                    reports,
                    newest,
                    state: None,
                    info: None,
                    world: None,
                    again: false,
                    pick: None,
                    killed: false,
                    blocked: self.stopped.is_some(),
                };
                self.slots.insert(name, slot);
            }
            Msg::State(name) => {
                if let Some(slot) = self.slots.get_mut(&name) {
                    // Always there: only this takes it.
                    slot.state = slot.newest.lock().unwrap().take();
                    self.wait(name);
                }
            }
            // Dropped, so answered, when nothing can come of it.
            Msg::Yaml(name, pick) => {
                if self.stopped.is_none()
                    && let Some(slot) = self.slots.get_mut(&name)
                    && slot.state.is_some()
                    && slot.pick.is_none()
                {
                    slot.pick = Some(pick);
                    slot.killed = false;
                    slot.blocked = false;
                    self.wait(name);
                }
            }
            Msg::Retry => {
                self.retry = true;
                self.stopped = None;
                for slot in self.slots.values_mut() {
                    slot.again = true;
                    slot.killed = false;
                    slot.blocked = false;
                    slot.reports.send_if_modified(Report::load_if_failed);
                }
                self.wait_all();
            }
        }
    }

    fn wait(&mut self, name: String) {
        if !self.slots[&name].blocked && !self.waiting.contains(&name) {
            self.waiting.push_back(name);
        }
    }

    fn wait_all(&mut self) {
        let waiting = (self.slots.iter())
            .filter(|(_, slot)| slot.state.is_some() && !slot.blocked)
            .map(|(name, _)| name.clone());
        self.waiting = waiting.collect();
    }

    /// The process is gone, `stuck` or dead, and with it all that was loaded. Gives the slot it was
    /// working on, and whether that one is left out from now on.
    fn lost(&mut self, stuck: bool) -> Option<(String, bool)> {
        self.versions = None;
        for slot in self.slots.values_mut() {
            slot.again |= slot.world.is_some();
        }
        let mut lost = None;
        if let Some((name, _)) = self.asked.take()
            && let Some(slot) = self.slots.get_mut(&name)
        {
            slot.again = true;
            if stuck || slot.killed {
                slot.blocked = true;
                slot.pick = None;
                slot.reports.send_replace(Report::Failed {
                    why: if stuck { Why::Timeout } else { Why::Crash },
                    detail: None,
                });
            }
            slot.killed = true;
            lost = Some((name, slot.blocked));
        }
        self.wait_all();
        lost
    }

    /// No logic for any slot until [`Helper::retry`].
    fn stop(&mut self, why: Why, detail: Option<String>) {
        let stopped = Report::Failed { why, detail };
        for slot in self.slots.values_mut() {
            slot.blocked = true;
            slot.pick = None;
            slot.reports.send_replace(stopped.clone());
        }
        self.stopped = Some(stopped);
        self.waiting.clear();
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
            let changed = slot.info.as_ref() != Some(&state.info);
            slot.info = Some(state.info.clone());
            if changed {
                slot.reports.send_replace(Report::Loading);
            }
            let again = std::mem::take(&mut slot.again) || changed;
            let (rev, request) = if again || slot.pick.is_some() {
                // A refused pick must know what there was.
                if again {
                    slot.world = None;
                }
                let yaml = slot.pick.as_mut().map(|pick| {
                    pick.asked = true;
                    pick.file.as_str()
                });
                let info = &state.info;
                let load = Request::Load {
                    slot: &name,
                    game: &info.game,
                    number: info.number,
                    name: &name,
                    team: info.team,
                    slot_data: &info.slot_data,
                    yaml_dir: &info.yaml_dir,
                    yaml,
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
                    slot.pick = None;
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
                    if let Some(pick) = slot.pick.take_if(|pick| pick.asked) {
                        let _ = pick.answer.send(Ok(()));
                        slot.reports.send_if_modified(Report::load_if_failed);
                    }
                }
                self.wait(name);
            }
            Answer::Logic {
                slot: name,
                rev,
                in_logic,
                goal,
            } if asked == Some((&name, Some(rev))) => {
                if let Some(slot) = self.slots.get_mut(&name)
                    && let Some(world) = &slot.world
                {
                    slot.killed = false;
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
                if let Some(slot) = self.slots.get_mut(&name) {
                    slot.killed = false;
                    let detail = detail.map(|d| d.chars().take(MAX_DETAIL).collect());
                    match slot.pick.take_if(|pick| pick.asked) {
                        Some(pick) if why == Why::BadYaml => {
                            let refused = YamlError::Refused(detail.unwrap_or_default());
                            let _ = pick.answer.send(Err(refused));
                            // The helper dropped what it had. It still has the slot's own YAML.
                            let failed = matches!(*slot.reports.borrow(), Report::Failed { .. });
                            if slot.world.take().is_some() || !failed {
                                slot.again = true;
                                self.wait(name);
                            }
                        }
                        pick => {
                            if let Some(pick) = pick {
                                let _ = pick.answer.send(Ok(()));
                                slot.world = None;
                            }
                            slot.reports.send_replace(Report::Failed { why, detail });
                        }
                    }
                }
            }
            _ => return,
        }
        self.asked = None;
    }
}

/// Ends when every handle is dropped, and the process with it.
async fn run(
    command: impl Fn() -> Result<Command, Why>,
    mut msgs: UnboundedReceiver<Msg>,
    limits: Limits,
    mut slots: Slots,
) {
    // With the slot each one was for, if any.
    let mut restarts: Vec<(Instant, Option<String>)> = Vec::new();
    loop {
        while slots.waiting.is_empty() && !slots.retry {
            let Some(msg) = msgs.recv().await else { return };
            slots.take(msg);
        }
        if std::mem::take(&mut slots.retry) {
            restarts.clear();
        }
        let command = match command() {
            Ok(command) => command,
            Err(why) => {
                slots.stop(why, None);
                continue;
            }
        };
        // No process before a slot has something to ask.
        if slots.waiting.is_empty() {
            continue;
        }
        let mut process = match Process::start(command) {
            Ok(process) => process,
            Err(e) => {
                slots.stop(Why::NoStart, Some(e.to_string()));
                continue;
            }
        };
        let end = process.serve(&mut slots, &mut msgs, limits).await;
        match end {
            End::Dropped => {
                // Whoever waits for these answers doesn't wait for the process too.
                slots.slots.values_mut().for_each(|slot| slot.pick = None);
                return process.close(limits.close).await;
            }
            End::Retry => {
                process.close(limits.close).await;
                slots.versions = None;
                slots.asked = None;
            }
            // It would most likely end like this each time, so only the user starts it again.
            End::Stuck | End::Died if slots.versions.is_none() => {
                slots.stop(Why::NoStart, process.last_words(limits.close).await);
            }
            End::Stuck | End::Died => {
                drop(process);
                let lost = slots.lost(end == End::Stuck);
                let now = Instant::now();
                restarts.retain(|(at, _)| now - *at < limits.window);
                match lost {
                    // The cause is gone, so none of its restarts counts. That happens once per slot,
                    // until the user acts.
                    Some((name, true)) => restarts.retain(|(_, slot)| slot.as_ref() != Some(&name)),
                    _ if restarts.len() == MAX_RESTARTS => slots.stop(Why::Stopped, None),
                    lost => restarts.push((now, lost.map(|(name, _)| name))),
                }
            }
        }
    }
}

/// The ID of each living helper: of its process group, or on Windows of its process. None once
/// Amethyst exits: no helper starts any more.
static LIVING: Mutex<Option<BTreeSet<u32>>> = Mutex::new(Some(BTreeSet::new()));

/// Kills every helper of this program, before it returns, and lets no other start. For Amethyst's exit,
/// which doesn't wait for the tasks that own them: a helper ends with its stdin, but not while a
/// world's native code keeps Python busy, nor before our own file runs in it.
pub fn kill_all() {
    for id in LIVING.lock().unwrap().take().into_iter().flatten() {
        kill(id);
    }
}

/// `id` as in [`LIVING`].
fn kill(id: u32) {
    #[cfg(unix)]
    if let Some(group) = rustix::process::Pid::from_raw(id.cast_signed()) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &id.to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Why a process is no longer served.
#[derive(PartialEq, Eq)]
enum End {
    /// Every handle is.
    Dropped,
    Retry,
    /// It didn't say hello, or answer, in time.
    Stuck,
    Died,
}

/// One start of the helper. Killed when dropped, also with the runtime, and by [`kill_all`]. When
/// Amethyst itself is killed, the system closes the helper's stdin, which most often ends it too.
struct Process {
    child: Child,
    /// See [`LIVING`]: the launcher may be a child of `child`, which a kill of `child` alone would leave
    /// running. None once killed.
    id: Option<u32>,
    /// None once closed.
    stdin: Option<ChildStdin>,
    lines: Lines<ChildStdout>,
    stderr: ChildStderr,
    /// The end of its stderr before hello. Later it may quote the user's YAMLs, so it is not kept.
    words: Vec<u8>,
}

impl Process {
    fn start(command: Command) -> io::Result<Process> {
        let mut command = tokio::process::Command::from(command);
        command.stderr(Stdio::piped());
        #[cfg(unix)]
        command.process_group(0);
        // Held until it is in, so that `kill_all` can't miss it.
        let mut living = LIVING.lock().unwrap();
        let Some(living) = living.as_mut() else {
            return Err(io::Error::other("Amethyst is closing"));
        };
        let mut child = command.spawn()?;
        let id = child.id();
        living.extend(id);
        Ok(Process {
            id,
            stdin: child.stdin.take(),
            lines: Lines::new(child.stdout.take().expect("the command pipes stdout")),
            stderr: child.stderr.take().expect("piped above"),
            words: Vec::new(),
            child,
        })
    }

    /// Asks what `slots` wants to know, until the process ends or has to.
    async fn serve(
        &mut self,
        slots: &mut Slots,
        msgs: &mut UnboundedReceiver<Msg>,
        limits: Limits,
    ) -> End {
        let stdin = self.stdin.as_mut().expect("the command pipes stdin");
        let mut out = VecDeque::new();
        // For hello, then for each answer.
        let mut deadline = Instant::now() + limits.start;
        let mut words = [0; 4096];
        let mut quiet = false;
        loop {
            // Only the newest state of a slot is worth asking about.
            while let Ok(msg) = msgs.try_recv() {
                slots.take(msg);
            }
            if slots.retry {
                return End::Retry;
            }
            if out.is_empty()
                && let Some(line) = slots.next()
            {
                out = line.into();
                deadline = Instant::now() + limits.answer;
            }
            // Reads while it writes, so that neither side can block the other.
            tokio::select! {
                msg = msgs.recv() => match msg {
                    Some(msg) => slots.take(msg),
                    None => return End::Dropped,
                },
                line = self.lines.next() => match line {
                    Ok(Some(line)) => {
                        // Archipelago logs on stdout too.
                        if let Ok(answer) = serde_json::from_slice(&line) {
                            slots.answer(answer);
                        }
                    }
                    Ok(None) | Err(_) => return End::Died,
                },
                sent = stdin.write_buf(&mut out), if !out.is_empty() => {
                    if sent.is_err() {
                        return End::Died;
                    }
                }
                read = self.stderr.read(&mut words), if !quiet => match read {
                    Ok(0) | Err(_) => quiet = true,
                    Ok(n) if slots.versions.is_none() => keep_end(&mut self.words, &words[..n]),
                    Ok(_) => self.words = Vec::new(),
                },
                // Its children may keep its stdout open.
                _ = self.child.wait() => return End::Died,
                () = sleep_until(deadline), if slots.versions.is_none() || slots.asked.is_some() => {
                    return End::Stuck;
                }
            }
        }
    }

    /// Kills it and gives the end of its stderr.
    async fn last_words(mut self, limit: Duration) -> Option<String> {
        self.kill();
        let _ = timeout(limit, async {
            let mut words = [0; 4096];
            while let Ok(n @ 1..) = self.stderr.read(&mut words).await {
                keep_end(&mut self.words, &words[..n]);
            }
        })
        .await;
        let words = String::from_utf8_lossy(&self.words);
        let words = words.trim();
        let extra = words.chars().count().saturating_sub(MAX_DETAIL);
        let words: String = words.chars().skip(extra).collect();
        (!words.is_empty()).then_some(words)
    }

    /// Lets it end by itself, so that Archipelago removes its temp files, but not for longer than
    /// `limit`.
    async fn close(mut self, limit: Duration) {
        self.stdin = None;
        let (mut out, mut err) = (tokio::io::sink(), tokio::io::sink());
        // Until all of its processes have closed their pipes.
        let _ = timeout(limit, async {
            tokio::join!(
                self.child.wait(),
                tokio::io::copy(&mut self.lines.from, &mut out),
                tokio::io::copy(&mut self.stderr, &mut err),
            )
        })
        .await;
    }

    fn kill(&mut self) {
        let Some(id) = self.id.take() else { return };
        // The ID can't be another group's: the system doesn't reuse it while the group has a process,
        // and one without any was ours a moment ago.
        #[cfg(unix)]
        kill(id);
        #[cfg(not(unix))]
        let _ = self.child.start_kill();
        if let Some(living) = LIVING.lock().unwrap().as_mut() {
            living.remove(&id);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Adds `new` to `words`, of which only the end is kept.
fn keep_end(words: &mut Vec<u8>, new: &[u8]) {
    words.extend_from_slice(new);
    // A character has at most 4 bytes.
    let extra = words.len().saturating_sub(4 * MAX_DETAIL);
    words.drain(..extra);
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
pub(crate) mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::room::tests::wait_until;

    /// A helper on the fake one in `tests/`, which logs what it is asked.
    struct Fake {
        helper: Helper,
        log: Log,
        starts: Arc<AtomicUsize>,
    }

    /// What the fake helper was asked, in a file removed at the end.
    pub(crate) struct Log(pub PathBuf);

    impl Drop for Log {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    /// Long enough for a busy machine.
    const LONG: Limits = Limits {
        start: Duration::from_secs(10),
        answer: Duration::from_secs(10),
        close: Duration::from_secs(10),
        window: Duration::from_secs(300),
    };

    /// What a helper that never reads was sent.
    pub(crate) struct Unread(UnboundedReceiver<Msg>, BTreeMap<String, Newest>);

    impl Unread {
        pub(crate) fn new() -> (Helper, Unread) {
            let (tx, rx) = mpsc::unbounded_channel();
            let first = Report::Loading;
            (Helper { tx, first }, Unread(rx, BTreeMap::new()))
        }

        /// The states that wait to be read, which this does.
        pub(crate) fn states(&mut self) -> Vec<State> {
            let mut states = Vec::new();
            while let Ok(msg) = self.0.try_recv() {
                match msg {
                    Msg::Slot(name, _, newest) => {
                        self.1.insert(name, newest);
                    }
                    Msg::State(name) => states.extend(self.1[&name].lock().unwrap().take()),
                    _ => {}
                }
            }
            states
        }
    }

    #[test]
    fn a_state_replaces_the_one_not_read_yet() {
        let (helper, mut unread) = Unread::new();
        let [alice, bob] = ["Alice", "Bob"].map(|name| helper.slot(name));
        let info = info("Plain", json!({}));
        for items in 1..=500 {
            alice.send(state(&info, 1, items));
        }
        bob.send(state(&info, 1, 7));
        let waiting = |unread: &mut Unread| -> Vec<usize> {
            unread.states().iter().map(|s| s.items.len()).collect()
        };
        assert_eq!(waiting(&mut unread), [500, 7]);
        alice.send(state(&info, 1, 501));
        assert_eq!(waiting(&mut unread), [501]);
    }

    fn fake(test: &str) -> Fake {
        fake_with(test, "", LONG)
    }

    /// `mode` is how the whole fake helper behaves.
    fn fake_with(test: &str, mode: &'static str, limits: Limits) -> Fake {
        let log = Log::new(test);
        let starts = Arc::new(AtomicUsize::new(0));
        let (path, count) = (log.0.clone(), starts.clone());
        let command = move || {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(command("python3", &path, mode))
        };
        let helper = Helper::with_limits(command, limits);
        // The first call only asks whether it can start.
        starts.store(0, Ordering::Relaxed);
        Fake {
            helper,
            log,
            starts,
        }
    }

    /// Starts the fake helper with `python`.
    pub(crate) fn command(python: &str, log: &Path, mode: &str) -> Command {
        let mut command = Command::new(python);
        command
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_helper.py"))
            .arg(log)
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        command
    }

    impl Fake {
        fn starts(&self) -> usize {
            self.starts.load(Ordering::Relaxed)
        }
    }

    impl Log {
        pub(crate) fn new(test: &str) -> Log {
            let path =
                std::env::temp_dir().join(format!("amethyst-helper-{}-{test}", std::process::id()));
            let _ = fs::remove_file(&path);
            Log(path)
        }

        /// What it was asked, for `slot`.
        pub(crate) fn asked(&self, slot: &str) -> Vec<Value> {
            (fs::read_to_string(&self.0).unwrap().lines())
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|m| m["slot"] == slot)
                .collect()
        }

        pub(crate) fn ops(&self, slot: &str) -> Vec<String> {
            (self.asked(slot).iter())
                .map(|m| m["op"].as_str().unwrap().to_owned())
                .collect()
        }

        /// The IDs of its living processes.
        pub(crate) fn processes(&self) -> Vec<String> {
            let ps = Command::new("ps")
                .args(["-eo", "stat=,pid=,args="])
                .output()
                .unwrap();
            (String::from_utf8_lossy(&ps.stdout).lines())
                .filter(|l| l.contains(self.0.to_str().unwrap()) && !l.starts_with('Z'))
                .map(|l| l.split_whitespace().nth(1).unwrap().to_owned())
                .collect()
        }

        fn kill(&self) {
            let killed = Command::new("kill")
                .arg("-KILL")
                .args(self.processes())
                .status();
            assert!(killed.unwrap().success());
        }

        fn wait_for_no_process(&self) {
            let start = std::time::Instant::now();
            while !self.processes().is_empty() {
                assert!(start.elapsed() < Duration::from_secs(5), "still there");
                std::thread::sleep(Duration::from_millis(20));
            }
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

    /// A folder for the YAMLs of `test`, removed at the end.
    struct Yamls(PathBuf);

    impl Drop for Yamls {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Yamls {
        fn new(test: &str) -> Yamls {
            let dir =
                std::env::temp_dir().join(format!("amethyst-yamls-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Yamls(dir)
        }

        /// A file as the fake helper reads it.
        fn file(&self, content: &str) -> String {
            let path = self.0.join(content);
            fs::write(&path, content).unwrap();
            path.to_str().unwrap().into()
        }

        fn info(&self, slot: &str, game: &str) -> Arc<SlotInfo> {
            Arc::new(SlotInfo {
                yaml_dir: self.0.join(slot),
                ..Arc::into_inner(info(game, json!({}))).unwrap()
            })
        }
    }

    async fn answered(answer: YamlAnswer) -> Result<(), YamlError> {
        let answer = tokio::time::timeout(Duration::from_secs(10), answer).await;
        (answer.expect("timed out")).unwrap_or(Err(YamlError::NotRunning))
    }

    fn refused(code: &str) -> Result<(), YamlError> {
        Err(YamlError::Refused(code.into()))
    }

    /// The locations in logic once the slot uses the YAML `digest`.
    async fn with_yaml(slot: &SlotHandle, digest: &str) -> Vec<i64> {
        let uses = |r: &Report| matches!(r, Report::Ready { world, .. } if world.yaml_digest.as_deref() == Some(digest));
        let Report::Ready { in_logic, .. } = wait_for(slot, uses).await else {
            unreachable!()
        };
        in_logic.iter().copied().collect()
    }

    #[tokio::test]
    async fn a_picked_yaml_loads_its_slot_only() {
        let (fake, yamls) = (fake("pick"), Yamls::new("pick"));
        let [alice, bob] = ["Alice", "Bob"].map(|name| fake.helper.slot(name));
        let no_yaml = yamls.info("Alice", "No Yaml");
        alice.send(state(&no_yaml, 1, 1));
        bob.send(state(&yamls.info("Bob", "Plain"), 1, 1));
        let before = (Why::NeedsYaml, Some("several".into()));
        assert_eq!(failed(&alice).await, before);
        logic(&bob, 1, 1).await;

        // A refused file changes no report, not even for a moment.
        let mut reports = alice.reports();
        reports.borrow_and_update();
        let answer = fake
            .helper
            .choose_yaml("Alice", yamls.file("bad wrong_game"));
        assert_eq!(answered(answer).await, refused("wrong_game"));
        assert!(!reports.has_changed().unwrap());

        let answer = fake.helper.choose_yaml("Alice", yamls.file("1"));
        assert_eq!(answered(answer).await, Ok(()));
        assert_eq!(with_yaml(&alice, "1").await, [1, 2]);
        assert_eq!(fake.log.ops("Bob"), ["load", "update"]);
        assert_eq!(fake.starts(), 1);
        // Used from now on, without the original.
        fs::remove_file(yamls.0.join("1")).unwrap();
        fake.helper.retry();
        alice.send(state(&no_yaml, 1, 2));
        assert_eq!(logic(&alice, 1, 2).await, (vec![1, 2, 3], false));

        let asked = fake.log.asked("Alice");
        assert_eq!(asked[0].get("yaml"), None);
        assert_eq!(asked[2]["yaml"], json!(yamls.0.join("1")));
    }

    #[tokio::test]
    async fn a_refused_yaml_leaves_the_logic_and_the_copy() {
        let (fake, yamls) = (fake("refused"), Yamls::new("refused"));
        let slot = fake.helper.slot("Alice");
        let plain = yamls.info("Alice", "Plain");
        slot.send(state(&plain, 1, 1));
        logic(&slot, 1, 1).await;
        let answer = fake.helper.choose_yaml("Alice", yamls.file("1"));
        assert_eq!(answered(answer).await, Ok(()));
        with_yaml(&slot, "1").await;
        let mut reports = slot.reports();
        let before = reports.borrow_and_update().clone();

        for code in ["wrong_name", "unreadable", "too_large"] {
            let answer = (fake.helper).choose_yaml("Alice", yamls.file(&format!("bad {code}")));
            assert_eq!(answered(answer).await, refused(code));
            assert_eq!(next(&mut reports).await, before, "loaded again, unseen");
        }
        let gone = yamls.0.join("gone").to_str().unwrap().to_owned();
        let answer = fake.helper.choose_yaml("Alice", gone);
        assert_eq!(answered(answer).await, refused("unreadable"));
        // The next state is still answered.
        slot.send(state(&plain, 1, 2));
        assert_eq!(logic(&slot, 1, 2).await, (vec![1, 2, 3], false));
        assert_eq!(fake.starts(), 1);
    }

    #[tokio::test]
    async fn a_yaml_is_only_taken_when_the_slot_can_load() {
        let limits = Limits {
            answer: Duration::from_secs(1),
            ..LONG
        };
        let (fake, yamls) = (fake_with("pick-gone", "", limits), Yamls::new("pick-gone"));
        let slot = fake.helper.slot("Alice");
        let file = yamls.file("1");
        let not_running = Err(YamlError::NotRunning);
        for name in ["Alice", "Nobody"] {
            let answer = fake.helper.choose_yaml(name, file.clone());
            assert_eq!(answered(answer).await, not_running, "{name}: no state");
        }
        assert_eq!(fake.starts(), 0);

        // It also ends what set the slot aside.
        let hangs = yamls.info("Alice", "Hangs");
        slot.send(state(&hangs, 1, 1));
        assert_eq!(failed(&slot).await.0, Why::Timeout);
        let answer = fake.helper.choose_yaml("Alice", yamls.file("hangs"));
        assert_eq!(answered(answer).await, not_running);
        assert_eq!(failed(&slot).await.0, Why::Timeout);
        let first = fake.helper.choose_yaml("Alice", file.clone());
        let second = fake.helper.choose_yaml("Alice", file.clone());
        assert_eq!(answered(second).await, not_running, "one at a time");
        assert_eq!(answered(first).await, Ok(()));
        assert_eq!(with_yaml(&slot, "1").await, [1, 2]);

        // A process that dies on it once tries it again.
        let killed = fake.helper.slot("Bob");
        killed.send(state(&yamls.info("Bob", "Dies 3"), 1, 1));
        logic(&killed, 1, 1).await;
        let answer = fake.helper.choose_yaml("Bob", file.clone());
        assert_eq!(answered(answer).await, Ok(()));
        assert_eq!(with_yaml(&killed, "1").await, [1, 2]);

        // The room stops before the answer.
        let answer = fake.helper.choose_yaml("Alice", yamls.file("hangs"));
        drop((slot, killed, fake.helper));
        assert_eq!(answered(answer).await, not_running);
        let errors = [YamlError::NotRunning, YamlError::Refused("several".into())];
        assert_eq!(
            serde_json::to_value(errors).unwrap(),
            json!([{"kind": "NotRunning"}, {"kind": "Refused", "detail": "several"}])
        );
    }

    /// JSON can't hold such a folder.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_yaml_for_a_slot_that_cant_be_asked_about_is_answered() {
        use std::os::unix::ffi::OsStrExt;
        let fake = fake("no-json");
        let slot = fake.helper.slot("Alice");
        let odd = SlotInfo {
            yaml_dir: std::ffi::OsStr::from_bytes(b"/yamls/\xff").into(),
            ..Arc::into_inner(info("Plain", json!({}))).unwrap()
        };
        slot.send(state(&Arc::new(odd), 1, 1));
        assert_eq!(failed(&slot).await.0, Why::Crash);
        for _ in 0..2 {
            let answer = fake.helper.choose_yaml("Alice", "/any.yaml".into());
            assert_eq!(answered(answer).await, Err(YamlError::NotRunning));
        }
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
        assert_eq!(fake.starts(), 0, "nobody connected");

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
        assert_eq!(fake.starts(), 1, "one for all");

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
        assert_eq!(fake.log.asked("Alice"), [load, update]);
    }

    #[test]
    fn the_helper_cant_give_our_own_reasons() {
        let says = |why: &str| {
            let answer = json!({"op": "failed", "slot": "Alice", "why": why});
            serde_json::from_value::<Answer>(answer).is_ok()
        };
        for why in [
            "no_apworld",
            "needs_yaml",
            "bad_yaml",
            "disabled",
            "generator",
            "crash",
        ] {
            assert!(says(why), "{why}");
        }
        for why in [
            "timeout",
            "stopped",
            "no_start",
            "no_archipelago",
            "not_set_up",
            "no_tracker",
        ] {
            assert!(!says(why), "{why}");
        }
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
        let asked = fake.log.asked("Alice");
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
        assert_eq!(fake.log.ops("Alice"), ["load", "update", "update"]);
        slot.send(state(&info("Plain", json!({"seed": 2})), 3, 1));
        logic(&slot, 3, 1).await;
        assert_eq!(fake.log.ops("Alice")[3..], ["load", "update"]);
    }

    #[tokio::test]
    async fn a_failed_update_keeps_the_slot_loaded_and_a_failed_load_is_not_repeated() {
        let fake = fake("failed");
        let [alice, bob] = ["Alice", "Bob"].map(|name| fake.helper.slot(name));
        let (fails_once, no_world) = (info("Fails Once", json!({})), info("No World", json!({})));
        alice.send(state(&fails_once, 1, 1));
        bob.send(state(&no_world, 1, 1));
        assert_eq!(failed(&alice).await, (Why::Crash, Some("Traceback".into())));
        failed(&bob).await;
        bob.send(state(&no_world, 1, 2));
        alice.send(state(&fails_once, 1, 2));
        assert_eq!(logic(&alice, 1, 2).await, (vec![1, 2], false));
        assert_eq!(fake.log.ops("Alice"), ["load", "update", "update"]);
        assert_eq!(fake.log.ops("Bob"), ["load"]);
    }

    /// The next change of the slot's report, whatever it is.
    async fn next(reports: &mut watch::Receiver<Report>) -> Report {
        let changed = tokio::time::timeout(Duration::from_secs(10), reports.changed()).await;
        changed.expect("timed out").expect("helper ended");
        reports.borrow_and_update().clone()
    }

    async fn failed(slot: &SlotHandle) -> (Why, Option<String>) {
        match wait_for(slot, |r| matches!(r, Report::Failed { .. })).await {
            Report::Failed { why, detail } => (why, detail),
            _ => unreachable!(),
        }
    }

    #[tokio::test]
    async fn a_killed_helper_comes_back_while_reports_stay() {
        let fake = fake("killed");
        let [alice, bob] = ["Alice", "Bob"].map(|name| fake.helper.slot(name));
        let plain = info("Plain", json!({}));
        alice.send(state(&plain, 1, 1));
        bob.send(state(&plain, 1, 2));
        logic(&alice, 1, 1).await;
        logic(&bob, 1, 2).await;
        let mut reports = [alice.reports(), bob.reports()];
        let before = reports.each_mut().map(|r| r.borrow_and_update().clone());

        fake.log.kill();
        for (reports, before) in reports.iter_mut().zip(before) {
            assert_eq!(next(reports).await, before);
        }
        assert_eq!(fake.starts(), 2);
        assert_eq!(fake.log.ops("Alice"), ["load", "update"].repeat(2));

        // A slot whose world changes meanwhile doesn't keep its report.
        fake.log.kill();
        alice.send(state(&info("Plain", json!({"seed": 2})), 2, 1));
        assert_eq!(next(&mut reports[0]).await, Report::Loading);
        logic(&alice, 2, 1).await;
    }

    #[tokio::test]
    async fn a_slot_without_an_answer_is_left_out_until_retry() {
        let limits = Limits {
            answer: Duration::from_secs(1),
            ..LONG
        };
        let fake = fake_with("hangs", "", limits);
        let [alice, bob] = ["Alice", "Bob"].map(|name| fake.helper.slot(name));
        let (hangs, plain) = (info("Hangs", json!({})), info("Plain", json!({})));
        alice.send(state(&hangs, 1, 1));
        bob.send(state(&plain, 1, 1));
        assert_eq!(failed(&alice).await, (Why::Timeout, None));
        logic(&bob, 1, 1).await;
        alice.send(state(&hangs, 1, 2));
        bob.send(state(&plain, 1, 2));
        logic(&bob, 1, 2).await;
        assert_eq!(fake.log.ops("Alice"), ["load"]);
        assert_eq!(fake.starts(), 2);

        fake.helper.retry();
        wait_for(&alice, |r| *r == Report::Loading).await;
        assert_eq!(failed(&alice).await, (Why::Timeout, None));
        assert_eq!(fake.log.ops("Alice"), ["load", "load"]);
    }

    #[tokio::test]
    async fn a_helper_that_does_not_read_times_out() {
        let limits = Limits {
            answer: Duration::from_secs(1),
            ..LONG
        };
        let fake = fake_with("deaf", "deaf", limits);
        let slot = fake.helper.slot("Alice");
        // More than a pipe holds.
        let slot_data = json!("x".repeat(1 << 20));
        slot.send(state(&info("Plain", slot_data), 1, 1));
        assert_eq!(failed(&slot).await, (Why::Timeout, None));
    }

    #[tokio::test]
    async fn three_restarts_then_it_stops_until_retry() {
        let fake = fake("stops");
        let names = ["Alice", "Bob", "Carol"];
        let [alice, bob, carol] = names.map(|name| fake.helper.slot(name));
        // Answers after each restart, so nothing sets it aside.
        let dies = info("Dies 1 4 7 10", json!({}));
        let plain = info("Plain", json!({}));
        bob.send(state(&plain, 1, 1));
        carol.send(state(&plain, 1, 1));
        for items in 1..=3 {
            alice.send(state(&dies, 1, items));
            logic(&alice, 1, items as usize).await;
        }
        assert_eq!(fake.starts(), 4);
        alice.send(state(&dies, 1, 4));
        let stopped = Report::Failed {
            why: Why::Stopped,
            detail: None,
        };
        let late = fake.helper.slot("Dave");
        for slot in [&alice, &bob, &carol, &late] {
            wait_for(slot, |r| *r == stopped).await;
        }
        assert_eq!(fake.starts(), 4);
        // Neither a new state nor a new slot starts it again.
        let later = fake.helper.slot("Eve");
        later.send(state(&plain, 1, 1));
        alice.send(state(&dies, 1, 5));
        wait_for(&later, |r| *r == stopped).await;
        assert_eq!(fake.starts(), 4);

        fake.helper.retry();
        logic(&alice, 1, 5).await;
        for slot in [&bob, &carol, &later] {
            logic(slot, 1, 1).await;
        }
        assert_eq!(fake.starts(), 5);
        // All three restarts are allowed again.
        fake.log.kill();
        carol.send(state(&plain, 1, 2));
        logic(&carol, 1, 2).await;
    }

    #[tokio::test]
    async fn a_slot_that_kills_the_helper_twice_is_left_out() {
        let fake = fake("dies");
        let names = ["Alice", "Bob", "Carol", "Dave"];
        let [alice, bob, carol, dave] = names.map(|name| fake.helper.slot(name));
        for (slot, game) in [(&alice, "Dies 1 2"), (&bob, "Dies 1"), (&carol, "Dies 1 2")] {
            slot.send(state(&info(game, json!({})), 1, 1));
        }
        dave.send(state(&info("Plain", json!({})), 1, 1));
        assert_eq!(failed(&alice).await, (Why::Crash, None));
        assert_eq!(failed(&carol).await, (Why::Crash, None));
        logic(&bob, 1, 1).await;
        logic(&dave, 1, 1).await;
        assert_eq!(fake.log.ops("Alice"), ["load", "load"]);
        assert_eq!(fake.starts(), 6);
    }

    #[tokio::test]
    async fn slots_left_out_never_stop_the_others() {
        let limits = Limits {
            answer: Duration::from_secs(1),
            ..LONG
        };
        let fake = fake_with("left-out", "", limits);
        let bad = [("Dies 1 2", Why::Crash), ("Hangs", Why::Timeout)];
        let bad: Vec<_> = (bad.iter().cycle().take(2 * (MAX_RESTARTS + 1)).enumerate())
            .map(|(i, (game, why))| (fake.helper.slot(&format!("Bad {i}")), game, *why))
            .collect();
        for (slot, game, _) in &bad {
            slot.send(state(&info(game, json!({})), 1, 1));
        }
        let good = fake.helper.slot("Good");
        good.send(state(&info("Plain", json!({})), 1, 1));
        logic(&good, 1, 1).await;
        for (slot, _, why) in &bad {
            assert_eq!(failed(slot).await, (*why, None));
        }
        assert_eq!(fake.starts(), 1 + 3 * (MAX_RESTARTS + 1));
    }

    #[tokio::test]
    async fn an_answer_gives_the_second_try_back() {
        let fake = fake("answers");
        let slot = fake.helper.slot("Alice");
        let dies = info("Dies 1 4", json!({}));
        for items in 1..=2 {
            slot.send(state(&dies, 1, items));
            logic(&slot, 1, items as usize).await;
        }
        assert_eq!(fake.starts(), 3);
    }

    #[tokio::test]
    async fn a_launcher_that_ends_before_hello_is_not_started_again() {
        let fake = fake_with("broken", "broken", LONG);
        let slot = fake.helper.slot("Alice");
        let plain = info("Plain", json!({}));
        slot.send(state(&plain, 1, 1));
        let (why, detail) = failed(&slot).await;
        let detail = detail.unwrap();
        assert_eq!(why, Why::NoStart);
        assert!(detail.ends_with("x\nno fuse here"), "{detail}");
        assert_eq!(detail.len(), MAX_DETAIL);
        slot.send(state(&plain, 1, 2));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(fake.starts(), 1);
    }

    #[tokio::test]
    async fn a_launcher_that_says_nothing_is_ended() {
        let limits = Limits {
            start: Duration::from_millis(500),
            ..LONG
        };
        let fake = fake_with("silent", "silent", limits);
        let slot = fake.helper.slot("Alice");
        slot.send(state(&info("Plain", json!({})), 1, 1));
        assert_eq!(failed(&slot).await.0, Why::NoStart);
        fake.log.wait_for_no_process();
    }

    #[tokio::test]
    async fn retry_reads_the_command_again() {
        let log = Log::new("retry");
        let step = Arc::new(AtomicUsize::new(0));
        let (path, now) = (log.0.clone(), step.clone());
        let start = move || match now.load(Ordering::Relaxed) {
            0 => Err(Why::NoArchipelago),
            1 => Err(Why::NoTracker),
            2 => Ok(command("/no/such/launcher", &path, "")),
            3 => Ok(command("python3", &path, "")),
            _ => Ok(command("python3", &path, "0.6.9")),
        };
        let helper = Helper::with_limits(start, LONG);
        let slot = helper.slot("Alice");
        let known = slot.reports().borrow().clone();
        let none = Report::Failed {
            why: Why::NoArchipelago,
            detail: None,
        };
        assert_eq!(known, none, "before anything is asked");
        let retry = async |to: usize, why: Why| {
            step.store(to, Ordering::Relaxed);
            helper.retry();
            let is_why = |r: &Report| matches!(r, Report::Failed { why: w, .. } if *w == why);
            wait_for(&slot, is_why).await
        };
        retry(1, Why::NoTracker).await;
        // Not started yet, and kept for when it is.
        slot.send(state(&info("Plain", json!({})), 1, 1));
        let Report::Failed { detail, .. } = retry(2, Why::NoStart).await else {
            unreachable!()
        };
        assert!(detail.unwrap().contains("os error 2"));
        for (to, version) in [(3, "0.6.8"), (4, "0.6.9")] {
            step.store(to, Ordering::Relaxed);
            helper.retry();
            let has = |r: &Report| matches!(r, Report::Ready { world, .. } if world.archipelago == version);
            wait_for(&slot, has).await;
        }
    }

    #[tokio::test]
    async fn retry_does_not_wait_for_an_answer() {
        let limits = Limits {
            close: Duration::from_millis(200),
            ..LONG
        };
        let fake = fake_with("busy", "", limits);
        let slot = fake.helper.slot("Alice");
        slot.send(state(&info("Hangs", json!({})), 1, 1));
        let loads = |n| fake.log.0.exists() && fake.log.ops("Alice").len() == n;
        wait_until("asked", || loads(1)).await;
        fake.helper.retry();
        wait_until("asked again", || loads(2)).await;
    }

    /// The slot Alice, whose first load is asked, without a process.
    fn loading() -> (Slots, watch::Receiver<Report>) {
        let mut slots = Slots::default();
        let (reports_tx, reports) = watch::channel(Report::Loading);
        let newest = Newest::default();
        *newest.lock().unwrap() = Some(state(&info("Plain", json!({})), 1, 1));
        slots.take(Msg::Slot("Alice".into(), reports_tx, newest));
        slots.take(Msg::State("Alice".into()));
        let versions = json!({"archipelago": "0.6.8", "tracker": null});
        says(&mut slots, json!({"op": "hello", "versions": versions}));
        assert_eq!(asks(&mut slots).get("yaml"), None);
        (slots, reports)
    }

    fn says(slots: &mut Slots, answer: Value) {
        slots.answer(serde_json::from_value(answer).unwrap());
    }

    /// The next question, a load.
    fn asks(slots: &mut Slots) -> Value {
        let line = slots.next().expect("nothing to ask");
        let asked: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(asked["op"], "load");
        asked
    }

    #[test]
    fn a_yaml_picked_during_a_load_waits_for_its_own() {
        let loaded = json!({"op": "loaded", "slot": "Alice", "world_version": "1", "regions": {},
            "yaml_digest": null, "restores_options": true});
        let failed = json!({"op": "failed", "slot": "Alice", "why": "needs_yaml"});
        for first in [Some(loaded), Some(failed), None] {
            let (mut slots, _reports) = loading();
            let (answer, mut answered) = oneshot::channel();
            let pick = Pick {
                file: "/a.yaml".into(),
                answer,
                asked: false,
            };
            slots.take(Msg::Yaml("Alice".into(), pick));
            match first.clone() {
                Some(answer) => says(&mut slots, answer),
                None => {
                    slots.take(Msg::Retry);
                    // As for its new process.
                    slots.asked = None;
                }
            }
            let waits = Err(oneshot::error::TryRecvError::Empty);
            assert_eq!(answered.try_recv(), waits, "{first:?}");
            assert_eq!(asks(&mut slots)["yaml"], "/a.yaml", "{first:?}");
        }
    }

    #[test]
    fn a_long_detail_is_cut() {
        let (mut slots, reports) = loading();
        let detail = "é".repeat(5 * MAX_DETAIL);
        let failed = json!({"op": "failed", "slot": "Alice", "why": "crash", "detail": detail});
        says(&mut slots, failed);
        let Report::Failed { detail, .. } = &*reports.borrow() else {
            unreachable!()
        };
        assert_eq!(detail.as_ref().unwrap().chars().count(), MAX_DETAIL);
    }

    #[tokio::test]
    async fn a_dropped_helper_ends_by_itself() {
        let fake = fake("ends");
        let slot = fake.helper.slot("Alice");
        slot.send(state(&info("Plain", json!({})), 1, 1));
        logic(&slot, 1, 1).await;
        let mut reports = slot.reports();
        drop((slot, fake.helper));
        while reports.changed().await.is_ok() {}
        assert_eq!(fake.log.ops("-"), ["end"]);
        assert_eq!(fake.log.processes(), [""; 0]);
    }

    #[tokio::test]
    async fn a_helper_that_stays_is_killed_with_its_children() {
        let limits = Limits {
            close: Duration::from_millis(200),
            ..LONG
        };
        let fake = fake_with("stays", "stubborn", limits);
        let slot = fake.helper.slot("Alice");
        slot.send(state(&info("Plain", json!({})), 1, 1));
        logic(&slot, 1, 1).await;
        let first = fake.log.processes();
        assert_eq!(first.len(), 2);

        // Also when only the direct child is gone.
        let mut reports = slot.reports();
        reports.borrow_and_update();
        let child = first.iter().min_by_key(|p| p.parse::<u32>().unwrap());
        let killed = Command::new("kill")
            .args(["-KILL", child.unwrap()])
            .status();
        assert!(killed.unwrap().success());
        next(&mut reports).await;
        let second = fake.log.processes();
        assert_eq!(second.len(), 2, "{first:?}, then {second:?}");

        fake.helper.retry();
        next(&mut reports).await;
        assert_eq!(fake.log.processes().len(), 2);

        drop((slot, fake.helper));
        while reports.changed().await.is_ok() {}
        fake.log.wait_for_no_process();
    }

    #[test]
    fn a_runtime_that_ends_leaves_no_process() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (fake, _slot) = runtime.block_on(async {
            let fake = fake_with("runtime", "stubborn", LONG);
            let slot = fake.helper.slot("Alice");
            slot.send(state(&info("Plain", json!({})), 1, 1));
            logic(&slot, 1, 1).await;
            (fake, slot)
        });
        assert_eq!(fake.log.processes().len(), 2);
        drop(runtime);
        fake.log.wait_for_no_process();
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
