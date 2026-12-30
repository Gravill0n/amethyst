//! The helper through the real Archipelago in `AMETHYST_ARCHIPELAGO` (AppImage or launcher).
//! Universal Tracker is copied from the user's installed worlds; everything Archipelago writes goes to
//! a scratch folder. Run with `-- --ignored --nocapture --test-threads=1`.
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::ops::Deref;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use amethyst::archipelago;
use amethyst::helper::{self, Report, SlotInfo, State};
use serde_json::{Value, json};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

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

/// An empty home for Archipelago, removed when the test ends: it may hold copies of the user's YAMLs.
struct Scratch(PathBuf);

impl Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let removed = fs::remove_dir_all(&self.0);
        if !thread::panicking() {
            removed.unwrap();
        }
    }
}

/// The user's own Archipelago folder, only read.
fn installed() -> PathBuf {
    std::env::home_dir()
        .unwrap()
        .join(".local/share/Archipelago")
}

impl Scratch {
    /// With the tracker, our helper, the invented games and the user's `apworlds` in its worlds folder.
    fn new(name: &str, apworlds: &[&str]) -> Scratch {
        let dir = Scratch(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name));
        let _ = fs::remove_dir_all(&*dir);
        fs::create_dir_all(dir.join("tmp")).unwrap();
        fs::create_dir_all(dir.players()).unwrap();
        let worlds = dir.join("data/Archipelago/worlds");
        fs::create_dir_all(&worlds).unwrap();
        for file in [&["tracker.apworld"], apworlds].concat() {
            fs::copy(installed().join("worlds").join(file), worlds.join(file)).unwrap();
        }
        archipelago::install(&worlds).unwrap();
        dir.write_games("");
        dir
    }

    /// The invented games, their file ending with `more`.
    fn write_games(&self, more: &str) {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("amethyst_games/__init__.py", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(include_bytes!("helper_world.py")).unwrap();
        zip.write_all(more.as_bytes()).unwrap();
        let games = zip.finish().unwrap().into_inner();
        let worlds = self.join("data/Archipelago/worlds");
        fs::write(worlds.join("amethyst_games.apworld"), games).unwrap();
    }

    fn players(&self) -> PathBuf {
        self.join("data/Archipelago/Players")
    }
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

/// A started helper that has said hello.
struct Helper {
    group: Group,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    hello: Value,
}

impl Helper {
    fn start(dir: &Scratch) -> Helper {
        let started = Instant::now();
        let mut command = archipelago::command(&launcher(), vars(dir));
        // Archipelago logs lines of the YAMLs there: not for the test's output.
        command.stderr(fs::File::create(dir.join("stderr")).unwrap());
        let mut group = Group(command.process_group(0).spawn().unwrap());
        // Read in a thread: without our component, the launcher stays open and says nothing more.
        let stdout = BufReader::new(group.0.stdout.take().unwrap());
        let (line, lines) = mpsc::channel();
        thread::spawn(move || {
            stdout
                .lines()
                .map_while(Result::ok)
                .try_for_each(|l| line.send(l))
        });
        let stdin = group.0.stdin.take();
        let mut helper = Helper {
            group,
            stdin,
            lines,
            hello: Value::Null,
        };
        helper.hello = helper.answer(Duration::from_secs(90));
        println!("hello after {:?}", started.elapsed());
        helper
    }

    /// The next JSON line: Archipelago logs on stdout before the helper starts.
    fn answer(&self, limit: Duration) -> Value {
        let deadline = Instant::now() + limit;
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            let line = self.lines.recv_timeout(wait).expect("no answer");
            if let Ok(answer) = serde_json::from_str(&line) {
                break answer;
            }
        }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    fn ask(&mut self, message: &Value) -> Value {
        self.send(&message.to_string());
        let answer = self.answer(Duration::from_secs(30));
        assert_eq!(answer["slot"], message["slot"]);
        answer
    }

    /// Closes stdin, then waits until nothing is left.
    fn end(mut self, dir: &Scratch) {
        drop(self.stdin.take());
        let ended = Instant::now();
        loop {
            // Also reaps our child once it has ended.
            let exited = self.group.0.try_wait().unwrap().is_some();
            let left = left(self.group.0.id(), &dir.join("tmp"));
            if exited && left.is_empty() {
                break;
            }
            assert!(ended.elapsed() < Duration::from_secs(5), "left: {left:#?}");
            thread::sleep(Duration::from_millis(50));
        }
        println!("nothing left after {:?}", ended.elapsed());
    }
}

/// `load` for an invented game. Its slot's own folder is `<dir>/yamls/<slot>`.
fn load(dir: &Scratch, slot: &str, game: &str, name: &str, slot_data: Value) -> Value {
    json!({
        "op": "load", "slot": slot, "game": game, "number": 2, "name": name, "team": 0,
        "slot_data": slot_data, "yaml_dir": dir.join("yamls").join(slot),
    })
}

/// `update` for the invented games, whose locations are 1 and 2.
fn update(slot: &str, items: &[u32]) -> Value {
    let items: Vec<_> = items.iter().map(|item| json!([item, -1, 1, 1])).collect();
    json!({"op": "update", "slot": slot, "rev": [1, items.len()], "items": items, "locations": [1, 2]})
}

#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
fn says_hello_and_leaves_nothing_behind() {
    let dir = Scratch::new("real-helper-hello", &[]);
    let helper = Helper::start(&dir);
    assert_eq!(helper.hello["op"], "hello");
    for program in ["archipelago", "tracker"] {
        assert!(helper.hello["versions"][program].is_string());
    }
    helper.end(&dir);
}

/// A recorded point of a slot: its `Connected`, its items and all its locations.
fn recorded(game: &str, point: &str) -> (Value, Vec<Value>, Vec<Value>) {
    let path = format!(
        "{}/tests/fixtures/{game}/{point}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let session = fs::read_to_string(path).unwrap();
    let commands: Vec<Value> = (session.lines())
        .flat_map(|line| serde_json::from_str::<Vec<Value>>(line).unwrap())
        .collect();
    let connected = commands.iter().find(|c| c["cmd"] == "Connected").unwrap();
    let locations = ["missing_locations", "checked_locations"]
        .iter()
        .flat_map(|list| connected[list].as_array().unwrap().clone())
        .collect();
    let items = (commands.iter().filter(|c| c["cmd"] == "ReceivedItems"))
        .flat_map(|c| c["items"].as_array().unwrap())
        .map(|i| json!([i["item"], i["location"], i["player"], i["flags"]]))
        .collect();
    (connected.clone(), items, locations)
}

/// `each` times every item of a recorded game.
fn every_item(game: &str, each: usize) -> Vec<Value> {
    let path = format!(
        "{}/tests/fixtures/{game}/datapackage.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let packages: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let name = &recorded(game, "start").0;
    let name = &name["slot_info"][name["slot"].to_string()]["game"];
    let ids = packages[name.as_str().unwrap()]["item_name_to_id"].as_object();
    (ids.unwrap().values())
        .flat_map(|id| std::iter::repeat_n(json!([id, -1, 1, 1]), each))
        .collect()
}

/// The spec's nine counts, from one process, the games in turn.
#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO and the user's apworlds and Emerald YAML"]
fn recorded_slots_have_the_measured_logic() {
    let dir = Scratch::new(
        "real-helper-recorded",
        &[
            "pokemon_emerald.apworld",
            "pokemon_platinum.apworld",
            "celeste_open_world.apworld",
        ],
    );
    for file in fs::read_dir(installed().join("Players")).unwrap() {
        let file = file.unwrap();
        if file.file_type().unwrap().is_file() {
            fs::copy(file.path(), dir.players().join(file.file_name())).unwrap();
        }
    }
    let games = ["emerald", "platinum", "celeste"];
    let mut helper = Helper::start(&dir);
    for game in games {
        let (connected, _, locations) = recorded(game, "start");
        let info = &connected["slot_info"][connected["slot"].to_string()];
        let started = Instant::now();
        let loaded = helper.ask(&json!({
            "op": "load", "slot": game, "game": info["game"], "number": connected["slot"],
            "name": info["name"], "team": connected["team"], "slot_data": connected["slot_data"],
            "yaml_dir": dir.join("yamls").join(game),
        }));
        let took = started.elapsed();
        assert_eq!(loaded["op"], "loaded", "{game}: {}", loaded["why"]);
        let regions = loaded["regions"].as_object().unwrap();
        let version = loaded["world_version"].as_str().unwrap();
        println!("{game} {version}: {} regions in {took:?}", regions.len());
        let placed: Vec<&Value> = (regions.values())
            .flat_map(|ids| ids.as_array().unwrap())
            .collect();
        assert!(locations.iter().all(|l| placed.contains(&l)), "{game}");
        assert_eq!(loaded["yaml_digest"].is_string(), game == "emerald");
        assert_eq!(loaded["restores_options"], game != "emerald");
    }
    for (point, counts) in [
        ("start", [79, 33, 29]),
        ("near_goal", [568, 34, 51]),
        ("mid", [423, 34, 29]),
    ] {
        for (game, count) in games.into_iter().zip(counts) {
            let (_, items, locations) = recorded(game, point);
            let rev = json!([1, items.len()]);
            let message = json!({
                "op": "update", "slot": game, "rev": rev, "items": items, "locations": locations,
            });
            let started = Instant::now();
            let logic = helper.ask(&message);
            let took = started.elapsed();
            assert_eq!(logic["op"], "logic", "{game} {point}: {}", logic["why"]);
            let in_logic = logic["in_logic"].as_array().unwrap().len();
            println!(
                "{game} {point}: {in_logic}, goal {}, {took:?}",
                logic["goal"]
            );
            assert_eq!(in_logic, count, "{game} {point}");
            assert_eq!(logic["goal"], false);
            assert_eq!(logic["rev"], rev);
        }
    }
    // With enough of every item, the goal is in logic. Some goals count an item, so one of each isn't
    // enough.
    for (game, each) in games.into_iter().zip([30, 30, 200]) {
        let (_, _, locations) = recorded(game, "start");
        let message = json!({
            "op": "update", "slot": game, "rev": [2, 0], "items": every_item(game, each),
            "locations": locations,
        });
        let started = Instant::now();
        let logic = helper.ask(&message);
        println!("{game} with {each} of every item: {:?}", started.elapsed());
        assert_eq!(logic["op"], "logic", "{game}: {}", logic["why"]);
        assert_eq!(logic["goal"], true, "{game}");
        let in_logic = logic["in_logic"].as_array().unwrap().len();
        println!("{game}: {in_logic} of {} in logic", locations.len());
    }
    helper.end(&dir);
}

#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
fn a_failure_stays_with_its_slot() {
    let dir = Scratch::new("real-helper-failures", &[]);
    let mut helper = Helper::start(&dir);
    let tiny = |slot, slot_data| load(&dir, slot, "Amethyst Tiny", "Tester", slot_data);
    let mut loaded = helper.ask(&tiny("good", json!({})));
    loaded.as_object_mut().unwrap().remove("world_version");
    let expected = json!({
        "op": "loaded", "slot": "good", "regions": {"Menu": [1, 2]}, "yaml_digest": null,
        "restores_options": true,
    });
    assert_eq!(loaded, expected);
    let mut check = |message: Value, why: &str, detail: Option<&str>| {
        let failed = helper.ask(&message);
        assert_eq!(failed["op"], "failed", "{failed}");
        assert_eq!(failed["why"], why, "{failed}");
        match detail {
            Some(text) => assert!(failed["detail"].as_str().unwrap().contains(text)),
            None => assert!(failed.get("detail").is_none(), "{failed}"),
        }
        let logic = helper.ask(&update("good", &[]));
        assert_eq!(logic["in_logic"], json!([1]), "{logic}");
    };
    let game = |game| load(&dir, "other", game, "Tester", json!({}));
    check(game("No Such Game"), "no_apworld", None);
    check(game("Amethyst Disabled"), "disabled", None);
    check(game("Amethyst Yaml"), "needs_yaml", None);
    let broken = tiny("other", json!({"broken": true}));
    check(broken, "generator", Some("the options are broken"));
    let unread = tiny("other", json!({"unread": true}));
    check(unread, "generator", Some("the slot data is broken"));
    let refused = tiny("other", json!({"refused": true}));
    check(refused, "generator", Some("the options are refused"));
    check(tiny("other", json!({"exits": true})), "crash", Some("Exit"));
    // A slot that failed to load has no logic, even if it had before.
    check(update("other", &[]), "crash", Some("KeyError"));
    check(
        json!({"op": "load", "slot": "other"}),
        "crash",
        Some("game"),
    );
    check(update("good", &[2]), "crash", Some("the rule is broken"));
    // An item that only another version of the apworld has.
    check(
        update("good", &[99]),
        "generator",
        Some("Your datapackage is incorrect, please correct the apworld for Amethyst Tiny"),
    );
    assert!(!format!("{}", helper.ask(&update("good", &[99]))).contains("Traceback"));

    for line in ["nonsense", "[]", "{}", r#"{"op": "sing", "slot": "good"}"#] {
        helper.send(line);
    }
    let logic =
        json!({"op": "logic", "slot": "good", "rev": [1, 1], "in_logic": [1, 2], "goal": true});
    assert_eq!(helper.ask(&update("good", &[1])), logic);
    helper.end(&dir);
}

#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
fn a_slot_uses_its_own_yaml() {
    let dir = Scratch::new("real-helper-yaml", &[]);
    let yaml = |name: &str, chests: &str| {
        format!("name: {name}\ngame: Amethyst Yaml\nAmethyst Yaml:\n  chests: {chests}\n")
    };
    let players = dir.players();
    let several = [
        yaml("Other", "1"),
        yaml("Tester{number}", "3"),
        "name: Tester2\ngame: Amethyst Tiny\nAmethyst Tiny: {}\n".into(),
    ];
    fs::write(players.join("several.yaml"), several.join("---\n")).unwrap();
    let weighted = "name: {Weighted: 1, Never: 0}\ngame: {Amethyst Tiny: 5, Amethyst Yaml: 1}\n\
        quantity: 2\nAmethyst Tiny: {}\nAmethyst Yaml: {chests: 4}\n";
    fs::write(players.join("weighted.yaml"), weighted).unwrap();
    fs::write(players.join("twin1.yaml"), yaml("Twin", "1")).unwrap();
    fs::write(players.join("twin2.yaml"), yaml("Twin", "2")).unwrap();
    fs::write(players.join("same1.yaml"), yaml("Same", "random")).unwrap();
    fs::write(players.join("same2.yaml"), yaml("Same", "random")).unwrap();
    fs::write(players.join("braces.yaml"), yaml("\"{{number}}\"", "6")).unwrap();
    fs::write(players.join("broken.yaml"), [0xff, 0x00]).unwrap();

    let mut helper = Helper::start(&dir);
    let slot = |name| load(&dir, name, "Amethyst Yaml", name, json!({}));
    let picked = |name, file: &Path| {
        let mut message = slot(name);
        message["yaml"] = json!(file);
        message
    };
    let copies = |name: &str| -> Vec<String> {
        (fs::read_dir(dir.join("yamls").join(name))
            .into_iter()
            .flatten())
        .map(|f| fs::read_to_string(f.unwrap().path()).unwrap())
        .collect()
    };
    let room = |loaded: &Value| {
        assert_eq!(loaded["op"], "loaded", "{loaded}");
        assert_eq!(loaded["yaml_digest"].as_str().unwrap().len(), 64);
        assert_eq!(loaded["restores_options"], false);
        let regions = loaded["regions"].as_object().unwrap();
        regions.keys().next().unwrap().clone()
    };

    // Found in `Players`: only the slot's document is copied.
    let found = helper.ask(&slot("Tester2"));
    assert_eq!(room(&found), "Room 3");
    let copy = copies("Tester2");
    assert_eq!(copy.len(), 1);
    assert!(!copy[0].contains("Other") && !copy[0].contains("Tiny"));
    assert_eq!(room(&helper.ask(&slot("Weighted"))), "Room 4");
    assert_eq!(room(&helper.ask(&slot("{number}"))), "Room 6");
    let twin = helper.ask(&slot("Twin"));
    assert_eq!(
        (&twin["why"], &twin["detail"]),
        (&json!("needs_yaml"), &json!("several"))
    );
    assert_eq!(copies("Twin"), [""; 0]);
    // `Players` is read again at each load.
    fs::remove_file(players.join("twin1.yaml")).unwrap();
    assert_eq!(room(&helper.ask(&slot("Twin"))), "Room 2");
    // A "random" option gives the same checks at each start.
    let random = helper.ask(&slot("Same"));
    room(&random);
    assert_eq!(helper.ask(&slot("Same")), random);

    // The copy stays the slot's YAML, whatever happens in `Players`.
    fs::remove_file(players.join("several.yaml")).unwrap();
    assert_eq!(helper.ask(&slot("Tester2")), found);

    // A refused file changes nothing.
    let file = dir.join("picked.yaml");
    let tiny = "name: Tester2\ngame: Amethyst Tiny\nAmethyst Tiny: {}\n";
    for (content, detail) in [
        (yaml("Other", "5").as_bytes(), "wrong_name"),
        (tiny.as_bytes(), "wrong_game"),
        (b"name: [", "unreadable"),
        (&[0xff, 0x00], "unreadable"),
        (&vec![b'#'; (1 << 20) + 1], "too_large"),
    ] {
        fs::write(&file, content).unwrap();
        let refused = helper.ask(&picked("Tester2", &file));
        assert_eq!(refused["why"], "bad_yaml", "{refused}");
        assert_eq!(refused["detail"], detail, "{refused}");
        assert_eq!(copies("Tester2"), copy);
    }
    std::os::unix::fs::symlink("nowhere", dir.join("link.yaml")).unwrap();
    for path in ["missing.yaml", "link.yaml", "yamls"] {
        let refused = helper.ask(&picked("Tester2", &dir.join(path)));
        assert_eq!(refused["detail"], "unreadable", "{path}: {refused}");
    }
    // Neither does a good one that can't be saved.
    fs::write(&file, yaml("Tester2", "5")).unwrap();
    let folder = dir.join("yamls/Tester2");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    let unsaved = helper.ask(&picked("Tester2", &file));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        (&unsaved["why"], &unsaved["detail"]),
        (&json!("bad_yaml"), &json!("not_saved"))
    );
    assert_eq!(copies("Tester2"), copy);
    assert_eq!(helper.ask(&slot("Tester2")), found);

    // A good one replaces the copy, though the slot data is the same.
    let replaced = helper.ask(&picked("Tester2", &file));
    assert_eq!(room(&replaced), "Room 5");
    assert_ne!(replaced["yaml_digest"], found["yaml_digest"]);
    fs::remove_file(&file).unwrap();
    assert_eq!(helper.ask(&slot("Tester2")), replaced);

    // Also for a world that the tracker generates again from slot data.
    let restored = |chests, slot_data| {
        let yaml = yaml("Tester", chests).replace("Amethyst Yaml", "Amethyst Restored");
        fs::write(&file, yaml).unwrap();
        let mut message = load(&dir, "restored", "Amethyst Restored", "Tester", slot_data);
        message["yaml"] = json!(file);
        message
    };
    for (chests, room) in [("7", "Room 7"), ("8", "Room 8")] {
        let loaded = helper.ask(&restored(chests, json!({"seed": 1})));
        assert_eq!(loaded["restores_options"], true, "{loaded}");
        assert_eq!(loaded["regions"], json!({room: [1]}));
    }
    let unread = helper.ask(&restored("8", json!({"unread": true})));
    assert_eq!(unread["why"], "generator", "{unread}");
    helper.end(&dir);
}

/// The app compares two logics only if they come from the same world, and most games here have no
/// version of their own.
#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
fn a_replaced_apworld_has_another_version() {
    let dir = Scratch::new("real-helper-replaced", &[]);
    let version = || {
        let mut helper = Helper::start(&dir);
        let mut versions = ["first", "second"].map(|slot| {
            let loaded = helper.ask(&load(&dir, slot, "Amethyst Tiny", "Tester", json!({})));
            loaded["world_version"].as_str().unwrap().to_owned()
        });
        assert_eq!(versions[0], versions[1]);
        helper.end(&dir);
        std::mem::take(&mut versions[0])
    };
    let first = version();
    let digest = first.strip_prefix("0.0.0+").expect(&first);
    assert_eq!(digest.len(), 12);
    assert_eq!(version(), first);
    dir.write_games("# newer");
    let newer = version();
    assert!(newer.starts_with("0.0.0+") && newer != first, "{newer}");

    // Archipelago has some worlds as folders, without a file to look at.
    let yaml = "name: Tester\ngame: Meritous\nMeritous: {}\n";
    fs::write(dir.players().join("folder.yaml"), yaml).unwrap();
    let mut helper = Helper::start(&dir);
    let loaded = helper.ask(&load(&dir, "folder", "Meritous", "Tester", json!({})));
    assert_eq!(loaded["world_version"], "1.0.0");
    helper.end(&dir);
}

/// `Players` may hold the files of other people.
#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
fn a_hostile_yaml_is_refused_and_harms_nothing() {
    let dir = Scratch::new("real-helper-hostile", &[]);
    let yaml = |name: &str, more: &str| {
        format!("name: {name}\ngame: Amethyst Yaml\nAmethyst Yaml: {{chests: 3}}\n{more}")
    };
    let nested = |depth: usize| format!("x: {}{}\n", "[".repeat(depth), "]".repeat(depth));
    // Each level holds the one before it ten times.
    let mut bomb = "a0: &a0 [x]\n".to_owned();
    for i in 1..=9 {
        let ten = vec![format!("*a{}", i - 1); 10].join(", ");
        bomb += &format!("a{i}: &a{i} [{ten}]\n");
    }
    let long = format!(
        "a: &a {}\nb: [{}]\n",
        "x".repeat(500_000),
        vec!["*a"; 1000].join(", ")
    );
    fs::write(
        dir.players().join("deep.yaml"),
        yaml("Tester", &nested(200_000)),
    )
    .unwrap();
    fs::write(dir.players().join("bomb.yaml"), yaml("Tester", &bomb)).unwrap();
    fs::write(dir.players().join("good.yaml"), yaml("Tester", "")).unwrap();

    let mut helper = Helper::start(&dir);
    let found = helper.ask(&load(&dir, "found", "Amethyst Yaml", "Tester", json!({})));
    assert_eq!(found["op"], "loaded", "{found}");
    let file = dir.join("picked.yaml");
    let mut pick = |name: &str, text: String| {
        fs::write(&file, text).unwrap();
        let mut message = load(&dir, "picked", "Amethyst Yaml", name, json!({}));
        message["yaml"] = json!(file);
        let answer = helper.ask(&message);
        let detail = answer["detail"].as_str();
        detail.or(answer["op"].as_str()).unwrap().to_owned()
    };
    // The document is a level itself.
    assert_eq!(pick("Tester", yaml("Tester", &nested(99))), "loaded");
    let recursive = "x: &x [*x]\n".to_owned();
    for more in [nested(100), nested(200_000), bomb, long, recursive] {
        let start = more[..more.len().min(40)].to_owned();
        assert_eq!(
            pick("Tester", yaml("Tester", &more)),
            "unreadable",
            "{start}"
        );
    }
    let shared = "a: &a {k: x}\nb: [*a, *a]\n";
    assert_eq!(pick("Tester", yaml("Tester", shared)), "loaded");

    // Slot 2 would be the player "2" of all these.
    assert_eq!(pick("2", yaml("'{number}'", "")), "loaded");
    for name in ["'{number:>1000000000}'", "'{number!s}'", "'%number%{x:>9}'"] {
        assert_eq!(pick("2", yaml(name, "")), "wrong_name", "{name}");
    }
    let long = "x".repeat(1000);
    assert_eq!(pick(&long[..16], yaml(&long, "")), "wrong_name");
    assert_eq!(pick(&long[..16], yaml(&long[..100], "")), "loaded");
    let mut others = yaml("Other", "") + "---\n" + &yaml("Tester", "");
    others = others.replace("Tester\ngame: Amethyst Yaml", "Tester\ngame: Amethyst Tiny");
    assert_eq!(pick("Tester", others), "wrong_game");
    helper.end(&dir);
}

#[test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
fn a_looping_game_ends_with_stdin() {
    let dir = Scratch::new("real-helper-loop", &[]);
    let mut helper = Helper::start(&dir);
    helper.send(
        &load(
            &dir,
            "a",
            "Amethyst Tiny",
            "Tester",
            json!({"endless": true}),
        )
        .to_string(),
    );
    let silent = helper.lines.recv_timeout(Duration::from_secs(3));
    assert!(silent.is_err(), "{silent:?}");
    drop(helper.stdin.take());
    let ended = Instant::now();
    // The temp files of Archipelago stay in this case.
    while helper.group.0.try_wait().unwrap().is_none() {
        assert!(ended.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(50));
    }
    println!("gone after {:?}", ended.elapsed());
}

/// The process group of the helper that this test process started.
fn started_group() -> Option<u32> {
    let ps = Command::new("ps")
        .args(["--ppid", &std::process::id().to_string()])
        .args(["-o", "pgid=,stat=,args="])
        .output()
        .unwrap();
    let children = String::from_utf8_lossy(&ps.stdout);
    let mut helpers = (children.lines())
        .map(str::trim_start)
        .filter(|l| l.contains("Amethyst Helper") && !l.contains(" Z"));
    helpers.next()?.split_whitespace().next()?.parse().ok()
}

/// The app's own side: a killed helper is replaced, and a dropped one leaves nothing.
#[tokio::test]
#[ignore = "needs AMETHYST_ARCHIPELAGO"]
async fn a_killed_helper_gives_its_logic_again() {
    let dir = Scratch::new("real-helper-killed", &[]);
    let vars = vars(&dir);
    let helper = helper::Helper::new(move || Ok(archipelago::command(&launcher(), vars.clone())));
    let slot = helper.slot("Tester");
    slot.send(State {
        info: Arc::new(SlotInfo {
            game: "Amethyst Tiny".into(),
            number: 2,
            team: 0,
            slot_data: json!({}),
            yaml_dir: dir.join("yamls"),
        }),
        epoch: 1,
        items: Arc::default(),
        locations: Arc::new([1, 2].into()),
    });
    let mut reports = slot.reports();
    let limit = Duration::from_secs(60);
    let first = tokio::time::timeout(limit, reports.wait_for(|r| *r != Report::Loading)).await;
    let first = first.unwrap().unwrap().clone();
    let Report::Ready { in_logic, .. } = &first else {
        panic!("{first:?}")
    };
    assert_eq!(**in_logic, [1].into());

    let killed = started_group().unwrap();
    let status = Command::new("kill")
        .args(["-KILL", "--", &format!("-{killed}")])
        .status();
    assert!(status.unwrap().success());
    let again = Instant::now();
    tokio::time::timeout(limit, reports.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*reports.borrow_and_update(), first);
    println!("logic again after {:?}", again.elapsed());

    let group = started_group().unwrap();
    assert_ne!(group, killed);
    drop((slot, helper));
    let ended = Instant::now();
    while reports.changed().await.is_ok() {}
    // A killed launcher can't remove its temp files, but its processes and mounts must go.
    let gone = |group| {
        let left = left(group, &dir.join("tmp"));
        left.iter().all(|l| l.ends_with(".pem"))
    };
    while !(gone(group) && gone(killed)) {
        assert!(ended.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    println!("nothing left after {:?}", ended.elapsed());
}
