//! What Amethyst does with its helpers when it exits. Alone in its test program: it ends them all.
#![cfg(target_os = "linux")]

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use amethyst::helper::{self, Helper, Report, SlotInfo, State};
use serde_json::Value;

/// The IDs of the fake helpers that log in `log`.
fn processes(log: &str) -> Vec<String> {
    let ps = Command::new("ps")
        .args(["-eo", "stat=,pid=,args="])
        .output()
        .unwrap();
    (String::from_utf8_lossy(&ps.stdout).lines())
        .filter(|l| l.contains(log) && !l.starts_with('Z'))
        .map(|l| l.split_whitespace().nth(1).unwrap().to_owned())
        .collect()
}

/// The runtime has one thread, which this test never gives back after the exit: so no task has a part
/// in it, as when Tauri ends the process.
#[tokio::test]
async fn exit_kills_every_helper_at_once_and_none_starts_again() {
    let log = std::env::temp_dir().join(format!("amethyst-exit-{}", std::process::id()));
    let path = log.to_str().unwrap().to_owned();
    // Ignores the end of its stdin, with a child.
    let start = |path: String| {
        Helper::new(move || {
            let mut command = Command::new("python3");
            command
                .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_helper.py"))
                .args([&path, "stubborn"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            Ok(command)
        })
    };
    let state = State {
        info: Arc::new(SlotInfo {
            game: "Plain".into(),
            number: 1,
            team: 0,
            slot_data: Value::Null,
            yaml_dir: "/yamls/slot".into(),
        }),
        epoch: 1,
        items: Arc::default(),
        locations: Arc::default(),
    };
    // One in use, and one of a room that was just closed.
    let (used, closed) = (start(path.clone()), start(path.clone()));
    let slots = [used.slot("Alice"), closed.slot("Alice")];
    for slot in &slots {
        slot.send(state.clone());
        let mut reports = slot.reports();
        let ready = reports.wait_for(|r| matches!(r, Report::Ready { .. }));
        let ready = tokio::time::timeout(Duration::from_secs(10), ready).await;
        ready.expect("timed out").expect("helper ended");
    }
    let [slot, closing] = slots;
    drop((closing, closed));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(processes(&path).len(), 4);

    helper::kill_all();
    let killed = Instant::now();
    while !processes(&path).is_empty() {
        assert!(killed.elapsed() < Duration::from_secs(2), "still there");
        std::thread::sleep(Duration::from_millis(10));
    }

    // The task sees it end, and must not replace it.
    let mut reports = slot.reports();
    let failed = reports.wait_for(|r| matches!(r, Report::Failed { .. }));
    let failed = tokio::time::timeout(Duration::from_secs(10), failed).await;
    failed.expect("timed out").expect("helper ended");
    assert_eq!(processes(&path), [""; 0]);
    let _ = std::fs::remove_file(log);
}
