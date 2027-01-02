//! Developer CLI: looks at a room from a terminal and records the test fixtures.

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
use amethyst::room::{self, Overview, RoomRunner, SlotRow};
use amethyst::rooms::Room;
use serde_json::{Value, json};

const USAGE: &str = "amethyst-dev — look at a room from a terminal, record test fixtures

USAGE:
    amethyst-dev connect  --server HOST:PORT --slot NAME [--cache-dir DIR] [--record FILE.jsonl]
    amethyst-dev ds-set   --server HOST:PORT --slot NAME [--cache-dir DIR] KEY=INT...
    amethyst-dev overview --server HOST:PORT --slot NAME [--cache-dir DIR]
                          [--mine A,B] [--for SECS]

The password comes from AMETHYST_AP_PASSWORD (never a flag: it would show in process lists).
ws:// only, except overview (wss, then ws; wss only with a password).
connect prints what the slot received. --record writes the server's frames to FILE.jsonl, without its
data packages; that of the slot's game goes to datapackage.json beside it (docs/fixtures.md).
overview probes the room, connects every slot (--mine ones full, the others status-only), prints
a table every 10 s and, after --for SECS (default: until killed), a connection summary.
The data package cache defaults to $XDG_CACHE_HOME/amethyst/datapackage.";

const QUIET: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq)]
struct Conn {
    server: String,
    slot: String,
    password: String,
    cache_dir: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
enum Cmd {
    /// Connection and the file to record to.
    Connect(Conn, Option<PathBuf>),
    DsSet(Conn, Vec<(String, i64)>),
    /// Connection, your slots, run time in seconds.
    Overview(Conn, Vec<String>, Option<u64>),
}

const CONN_FLAGS: [&str; 3] = ["--server", "--slot", "--cache-dir"];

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
    let allowed: Vec<&str> = match cmd.as_str() {
        "connect" => [&CONN_FLAGS[..], &["--record"]].concat(),
        "ds-set" => CONN_FLAGS.to_vec(),
        "overview" => [&CONN_FLAGS[..], &["--mine", "--for"]].concat(),
        c => return Err(format!("unknown command {c:?}")),
    };
    if let Some(f) = flags.keys().find(|f| !allowed.contains(f)) {
        return Err(format!("unexpected argument {f:?}"));
    }
    let mut take = |f: &str| flags.remove(f);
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
    let conn = Conn {
        server: take("--server").ok_or("--server is required")?,
        slot: take("--slot").ok_or("--slot is required")?,
        password: env_password.unwrap_or_default(),
        cache_dir: take("--cache-dir").map(PathBuf::from),
    };
    match cmd.as_str() {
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
        _ => Ok(Cmd::Connect(conn, take("--record").map(PathBuf::from))),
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

/// Connects the slot and pumps until quiet, handing each server frame to `on_frame`.
fn open(conn: &Conn, mut on_frame: impl FnMut(&str)) -> Result<(Client, Session), String> {
    let mut session = Session::new(
        &conn.slot,
        &conn.password,
        &run_uuid(),
        cache_dir(&conn.cache_dir)?,
    );
    let mut client = Client::connect(&conn.server)?;
    client.run_frames_until_quiet(&mut session, QUIET, |s, frame| {
        on_frame(frame);
        s.handle_frame(frame, |_, _| {})
    })?;
    Ok((client, session))
}

fn connect(conn: &Conn, record: Option<&Path>) -> Result<(), String> {
    let mut recorded = String::new();
    let (client, session) = open(conn, |frame| {
        if let Some(line) = record_line(frame) {
            recorded += &line;
            recorded.push('\n');
        }
    })?;
    client.close();
    let s = session.slot().expect("pump returns Ok only once connected");
    println!("team {} slot {} game {:?}", s.team, s.slot, s.game);
    println!("received items: {}", session.items().len());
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
    if let Some(path) = record {
        let data = session
            .datapackage(&s.game)
            .ok_or("no data package for the slot's game")?;
        write(path, &recorded)?;
        write(
            &path.with_file_name("datapackage.json"),
            &json!({ &s.game: data }).to_string(),
        )?;
    }
    Ok(())
}

/// What `--record` keeps of a server frame: all but its `DataPackage` packets (`None` if nothing
/// is left). Unchanged frames are kept byte for byte.
fn record_line(frame: &str) -> Option<String> {
    let packets: Vec<Value> = serde_json::from_str(frame).ok()?;
    let is_dp = |p: &Value| p["cmd"] == "DataPackage";
    if !packets.iter().any(is_dp) && !frame.contains('\n') {
        return Some(frame.to_owned());
    }
    let kept: Vec<Value> = packets.into_iter().filter(|p| !is_dp(p)).collect();
    (!kept.is_empty()).then(|| Value::Array(kept).to_string())
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn ds_set(conn: &Conn, sets: &[(String, i64)]) -> Result<(), String> {
    let (mut client, mut session) = open(conn, |_| {})?;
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
            ConnState::Closed => "room closed".to_owned(),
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
        Cmd::Connect(c, record) => connect(c, record.as_deref()),
        Cmd::DsSet(c, sets) => ds_set(c, sets),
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
    use std::net::TcpListener;
    use std::thread;
    use tungstenite::Message;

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
        assert_eq!(parse_args(&a, None), Ok(Cmd::Connect(conn(""), None)));
        assert_eq!(
            parse_args(&a, Some("env".into())),
            Ok(Cmd::Connect(conn("env"), None))
        );
        let a = args("connect --password flag --server localhost:38281 --slot Gravi_Emerald");
        assert!(parse_args(&a, Some("env".into())).is_err());
        let a = args("connect --server localhost:38281 --slot Gravi_Emerald --cache-dir /x");
        let Ok(Cmd::Connect(c, None)) = parse_args(&a, None) else {
            panic!()
        };
        assert_eq!(c.cache_dir, Some(PathBuf::from("/x")));
        let a = args("connect --server localhost:38281 --slot Gravi_Emerald --record x.jsonl");
        assert_eq!(
            parse_args(&a, None),
            Ok(Cmd::Connect(conn(""), Some("x.jsonl".into())))
        );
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
            "connect --server h:1 --slot X --record",
            "ds-set --server h:1 --slot X k=1 --record x",
            "overview --server h:1 --slot X --record x",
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
            last_item: None,
            logic: None,
            lock: None,
            hint_points: None,
            hint_cost: None,
            stuck: false,
            revision: 0,
        }
    }

    fn ov(slots: Vec<SlotRow>) -> Overview {
        Overview {
            room_id: "dev".into(),
            room_name: "dev".into(),
            runner: 1,
            seed_name: "S".into(),
            banner: None,
            notice: None,
            closed: false,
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

    /// One connection: `RoomInfo`, then `replies` to each packet by its `cmd`.
    fn server(room_info: Value, replies: fn(&str) -> Value) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let mut ws = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            ws.send(Message::text(json!([room_info]).to_string()))
                .unwrap();
            while let Ok(Message::Text(t)) = ws.read() {
                for packet in serde_json::from_str::<Vec<Value>>(&t).unwrap() {
                    let reply = replies(packet["cmd"].as_str().unwrap());
                    ws.send(Message::text(reply.to_string())).unwrap();
                }
            }
        });
        addr
    }

    #[test]
    fn a_recording_replays_the_connection_without_the_password() {
        let room_info = json!({
            "cmd": "RoomInfo", "password": true, "games": ["Clique", "Other"], "tags": ["AP"],
            "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "generator_version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "permissions": {}, "hint_cost": 10, "location_check_points": 1,
            "datapackage_checksums": {"Archipelago": "a1", "Clique": "c1", "Other": "e1"},
            "seed_name": "1", "time": 1.5
        });
        let addr = server(room_info, |cmd| match cmd {
            "GetDataPackage" => json!([{"cmd": "DataPackage", "data": {"games": {
                "Archipelago": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "a1"},
                "Clique": {"item_name_to_id": {"Button": 13}, "location_name_to_id": {"Press": 1},
                    "checksum": "c1"},
                "Other": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "e1"}}}}]),
            "Connect" => json!([
                {"cmd": "Connected", "team": 0, "slot": 4,
                    "players": [{"team": 0, "slot": 4, "alias": "Ann", "name": "Ann"}],
                    "missing_locations": [2], "checked_locations": [1],
                    "slot_info": {"4": {"name": "Ann", "game": "Clique", "type": 1}},
                    "slot_data": {"z": 1, "a": 2}},
                {"cmd": "ReceivedItems", "index": 0,
                    "items": [{"item": 13, "location": 1, "player": 4, "flags": 1}]}
            ]),
            _ => panic!("{cmd}"),
        });
        let dir = std::env::temp_dir().join(format!("amethyst-dev-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let conn = Conn {
            server: addr,
            slot: "Ann".into(),
            password: "s3cr3t".into(),
            cache_dir: Some(dir.join("cache")),
        };
        connect(&conn, Some(&dir.join("start.jsonl"))).unwrap();
        let frames = fs::read_to_string(dir.join("start.jsonl")).unwrap();
        let package = fs::read_to_string(dir.join("datapackage.json")).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert!(!frames.contains("s3cr3t"));
        let cmds: Vec<Vec<Value>> = frames
            .lines()
            .map(|l| serde_json::from_str::<Vec<Value>>(l).unwrap())
            .map(|packets| packets.iter().map(|p| p["cmd"].clone()).collect())
            .collect();
        assert_eq!(cmds, [vec!["RoomInfo"], vec!["Connected", "ReceivedItems"]]);
        // Only the slot's own game.
        assert_eq!(
            serde_json::from_str::<Value>(&package).unwrap(),
            json!({"Clique": {"item_name_to_id": {"Button": 13},
                "location_name_to_id": {"Press": 1}, "checksum": "c1"}})
        );
        let mut replay = Session::new("", "", "", &dir);
        for line in frames.lines() {
            replay.handle_frame(line, |_, _| {}).unwrap();
        }
        let slot = replay.slot().unwrap();
        assert_eq!((slot.slot, slot.game.as_str()), (4, "Clique"));
        assert_eq!(slot.slot_data.to_string(), r#"{"z":1,"a":2}"#);
        assert_eq!(replay.items().len(), 1);
    }

    #[test]
    fn record_line_drops_datapackage_packets_only() {
        let room = r#"[{"cmd":"RoomInfo","time":1.25}]"#;
        assert_eq!(record_line(room).as_deref(), Some(room));
        assert_eq!(record_line(r#"[{"cmd":"DataPackage","data":{}}]"#), None);
        assert_eq!(
            record_line("[{\"cmd\":\"DataPackage\"},\n{\"cmd\":\"Bounced\"}]").as_deref(),
            Some(r#"[{"cmd":"Bounced"}]"#)
        );
    }
}
