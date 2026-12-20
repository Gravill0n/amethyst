//! Guards the recorded Emerald fixtures without the pack: each point replays through
//! `Session` alone and must give the handler events the parity tests were recorded with.

use std::collections::BTreeMap;
use std::path::PathBuf;

use amethyst::ap::protocol::GameData;
use amethyst::ap::session::{HandlerEvent, Session};

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/emerald")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// (locations, items, retrieved) after replaying `point`; also checks Clear comes first and
/// no own-game name is "Unknown".
fn replay_counts(point: &str) -> (usize, usize, usize) {
    let games: BTreeMap<String, GameData> =
        serde_json::from_str(&fixture("datapackage.json")).unwrap();
    // A fresh cache dir: the user's real data package cache is never read or written.
    let cache =
        std::env::temp_dir().join(format!("amethyst-fixtures-{}-{point}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let mut session = Session::new("", "", "", &cache);
    for (game, data) in &games {
        session.preload_datapackage(game, data);
    }
    let mut events = Vec::new();
    let frames = fixture(&format!("{point}.jsonl"));
    let result: Result<(), String> = frames
        .lines()
        .filter(|l| !l.trim().is_empty())
        .try_for_each(|l| {
            session
                .handle_frame(l, |_, ev| events.push(ev.clone()))
                .map(drop)
        });
    let _ = std::fs::remove_dir_all(&cache);
    result.unwrap();

    assert!(
        matches!(events.first(), Some(HandlerEvent::Clear(_))),
        "{point}: first event is {:?}",
        events.first()
    );
    let mut counts = (0, 0, 0);
    for ev in &events {
        match ev {
            HandlerEvent::Location { id, name } => {
                assert_ne!(name, "Unknown", "{point}: location {id}");
                counts.0 += 1;
            }
            HandlerEvent::Item { id, name, .. } => {
                assert_ne!(name, "Unknown", "{point}: item {id}");
                counts.1 += 1;
            }
            HandlerEvent::Retrieved { .. } => counts.2 += 1,
            _ => {}
        }
    }
    counts
}

#[test]
fn start_fixture_events() {
    assert_eq!(replay_counts("start"), (0, 0, 4));
}

#[test]
fn mid_fixture_events() {
    assert_eq!(replay_counts("mid"), (10, 12, 4));
}

#[test]
fn near_goal_fixture_events() {
    assert_eq!(replay_counts("near_goal"), (160, 41, 4));
}
