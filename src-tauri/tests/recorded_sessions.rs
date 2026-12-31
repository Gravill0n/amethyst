//! Guards the recorded sessions in `fixtures/` (docs/fixtures.md): each one replays through
//! `Session` alone, gives the progress it was recorded with, and holds nothing it must not.

use std::path::Path;

use amethyst::ap::protocol::GameData;
use amethyst::ap::session::Session;
use serde_json::Value;

/// The slots of the recorded multiworld: a recording of any other room fails here.
const NAMES: [&str; 9] = [
    "Gravi_Black",
    "Gravi_Black2",
    "Gravi_Celeste",
    "Gravi_Emerald",
    "Gravi_FireRed",
    "Gravi_HG",
    "Gravi_Plat",
    "Gravi_Sky",
    "Lena_Souls",
];

/// Nothing else is recorded: chat, hints and scouted locations tell what the others have.
const COMMANDS: [&str; 4] = ["RoomInfo", "Connected", "ReceivedItems", "Retrieved"];

/// Replays every point of `game`, recorded with these numbers of (checked locations, items).
fn check(game: &str, points: [(&str, usize, usize); 3]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(game);
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
    let packages: Value = serde_json::from_str(&read("datapackage.json")).unwrap();
    let packages = packages.as_object().unwrap();
    assert_eq!(packages.len(), 1, "{game}: only the slot's own game");
    let (name, package) = packages.iter().next().unwrap();
    let package: GameData = serde_json::from_value(package.clone()).unwrap();

    for (point, checked, items) in points {
        let frames = read(&format!("{point}.jsonl"));
        // The cache folder doesn't exist, and nothing is written to it.
        let mut session = Session::new("", "", "", dir.join("no-cache"));
        session.preload_datapackage(name, &package);
        for frame in frames.lines() {
            let packets = serde_json::from_str::<Vec<Value>>(frame).unwrap();
            for packet in &packets {
                let cmd = packet["cmd"].as_str().unwrap();
                assert!(COMMANDS.contains(&cmd), "{game} {point}: {cmd}");
                // `ap::slot` tells the replayed items by it: they get no arrival time.
                let replay = cmd != "ReceivedItems" || packets[0]["cmd"] == "Connected";
                assert!(replay, "{game} {point}: items apart from `Connected`");
                if cmd == "RoomInfo" {
                    assert_eq!(packet["password"], false, "{game} {point}");
                    let checksum = &packet["datapackage_checksums"][name];
                    assert_eq!(*checksum, package.checksum, "{game} {point}");
                }
                for (key, value) in packet["keys"].as_object().into_iter().flatten() {
                    let hints = key.starts_with("_read_hints_");
                    assert!(!hints || *value == Value::Array(vec![]), "{game} {point}");
                }
            }
            session.handle_frame(frame, |_, _| {}).unwrap();
        }

        let slot = session.slot().unwrap();
        assert_eq!(slot.game, *name);
        for known in (slot.players.iter().flat_map(|p| [&p.name, &p.alias]))
            .chain(slot.slot_info.values().map(|s| &s.name))
        {
            assert!(NAMES.contains(&known.as_str()), "{game} {point}: {known}");
        }
        assert_eq!(
            (slot.checked.len(), session.items().len()),
            (checked, items),
            "{game} {point}"
        );
        let names = session.names(name);
        for id in slot.checked.iter().chain(&slot.missing) {
            assert_ne!(names.location_name(*id), "Unknown", "{game} {point}: {id}");
        }
        for item in session.items().iter() {
            let id = item.item;
            assert_ne!(names.item_name(id), "Unknown", "{game} {point}: {id}");
        }
    }
}

#[test]
fn celeste_sessions_replay() {
    check(
        "celeste",
        [("start", 0, 1), ("mid", 25, 14), ("near_goal", 163, 106)],
    );
}

#[test]
fn emerald_sessions_replay() {
    check(
        "emerald",
        [("start", 0, 0), ("mid", 10, 12), ("near_goal", 160, 41)],
    );
}

#[test]
fn platinum_sessions_replay() {
    check(
        "platinum",
        [("start", 0, 0), ("mid", 23, 14), ("near_goal", 166, 69)],
    );
}
