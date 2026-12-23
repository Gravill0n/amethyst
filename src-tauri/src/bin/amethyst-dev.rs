//! Developer CLI for the M0 PopTracker compat spike.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use amethyst::ap::protocol::{ClientMessage, DataStorageOperation, Set};
use amethyst::ap::run_uuid;
use amethyst::ap::session::{HandlerEvent, Session};
use amethyst::ap::slot::ConnState;
use amethyst::ap::ws::Client;
use amethyst::dump;
use amethyst::engine::PackEngine;
use amethyst::pack::Pack;
use amethyst::room::{self, Overview, RoomRunner, SlotRow};
use amethyst::rooms::Room;
use serde_json::json;

const USAGE: &str = "amethyst-dev — M0 PopTracker compat spike

USAGE:
    amethyst-dev connect --server HOST:PORT --slot NAME [--cache-dir DIR]
    amethyst-dev ds-set  --server HOST:PORT --slot NAME [--cache-dir DIR] KEY=INT...
    amethyst-dev dump    --pack DIR [--variant UID] --server HOST:PORT --slot NAME
                         [--cache-dir DIR] [--record OUT.jsonl] [--record-datapackage OUT.json]
    amethyst-dev dump    --pack DIR [--variant UID] --replay IN.jsonl --datapackage IN.json
                         [--cache-dir DIR]
    amethyst-dev expected POPTRACKER.LOG
    amethyst-dev ui-codes --pack DIR [--variant UID]
    amethyst-dev expected-ui POPTRACKER.LOG
    amethyst-dev overview --server HOST:PORT --slot NAME [--cache-dir DIR]
                          [--mine A,B] [--for SECS]

The password comes from AMETHYST_AP_PASSWORD (never a flag: it would show in process lists).
ws:// only, except overview (wss, then ws; wss only with a password).
overview probes the room, connects every slot (--mine ones full, the others status-only), prints
a table every 10 s and, after --for SECS (default: until killed), a connection summary.
The data package cache defaults to $XDG_CACHE_HOME/amethyst/datapackage.
dump/expected print {\"sections\": {\"@code\": {\"level\", \"available\"} | null}} on stdout;
dump prints the pack's API usage on stderr. --record writes inbound frames only.
ui-codes prints the Lua chunk for make-override.sh's 5th argument (every section and location ID)
and its counts on stderr; expected-ui prints {\"ui\", \"pins\"} from the log's last
AMETHYST_UI / AMETHYST_PINS lines (docs/m3-fixtures.md).";

const QUIET: Duration = Duration::from_secs(2);
/// Like the PopTracker dump script's idle delay.
const DUMP_QUIET: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq)]
struct Conn {
    server: String,
    slot: String,
    password: String,
    cache_dir: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
enum Source {
    Live {
        conn: Conn,
        record: Option<PathBuf>,
        record_datapackage: Option<PathBuf>,
    },
    Replay {
        frames: PathBuf,
        datapackage: PathBuf,
        cache_dir: Option<PathBuf>,
    },
}

#[derive(Debug, PartialEq)]
struct Dump {
    pack: PathBuf,
    variant: Option<String>,
    source: Source,
}

#[derive(Debug, PartialEq)]
enum Cmd {
    Connect(Conn),
    DsSet(Conn, Vec<(String, i64)>),
    Dump(Dump),
    Expected(PathBuf),
    /// Pack dir and variant.
    UiCodes(PathBuf, Option<String>),
    ExpectedUi(PathBuf),
    /// Connection, your slots, run time in seconds.
    Overview(Conn, Vec<String>, Option<u64>),
}

const CONN_FLAGS: [&str; 3] = ["--server", "--slot", "--cache-dir"];
const LIVE_FLAGS: [&str; 2] = ["--record", "--record-datapackage"];
const REPLAY_FLAGS: [&str; 2] = ["--replay", "--datapackage"];

/// `env_password` is `AMETHYST_AP_PASSWORD`.
fn parse_args(args: &[String], env_password: Option<String>) -> Result<Cmd, String> {
    let (cmd, rest) = args.split_first().ok_or("missing command")?;
    let mut flags: BTreeMap<&str, String> = BTreeMap::new();
    let mut positional = Vec::new();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        if arg.starts_with("--") {
            let v = it.next().cloned().ok_or(format!("{arg} needs a value"))?;
            if flags.insert(arg, v).is_some() {
                return Err(format!("{arg} given twice"));
            }
        } else {
            positional.push(arg.as_str());
        }
    }
    let replay = flags.contains_key("--replay");
    let allowed: Vec<&str> = match cmd.as_str() {
        "connect" | "ds-set" => CONN_FLAGS.to_vec(),
        "overview" => [&CONN_FLAGS[..], &["--mine", "--for"]].concat(),
        "dump" if replay => [&REPLAY_FLAGS[..], &["--pack", "--variant", "--cache-dir"]].concat(),
        "dump" => [&CONN_FLAGS[..], &LIVE_FLAGS, &["--pack", "--variant"]].concat(),
        "expected" | "expected-ui" => vec![],
        "ui-codes" => vec!["--pack", "--variant"],
        c => return Err(format!("unknown command {c:?}")),
    };
    if let Some(f) = flags.keys().find(|f| !allowed.contains(f)) {
        return Err(format!("unexpected argument {f:?}"));
    }
    let mut take = |f: &str| flags.remove(f);
    let path = |v: Option<String>| v.map(PathBuf::from);
    if cmd == "expected" || cmd == "expected-ui" {
        return match positional[..] {
            [log] if cmd == "expected" => Ok(Cmd::Expected(log.into())),
            [log] => Ok(Cmd::ExpectedUi(log.into())),
            _ => Err(format!("{cmd} needs exactly one LOG")),
        };
    }
    if cmd == "ui-codes" {
        if let Some(a) = positional.first() {
            return Err(format!("unexpected argument {a:?}"));
        }
        return Ok(Cmd::UiCodes(
            path(take("--pack")).ok_or("--pack is required")?,
            take("--variant"),
        ));
    }
    let mut sets = Vec::new();
    for a in positional {
        if cmd != "ds-set" {
            return Err(format!("unexpected argument {a:?}"));
        }
        let (k, v) = a
            .split_once('=')
            .ok_or(format!("expected KEY=INT, got {a:?}"))?;
        let v = v
            .parse()
            .map_err(|_| format!("{k}: not an integer: {v:?}"))?;
        sets.push((k.to_owned(), v));
    }
    if cmd == "dump" && replay {
        return Ok(Cmd::Dump(Dump {
            pack: path(take("--pack")).ok_or("--pack is required")?,
            variant: take("--variant"),
            source: Source::Replay {
                frames: path(take("--replay")).expect("replay flag present"),
                datapackage: path(take("--datapackage")).ok_or("--datapackage is required")?,
                cache_dir: path(take("--cache-dir")),
            },
        }));
    }
    let conn = Conn {
        server: take("--server").ok_or("--server is required")?,
        slot: take("--slot").ok_or("--slot is required")?,
        password: env_password.unwrap_or_default(),
        cache_dir: path(take("--cache-dir")),
    };
    match cmd.as_str() {
        "connect" => Ok(Cmd::Connect(conn)),
        "overview" => {
            let mine: Vec<String> = take("--mine")
                .map(|m| m.split(',').map(String::from).collect())
                .unwrap_or_default();
            if mine.iter().any(String::is_empty) {
                return Err("--mine: empty slot name".into());
            }
            let secs = take("--for")
                .map(|v| v.parse().map_err(|_| format!("--for: not a number: {v:?}")))
                .transpose()?;
            Ok(Cmd::Overview(conn, mine, secs))
        }
        "ds-set" if sets.is_empty() => Err("ds-set needs at least one KEY=INT".into()),
        "ds-set" => Ok(Cmd::DsSet(conn, sets)),
        _ => Ok(Cmd::Dump(Dump {
            pack: path(take("--pack")).ok_or("--pack is required")?,
            variant: take("--variant"),
            source: Source::Live {
                conn,
                record: path(take("--record")),
                record_datapackage: path(take("--record-datapackage")),
            },
        })),
    }
}

fn default_cache_dir() -> Result<PathBuf, String> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => {
            PathBuf::from(std::env::var_os("HOME").ok_or("neither XDG_CACHE_HOME nor HOME set")?)
                .join(".cache")
        }
    };
    Ok(base.join("amethyst").join("datapackage"))
}

fn cache_dir(given: &Option<PathBuf>) -> Result<PathBuf, String> {
    match given {
        Some(d) => Ok(d.clone()),
        None => default_cache_dir(),
    }
}

/// Connects the slot and pumps until quiet; counts received items.
fn open(conn: &Conn) -> Result<(Client, Session, usize), String> {
    let mut session = Session::new(
        &conn.slot,
        &conn.password,
        &run_uuid(),
        cache_dir(&conn.cache_dir)?,
    );
    let mut client = Client::connect(&conn.server)?;
    let mut items = 0;
    client.run_until_quiet(&mut session, QUIET, |e| {
        if matches!(e, HandlerEvent::Item { .. }) {
            items += 1;
        }
    })?;
    Ok((client, session, items))
}

fn connect(conn: &Conn) -> Result<(), String> {
    let (client, session, items) = open(conn)?;
    let s = session.slot().expect("pump returns Ok only once connected");
    println!("team {} slot {} game {:?}", s.team, s.slot, s.game);
    println!("received items: {items}");
    println!(
        "checked locations: {}  missing: {}",
        s.checked.len(),
        s.missing.len()
    );
    let keys: Vec<&String> = s
        .slot_data
        .as_object()
        .map(|o| o.keys().collect())
        .unwrap_or_default();
    println!("slot_data keys ({}): {keys:?}", keys.len());
    client.close();
    Ok(())
}

fn ds_set(conn: &Conn, sets: &[(String, i64)]) -> Result<(), String> {
    let (mut client, mut session, _) = open(conn)?;
    let msgs: Vec<ClientMessage> = sets
        .iter()
        .map(|(k, v)| {
            ClientMessage::Set(Set {
                key: k.clone(),
                default: json!(0),
                want_reply: true,
                operations: vec![DataStorageOperation {
                    operation: "replace".into(),
                    value: json!(v),
                }],
            })
        })
        .collect();
    client.send(&msgs)?;
    let mut replies = BTreeMap::new();
    client.run_until_quiet(&mut session, QUIET, |e| {
        if let HandlerEvent::SetReply {
            key,
            value,
            original_value,
        } = e
        {
            println!("{key} = {value} (was {original_value})");
            replies.insert(key.clone(), value.clone());
        }
    })?;
    client.close();
    match sets.iter().find(|(k, v)| replies.get(k) != Some(&json!(v))) {
        Some((k, _)) => Err(format!("no matching SetReply for {k}")),
        None => Ok(()),
    }
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn load(dir: &Path, variant: &Option<String>) -> Result<PackEngine, String> {
    let mut pack = Pack::open(dir).map_err(|e| format!("open pack {}: {e}", dir.display()))?;
    if let Some(v) = variant {
        pack = pack.with_variant(v).map_err(|e| e.to_string())?;
    }
    PackEngine::load(pack).map_err(|e| format!("lua: {e}"))
}

fn dump(d: &Dump) -> Result<(), String> {
    let engine = load(&d.pack, &d.variant)?;
    match &d.source {
        Source::Replay {
            frames,
            datapackage,
            cache_dir: dir,
        } => dump::replay(
            &engine,
            &read(frames)?,
            &read(datapackage)?,
            &cache_dir(dir)?,
        )?,
        Source::Live {
            conn,
            record,
            record_datapackage,
        } => {
            let mut session = Session::new(
                &conn.slot,
                &conn.password,
                &run_uuid(),
                cache_dir(&conn.cache_dir)?,
            );
            let mut client = Client::connect(&conn.server)?;
            let mut recorded = String::new();
            client.run_frames_until_quiet(&mut session, DUMP_QUIET, |s, frame| {
                if let Some(line) = dump::record_line(frame) {
                    recorded.push_str(&line);
                    recorded.push('\n');
                }
                dump::step(s, &engine, frame)
            })?;
            client.close();
            if let Some(path) = record {
                write(path, &recorded)?;
            }
            if let Some(path) = record_datapackage {
                let dp = dump::slot_datapackage(&session)
                    .ok_or("no data package for the slot's game")?;
                write(path, &dp)?;
            }
        }
    }
    let out = dump::Dump::of(&engine)?;
    eprintln!("API usage:\n{}", engine.api_usage());
    for e in engine.errors() {
        eprintln!("pack error: {e}");
    }
    println!("{}", out.to_json());
    Ok(())
}

fn expected(log: &Path) -> Result<(), String> {
    println!(
        "{}",
        dump::Dump::from_poptracker_log(&read(log)?)?.to_json()
    );
    Ok(())
}

fn ui_codes(dir: &Path, variant: &Option<String>) -> Result<(), String> {
    let engine = load(dir, variant)?;
    let (chunk, [sections, locations, pins]) = dump::ui_codes(&engine);
    for e in engine.errors() {
        eprintln!("pack error: {e}");
    }
    eprintln!("{sections} sections, {locations} locations, {pins} map locations");
    print!("{chunk}");
    Ok(())
}

fn expected_ui(log: &Path) -> Result<(), String> {
    println!(
        "{}",
        dump::UiExpected::from_poptracker_log(&read(log)?)?.to_json()
    );
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn table(ov: &Overview, now: u64) -> String {
    let w = ov
        .slots
        .iter()
        .map(|r| r.name.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let g = ov
        .slots
        .iter()
        .map(|r| r.game.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let mut out = format!(
        "{:<w$}  {:<g$}  {:<16}  {:>9}  {:<9}  last sent\n",
        "slot", "game", "state", "done", "goal"
    );
    for r in &ov.slots {
        let state = match &r.state {
            ConnState::Connecting => "connecting".to_owned(),
            ConnState::Connected => "connected".to_owned(),
            ConnState::Reconnecting { attempt, .. } => format!("reconnecting #{attempt}"),
            ConnState::Refused(why) => format!("refused: {}", why.join(",")),
            ConnState::WebTracker { .. } => "web tracker".to_owned(),
        };
        // ClientStatus values.
        let goal = match r.goal_status {
            None => "—",
            Some(5) => "connected",
            Some(10) => "ready",
            Some(20) => "playing",
            Some(30) => "goal",
            Some(_) => "unknown",
        };
        let sent = r.last_sent.map_or("—".into(), |t| {
            format!("{}s ago", now.saturating_sub(t) / 1000)
        });
        let done = format!("{}/{}", r.checked, r.total);
        out += &format!(
            "{:<w$}  {:<g$}  {state:<16}  {done:>9}  {goal:<9}  {sent}\n",
            r.name, r.game
        );
    }
    out
}

/// Handshake timings and reconnects, derived from successive snapshots: a handshake runs from the
/// runner start (first one, so it includes waiting for the 4-handshake gate) or the retry time
/// (later ones) until the slot shows `Connected`.
struct Stats {
    /// Per slot: state last seen and when its current attempt started (unix ms).
    slots: BTreeMap<String, (ConnState, u64)>,
    start: u64,
    handshakes: Vec<u64>,
    reconnects: usize,
}

impl Stats {
    fn new(start: u64) -> Self {
        Stats {
            slots: BTreeMap::new(),
            start,
            handshakes: Vec::new(),
            reconnects: 0,
        }
    }

    fn observe(&mut self, ov: &Overview, now: u64) {
        for r in &ov.slots {
            let (prev, since) = self
                .slots
                .entry(r.name.clone())
                .or_insert((ConnState::Connecting, self.start));
            if *prev == r.state {
                continue;
            }
            match r.state {
                ConnState::Connected => self.handshakes.push(now.saturating_sub(*since)),
                ConnState::Reconnecting { retry_at, .. } => {
                    self.reconnects += 1;
                    *since = retry_at;
                }
                _ => {}
            }
            *prev = r.state.clone();
        }
    }

    fn summary(&self, ov: &Overview) -> String {
        let count = |f: fn(&SlotRow) -> bool| ov.slots.iter().filter(|r| f(r)).count();
        let mut h = self.handshakes.clone();
        h.sort_unstable();
        let timing = match (h.get(h.len() / 2), h.last()) {
            (Some(p50), Some(max)) => format!("p50 {p50} ms, max {max} ms"),
            _ => "none".into(),
        };
        format!(
            "connections {} (mine {}, connected {}, refused {})\nhandshakes {}: {timing}\nreconnects {}",
            ov.slots.len(),
            count(|r| r.mine),
            count(|r| r.state == ConnState::Connected),
            count(|r| matches!(r.state, ConnState::Refused(_))),
            h.len(),
            self.reconnects,
        )
    }
}

fn overview(conn: &Conn, mine: &[String], secs: Option<u64>) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio: {e}"))?;
    rt.block_on(async {
        let p = room::probe(&conn.server, &conn.password, &conn.slot)
            .await
            .map_err(|e| format!("probe: {e:?}"))?;
        if let Some(m) = mine.iter().find(|m| !p.slots.iter().any(|s| &s.name == *m)) {
            return Err(format!("--mine: no player slot {m:?} in the room"));
        }
        println!(
            "seed {} team {}: {} player slots",
            p.seed_name,
            p.team,
            p.slots.len()
        );
        let room = Room {
            id: "dev".into(),
            name: "dev".into(),
            server: conn.server.clone(),
            has_password: !conn.password.is_empty(),
            known_slot: conn.slot.clone(),
            seed_name: p.seed_name,
            my_slots: mine.to_vec(),
            slots: p.slots,
            web_tracker: None,
            team: p.team,
        };
        let mut stats = Stats::new(now_ms());
        let runner = RoomRunner::start(
            &room,
            &conn.password,
            &cache_dir(&conn.cache_dir)?,
            Default::default(),
        );
        let mut changed = runner.subscribe();
        let mut alive = true;
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        let end = async {
            match secs {
                Some(s) => tokio::time::sleep(Duration::from_secs(s)).await,
                None => std::future::pending().await,
            }
        };
        let mut end = std::pin::pin!(end);
        loop {
            tokio::select! {
                () = end.as_mut() => break,
                _ = tick.tick() => println!("{}", table(&runner.snapshot(), now_ms())),
                r = changed.changed(), if alive => match r {
                    Ok(()) => stats.observe(&runner.snapshot(), now_ms()),
                    // Every slot task ended (all refused).
                    Err(_) => alive = false,
                },
            }
        }
        let last = runner.snapshot();
        runner.stop();
        stats.observe(&last, now_ms());
        println!("{}\n{}", table(&last, now_ms()), stats.summary(&last));
        Ok(())
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse_args(&args, std::env::var("AMETHYST_AP_PASSWORD").ok()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = match &cmd {
        Cmd::Connect(c) => connect(c),
        Cmd::DsSet(c, sets) => ds_set(c, sets),
        Cmd::Dump(d) => dump(d),
        Cmd::Expected(log) => expected(log),
        Cmd::UiCodes(dir, variant) => ui_codes(dir, variant),
        Cmd::ExpectedUi(log) => expected_ui(log),
        Cmd::Overview(c, mine, secs) => overview(c, mine, *secs),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn conn(password: &str) -> Conn {
        Conn {
            server: "localhost:38281".into(),
            slot: "Gravi_Emerald".into(),
            password: password.into(),
            cache_dir: None,
        }
    }

    #[test]
    fn parses_connect_and_password_sources() {
        let a = args("connect --server localhost:38281 --slot Gravi_Emerald");
        assert_eq!(parse_args(&a, None), Ok(Cmd::Connect(conn(""))));
        assert_eq!(
            parse_args(&a, Some("env".into())),
            Ok(Cmd::Connect(conn("env")))
        );
        let a = args("connect --password flag --server localhost:38281 --slot Gravi_Emerald");
        assert!(parse_args(&a, Some("env".into())).is_err());
        let a = args("connect --server localhost:38281 --slot Gravi_Emerald --cache-dir /x");
        let Ok(Cmd::Connect(c)) = parse_args(&a, None) else {
            panic!()
        };
        assert_eq!(c.cache_dir, Some(PathBuf::from("/x")));
    }

    #[test]
    fn parses_ds_set() {
        let a = args("ds-set --server localhost:38281 --slot Gravi_Emerald a_0_4=5 b=-1");
        assert_eq!(
            parse_args(&a, None),
            Ok(Cmd::DsSet(
                conn(""),
                vec![("a_0_4".into(), 5), ("b".into(), -1)]
            ))
        );
    }

    #[test]
    fn rejects_bad_args() {
        for bad in [
            "",
            "connect --slot X",
            "connect --server h:1",
            "connect --server h:1 --slot X k=1",
            "connect --server h:1 --slot X --bogus",
            "connect --server",
            "ds-set --server h:1 --slot X",
            "ds-set --server h:1 --slot X k",
            "ds-set --server h:1 --slot X k=x",
            "frob --server h:1 --slot X",
            "connect --server h:1 --slot X --slot Y",
            "connect --server h:1 --slot X --pack /p",
            "dump --server h:1 --slot X",
            "dump --pack /p --slot X",
            "dump --pack /p --server h:1 --slot X x",
            "dump --pack /p --server h:1 --slot X --datapackage d",
            "dump --pack /p --replay r",
            "dump --pack /p --replay r --datapackage d --server h:1",
            "dump --pack /p --replay r --datapackage d --record x",
            "dump --replay r --datapackage d",
            "expected",
            "expected a b",
            "expected a --server h:1",
            "expected-ui",
            "expected-ui a b",
            "ui-codes",
            "ui-codes --variant v",
            "ui-codes --pack /p x",
            "ui-codes --pack /p --server h:1",
        ] {
            assert!(parse_args(&args(bad), None).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_overview() {
        let a = args("overview --server localhost:38281 --slot Gravi_Emerald");
        assert_eq!(
            parse_args(&a, Some("env".into())),
            Ok(Cmd::Overview(conn("env"), vec![], None))
        );
        let a = args("overview --server localhost:38281 --slot Gravi_Emerald --mine A,B --for 120");
        assert_eq!(
            parse_args(&a, Some("env".into())),
            Ok(Cmd::Overview(
                conn("env"),
                vec!["A".into(), "B".into()],
                Some(120)
            ))
        );
        for bad in [
            "overview --server h:1",
            "overview --server h:1 --slot X --for soon",
            "overview --server h:1 --slot X --mine A,,B",
            "overview --server h:1 --slot X extra",
            "connect --server h:1 --slot X --mine A",
            "connect --server h:1 --slot X --for 5",
        ] {
            assert!(parse_args(&args(bad), None).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn errors_never_echo_the_password() {
        for bad in [
            "overview --password s3cr3t --server h:1",
            "overview --password s3cr3t --slot X",
            "overview --password s3cr3t --password s3cr3t --server h:1 --slot X",
            "connect --password s3cr3t --server h:1 --slot X --bogus",
        ] {
            let e = parse_args(&args(bad), None).unwrap_err();
            assert!(!e.contains("s3cr3t"), "{bad:?}: {e}");
        }
    }

    fn row(name: &str, state: ConnState) -> SlotRow {
        SlotRow {
            name: name.into(),
            game: "Pokemon Emerald".into(),
            mine: false,
            state,
            checked: 3,
            total: 10,
            goal_status: None,
            last_sent: None,
            logic: None,
            hint_points: None,
            hint_cost: None,
            stuck: false,
        }
    }

    fn ov(slots: Vec<SlotRow>) -> Overview {
        Overview {
            room_id: "dev".into(),
            runner: 1,
            seed_name: "S".into(),
            banner: None,
            notice: None,
            chat_slot: None,
            slots,
            hints: vec![],
        }
    }

    #[test]
    fn table_shows_counts_goal_and_last_sent() {
        let mut mine = row("Ann", ConnState::Connected);
        mine.mine = true;
        mine.goal_status = Some(30);
        mine.last_sent = Some(1_000);
        let t = table(
            &ov(vec![
                mine,
                row(
                    "Bob",
                    ConnState::Reconnecting {
                        attempt: 2,
                        retry_at: 0,
                    },
                ),
            ]),
            43_000,
        );
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 3, "{t}");
        for want in ["Ann", "connected", "3/10", "goal", "42s ago"] {
            assert!(lines[1].contains(want), "{want:?} in {t}");
        }
        for want in ["Bob", "reconnecting #2", "3/10"] {
            assert!(lines[2].contains(want), "{want:?} in {t}");
        }
    }

    #[test]
    fn stats_time_handshakes_and_count_reconnects() {
        let mut s = Stats::new(1_000);
        s.observe(
            &ov(vec![
                row("A", ConnState::Connecting),
                row("B", ConnState::Connecting),
            ]),
            1_100,
        );
        s.observe(
            &ov(vec![
                row("A", ConnState::Connected),
                row("B", ConnState::Connecting),
            ]),
            1_200,
        );
        s.observe(
            &ov(vec![
                row("A", ConnState::Connected),
                row("B", ConnState::Connected),
            ]),
            1_500,
        );
        // A drops, retries at 3_000 and is back at 3_050; the same Reconnecting seen twice counts once.
        let down = ConnState::Reconnecting {
            attempt: 0,
            retry_at: 3_000,
        };
        s.observe(
            &ov(vec![row("A", down.clone()), row("B", ConnState::Connected)]),
            2_000,
        );
        s.observe(
            &ov(vec![row("A", down), row("B", ConnState::Connected)]),
            2_500,
        );
        s.observe(
            &ov(vec![
                row("A", ConnState::Connected),
                row("B", ConnState::Connected),
            ]),
            3_050,
        );
        assert_eq!(s.reconnects, 1);
        let sum = s.summary(&ov(vec![
            row("A", ConnState::Connected),
            row("B", ConnState::Connected),
        ]));
        assert!(sum.contains("connections 2"), "{sum}");
        assert!(sum.contains("handshakes 3"), "{sum}");
        assert!(sum.contains("p50 200 ms"), "{sum}");
        assert!(sum.contains("max 500 ms"), "{sum}");
        assert!(sum.contains("reconnects 1"), "{sum}");
    }

    #[test]
    fn parses_dump_live_and_replay_and_expected() {
        let a = args(
            "dump --pack /p --server localhost:38281 --slot Gravi_Emerald --record x.jsonl \
             --record-datapackage dp.json",
        );
        assert_eq!(
            parse_args(&a, Some("env".into())),
            Ok(Cmd::Dump(Dump {
                pack: "/p".into(),
                variant: None,
                source: Source::Live {
                    conn: conn("env"),
                    record: Some("x.jsonl".into()),
                    record_datapackage: Some("dp.json".into()),
                },
            }))
        );
        let a = args("dump --pack /p --variant alt --replay x.jsonl --datapackage dp.json");
        assert_eq!(
            parse_args(&a, None),
            Ok(Cmd::Dump(Dump {
                pack: "/p".into(),
                variant: Some("alt".into()),
                source: Source::Replay {
                    frames: "x.jsonl".into(),
                    datapackage: "dp.json".into(),
                    cache_dir: None,
                },
            }))
        );
        assert_eq!(
            parse_args(&args("expected a.log"), None),
            Ok(Cmd::Expected("a.log".into()))
        );
        assert_eq!(
            parse_args(&args("expected-ui a.log"), None),
            Ok(Cmd::ExpectedUi("a.log".into()))
        );
        assert_eq!(
            parse_args(&args("ui-codes --pack /p --variant standard"), None),
            Ok(Cmd::UiCodes("/p".into(), Some("standard".into())))
        );
        assert_eq!(
            parse_args(&args("ui-codes --pack /p"), None),
            Ok(Cmd::UiCodes("/p".into(), None))
        );
    }
}
