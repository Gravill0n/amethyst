//! The helper through the real Archipelago in `AMETHYST_ARCHIPELAGO` (AppImage or launcher).
//! Universal Tracker is copied from the user's installed worlds; everything Archipelago writes goes to
//! a scratch folder. Run with `-- --ignored --nocapture --test-threads=1`.
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use amethyst::archipelago;
use serde_json::Value;

fn launcher() -> PathBuf {
    std::env::var_os("AMETHYST_ARCHIPELAGO")
        .map(PathBuf::from)
        .expect("set AMETHYST_ARCHIPELAGO=<AppImage or launcher> to run the real helper tests")
}

/// Kills every process of the helper when a test ends early: the launcher is a grandchild.
struct Group(Child);

impl Drop for Group {
    fn drop(&mut self) {
        let group = format!("-{}", self.0.id());
        let _ = Command::new("kill").args(["-KILL", "--", &group]).output();
        let _ = self.0.wait();
    }
}

/// An empty home for Archipelago, with the tracker and our helper in its worlds folder.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("tmp")).unwrap();
    let worlds = dir.join("data/Archipelago/worlds");
    fs::create_dir_all(&worlds).unwrap();
    let installed = std::env::home_dir()
        .unwrap()
        .join(".local/share/Archipelago/worlds");
    fs::copy(
        installed.join("tracker.apworld"),
        worlds.join("tracker.apworld"),
    )
    .unwrap();
    archipelago::install(&worlds).unwrap();
    dir
}

/// Every variable that says where Archipelago writes, inside `dir`.
fn vars(dir: &Path) -> Vec<(OsString, OsString)> {
    let mut vars = vec![("PATH".into(), std::env::var_os("PATH").unwrap())];
    for (name, folder) in [
        ("HOME", "home"),
        ("TMPDIR", "tmp"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_RUNTIME_DIR", "run"),
    ] {
        vars.push((name.into(), dir.join(folder).into()));
    }
    vars
}

/// What is left of the helper: its processes, then what is in its temp folder (mounts are there too).
fn left(group: u32, tmp: &Path) -> Vec<String> {
    let ps = Command::new("ps")
        .args(["-eo", "pgid=,stat=,args="])
        .output()
        .unwrap();
    let processes = String::from_utf8_lossy(&ps.stdout);
    let tmp_name = tmp.to_str().unwrap();
    let mut left: Vec<String> = (processes.lines())
        .filter(|l| {
            let mut words = l.split_whitespace();
            let ours = words.next() == Some(&group.to_string()) || l.contains(tmp_name);
            ours && !words.next().is_some_and(|stat| stat.starts_with('Z'))
        })
        .map(str::to_string)
        .collect();
    let files = fs::read_dir(tmp).unwrap();
    left.extend(files.map(|f| f.unwrap().path().display().to_string()));
    left
}

#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
fn says_hello_and_leaves_nothing_behind() {
    let dir = scratch("real-helper-hello");
    let tmp = dir.join("tmp");
    let started = Instant::now();
    let mut command = archipelago::command(&launcher(), vars(&dir));
    let mut helper = Group(command.process_group(0).spawn().unwrap());
    let group = helper.0.id();

    // Read in a thread: without our component, the launcher stays open and says nothing more.
    let stdout = BufReader::new(helper.0.stdout.take().unwrap());
    let (line, lines) = mpsc::channel();
    thread::spawn(move || {
        stdout
            .lines()
            .map_while(Result::ok)
            .try_for_each(|l| line.send(l))
    });
    let deadline = started + Duration::from_secs(90);
    let hello: Value = loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        let line = lines.recv_timeout(wait).expect("no hello");
        println!("{line}");
        // Archipelago logs on stdout before the helper starts.
        if let Ok(hello) = serde_json::from_str(&line) {
            break hello;
        }
    };
    println!("hello after {:?}", started.elapsed());
    assert_eq!(hello["op"], "hello");
    for program in ["archipelago", "tracker"] {
        assert!(hello["versions"][program].is_string(), "{hello}");
    }

    drop(helper.0.stdin.take());
    let ended = Instant::now();
    loop {
        // Also reaps our child once it has ended.
        let exited = helper.0.try_wait().unwrap().is_some();
        let left = left(group, &tmp);
        if exited && left.is_empty() {
            break;
        }
        assert!(ended.elapsed() < Duration::from_secs(5), "left: {left:#?}");
        thread::sleep(Duration::from_millis(50));
    }
    println!("nothing left after {:?}", ended.elapsed());
    fs::remove_dir_all(&dir).unwrap();
}
