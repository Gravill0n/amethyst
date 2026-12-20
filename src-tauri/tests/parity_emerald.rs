//! Emerald accessibility parity with PopTracker 0.35.4: each recorded point replays through
//! Session + PackEngine (no network) and every `LOCATION_MAPPING` code's level and available
//! count must equal `<point>.expected.json`.

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Instant;

use amethyst::dump::{Dump, replay};
use amethyst::engine::PackEngine;
use amethyst::pack::Pack;

const SHOWN: usize = 50;

/// `None` when equal, else the mismatch count plus the first [`SHOWN`] differing codes. A code
/// present on one side only is a mismatch (shown as `missing`).
fn diff_report(ours: &Dump, poptracker: &Dump) -> Option<String> {
    let show = |d: &Dump, code: &str| match d.sections.get(code) {
        Some(s) => serde_json::to_string(s).unwrap(),
        None => "missing".into(),
    };
    let codes: BTreeSet<&String> = ours
        .sections
        .keys()
        .chain(poptracker.sections.keys())
        .collect();
    let lines: Vec<String> = codes
        .into_iter()
        .filter(|c| ours.sections.get(*c) != poptracker.sections.get(*c))
        .map(|c| {
            format!(
                "{c}: ours {} vs poptracker {}",
                show(ours, c),
                show(poptracker, c)
            )
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut report = format!(
        "{} of {} codes differ",
        lines.len(),
        poptracker.sections.len()
    );
    for l in lines.iter().take(SHOWN) {
        report.push('\n');
        report.push_str(l);
    }
    if lines.len() > SHOWN {
        report.push_str(&format!("\n... and {} more", lines.len() - SHOWN));
    }
    Some(report)
}

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/emerald")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn parity(point: &str) {
    let dir = common::emerald_pack();
    let t = Instant::now();
    let engine = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
    // A fresh cache dir: the user's real data package cache is never read or written.
    let cache =
        std::env::temp_dir().join(format!("amethyst-parity-{}-{point}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let replayed = replay(
        &engine,
        &fixture(&format!("{point}.jsonl")),
        &fixture("datapackage.json"),
        &cache,
    );
    let _ = std::fs::remove_dir_all(&cache);
    replayed.unwrap();
    let ours = Dump::of(&engine).unwrap();
    let expected: Dump = serde_json::from_str(&fixture(&format!("{point}.expected.json"))).unwrap();
    println!(
        "parity {point}: {} codes in {:?}",
        expected.sections.len(),
        t.elapsed()
    );
    assert_eq!(engine.errors(), Vec::<String>::new(), "pack errors");
    if let Some(report) = diff_report(&ours, &expected) {
        panic!("{point}: {report}");
    }
}

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn parity_start() {
    parity("start");
}

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn parity_mid() {
    parity("mid");
}

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn parity_near_goal() {
    parity("near_goal");
}

#[test]
fn diff_report_lists_tampered_missing_and_extra_codes() {
    let expected: Dump = serde_json::from_str(&fixture("mid.expected.json")).unwrap();
    assert_eq!(diff_report(&expected, &expected), None);

    let mut ours = expected.clone();
    let (code, section) = ours
        .sections
        .iter_mut()
        .find_map(|(c, s)| s.as_mut().map(|s| (c.clone(), s)))
        .unwrap();
    let before = *section;
    section.available += 1;
    let dropped = ours.sections.keys().nth(1).unwrap().clone();
    ours.sections.remove(&dropped);
    ours.sections.insert("@Extra/Code".into(), None);

    let report = diff_report(&ours, &expected).unwrap();
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(
        lines[0],
        format!("3 of {} codes differ", expected.sections.len())
    );
    assert!(lines.contains(&"@Extra/Code: ours null vs poptracker missing"));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with(&format!("{dropped}: ours missing vs poptracker ")))
    );
    assert!(lines.contains(
        &format!(
            r#"{code}: ours {{"level":{},"available":{}}} vs poptracker {{"level":{},"available":{}}}"#,
            before.level,
            before.available + 1,
            before.level,
            before.available
        )
        .as_str()
    ));
}

#[test]
fn diff_report_shows_at_most_fifty_lines() {
    let expected: Dump = serde_json::from_str(&fixture("start.expected.json")).unwrap();
    let mut ours = expected.clone();
    ours.sections.clear();
    let report = diff_report(&ours, &expected).unwrap();
    let n = expected.sections.len();
    assert!(n > SHOWN);
    assert_eq!(report.lines().count(), 1 + SHOWN + 1);
    assert!(report.starts_with(&format!("{n} of {n} codes differ\n")));
    assert!(report.ends_with(&format!("... and {} more", n - SHOWN)));
}
