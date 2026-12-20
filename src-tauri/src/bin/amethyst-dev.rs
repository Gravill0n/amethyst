//! Developer CLI for the M0 PopTracker compat spike.

use std::collections::BTreeMap;
use std::hash::BuildHasher;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use amethyst::ap::protocol::{ClientMessage, DataStorageOperation, Set};
use amethyst::ap::session::{HandlerEvent, Session};
use amethyst::ap::ws::Client;
use serde_json::json;

const USAGE: &str = "amethyst-dev — M0 PopTracker compat spike

USAGE:
    amethyst-dev connect --server HOST:PORT --slot NAME [--password P] [--cache-dir DIR]
    amethyst-dev ds-set  --server HOST:PORT --slot NAME [--password P] [--cache-dir DIR] KEY=INT...

The password may also come from AMETHYST_AP_PASSWORD. ws:// only.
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
    Connect(Conn),
    DsSet(Conn, Vec<(String, i64)>),
}

/// `env_password` is `AMETHYST_AP_PASSWORD`; `--password` wins over it.
fn parse_args(args: &[String], env_password: Option<String>) -> Result<Cmd, String> {
    let (cmd, rest) = args.split_first().ok_or("missing command")?;
    let (mut server, mut slot, mut password, mut cache_dir) = (None, None, env_password, None);
    let mut sets = Vec::new();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--server" => server = Some(value()?),
            "--slot" => slot = Some(value()?),
            "--password" => password = Some(value()?),
            "--cache-dir" => cache_dir = Some(PathBuf::from(value()?)),
            a if cmd == "ds-set" && !a.starts_with("--") => {
                let (k, v) = a
                    .split_once('=')
                    .ok_or(format!("expected KEY=INT, got {a:?}"))?;
                let v = v
                    .parse()
                    .map_err(|_| format!("{k}: not an integer: {v:?}"))?;
                sets.push((k.to_owned(), v));
            }
            a => return Err(format!("unexpected argument {a:?}")),
        }
    }
    let conn = Conn {
        server: server.ok_or("--server is required")?,
        slot: slot.ok_or("--slot is required")?,
        password: password.unwrap_or_default(),
        cache_dir,
    };
    match cmd.as_str() {
        "connect" => Ok(Cmd::Connect(conn)),
        "ds-set" if sets.is_empty() => Err("ds-set needs at least one KEY=INT".into()),
        "ds-set" => Ok(Cmd::DsSet(conn, sets)),
        c => Err(format!("unknown command {c:?}")),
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

/// Connects the slot and pumps until quiet; counts received items.
fn open(conn: &Conn) -> Result<(Client, Session, usize), String> {
    let cache_dir = match &conn.cache_dir {
        Some(d) => d.clone(),
        None => default_cache_dir()?,
    };
    let mut session = Session::new(&conn.slot, &conn.password, &run_uuid(), cache_dir);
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
        ] {
            assert!(parse_args(&args(bad), None).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn uuid_is_16_hex() {
        let u = run_uuid();
        assert_eq!(u.len(), 16);
        assert!(u.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(u, run_uuid());
    }
}
