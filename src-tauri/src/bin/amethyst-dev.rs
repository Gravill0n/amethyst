//! Developer CLI for the M0 PopTracker compat spike.

use std::collections::BTreeMap;
use std::fs;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use amethyst::ap::protocol::{ClientMessage, DataStorageOperation, Set};
use amethyst::ap::session::{HandlerEvent, Session};
use amethyst::ap::ws::Client;
use amethyst::dump;
use amethyst::engine::PackEngine;
use amethyst::pack::Pack;
use serde_json::json;

const USAGE: &str = "amethyst-dev — M0 PopTracker compat spike

USAGE:
    amethyst-dev connect --server HOST:PORT --slot NAME [--password P] [--cache-dir DIR]
    amethyst-dev ds-set  --server HOST:PORT --slot NAME [--password P] [--cache-dir DIR] KEY=INT...
    amethyst-dev dump    --pack DIR [--variant UID] --server HOST:PORT --slot NAME [--password P]
                         [--cache-dir DIR] [--record OUT.jsonl] [--record-datapackage OUT.json]
    amethyst-dev dump    --pack DIR [--variant UID] --replay IN.jsonl --datapackage IN.json
                         [--cache-dir DIR]
    amethyst-dev expected POPTRACKER.LOG

The password may also come from AMETHYST_AP_PASSWORD. ws:// only.
The data package cache defaults to $XDG_CACHE_HOME/amethyst/datapackage.
dump/expected print {\"sections\": {\"@code\": {\"level\", \"available\"} | null}} on stdout;
dump prints the pack's API usage on stderr. --record writes inbound frames only.";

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
}

const CONN_FLAGS: [&str; 4] = ["--server", "--slot", "--password", "--cache-dir"];
const LIVE_FLAGS: [&str; 2] = ["--record", "--record-datapackage"];
const REPLAY_FLAGS: [&str; 2] = ["--replay", "--datapackage"];

/// `env_password` is `AMETHYST_AP_PASSWORD`; `--password` wins over it.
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
        "dump" if replay => [&REPLAY_FLAGS[..], &["--pack", "--variant", "--cache-dir"]].concat(),
        "dump" => [&CONN_FLAGS[..], &LIVE_FLAGS, &["--pack", "--variant"]].concat(),
        "expected" => vec![],
        c => return Err(format!("unknown command {c:?}")),
    };
    if let Some(f) = flags.keys().find(|f| !allowed.contains(f)) {
        return Err(format!("unexpected argument {f:?}"));
    }
    let mut take = |f: &str| flags.remove(f);
    let path = |v: Option<String>| v.map(PathBuf::from);
    if cmd == "expected" {
        return match positional[..] {
            [log] => Ok(Cmd::Expected(log.into())),
            _ => Err("expected needs exactly one LOG".into()),
        };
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
        password: take("--password").or(env_password).unwrap_or_default(),
        cache_dir: path(take("--cache-dir")),
    };
    match cmd.as_str() {
        "connect" => Ok(Cmd::Connect(conn)),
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

/// 16 hex chars, different per run. `RandomState` is randomly keyed per process.
fn run_uuid() -> String {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{:016x}",
        std::hash::RandomState::new().hash_one((now, std::process::id()))
    )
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

fn dump(d: &Dump) -> Result<(), String> {
    let mut pack =
        Pack::open(&d.pack).map_err(|e| format!("open pack {}: {e}", d.pack.display()))?;
    if let Some(v) = &d.variant {
        pack = pack.with_variant(v).map_err(|e| e.to_string())?;
    }
    let engine = PackEngine::load(pack).map_err(|e| format!("lua: {e}"))?;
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
        assert_eq!(
            parse_args(&a, Some("env".into())),
            Ok(Cmd::Connect(conn("flag")))
        );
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
        ] {
            assert!(parse_args(&args(bad), None).is_err(), "{bad:?}");
        }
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
    }

    #[test]
    fn uuid_is_16_hex() {
        let u = run_uuid();
        assert_eq!(u.len(), 16);
        assert!(u.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(u, run_uuid());
    }
}
