// Each test binary uses its own subset of these helpers.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use amethyst::dump::{Dump, replay};
use amethyst::engine::PackEngine;
use amethyst::pack::Pack;

/// Emerald 2.1.1 pack (dir or .zip) from `AMETHYST_EMERALD_PACK`. Panics when unset: the tests that
/// call this are `#[ignore]`d, so they only run when asked for (`-- --include-ignored`).
pub fn emerald_pack() -> PathBuf {
    std::env::var_os("AMETHYST_EMERALD_PACK")
        .map(PathBuf::from)
        .expect("set AMETHYST_EMERALD_PACK=<Emerald 2.1.1 dir or .zip> to run the pack tests")
}

/// Platinum 2.2.1 pack (dir or .zip) from `AMETHYST_PLATINUM_PACK`; see [`emerald_pack`].
pub fn platinum_pack() -> PathBuf {
    std::env::var_os("AMETHYST_PLATINUM_PACK")
        .map(PathBuf::from)
        .expect("set AMETHYST_PLATINUM_PACK=<Platinum 2.2.1 dir or .zip> to run the pack tests")
}

/// Celeste (Open World) 2.1.3 pack (dir or .zip) from `AMETHYST_CELESTE_PACK`; see [`emerald_pack`].
pub fn celeste_pack() -> PathBuf {
    std::env::var_os("AMETHYST_CELESTE_PACK")
        .map(PathBuf::from)
        .expect("set AMETHYST_CELESTE_PACK=<Celeste 2.1.3 dir or .zip> to run the pack tests")
}

pub const SHOWN: usize = 50;

/// `None` when equal, else the mismatch count plus the first [`SHOWN`] differing codes. A code
/// present on one side only is a mismatch (shown as `missing`).
pub fn diff_report(ours: &Dump, poptracker: &Dump) -> Option<String> {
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

/// `tests/fixtures/<pack>/<name>` as text.
pub fn fixture(pack: &str, name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(pack)
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Replays `tests/fixtures/<pack>/<point>.jsonl` through Session + PackEngine (no network) on
/// the pack at `dir` and diffs every `LOCATION_MAPPING` code against `<point>.expected.json`
/// ([`diff_report`]). Panics on pack script errors.
pub fn parity_report(pack: &str, dir: &Path, point: &str) -> Option<String> {
    let t = Instant::now();
    let engine = PackEngine::load(Pack::open(dir).unwrap()).unwrap();
    replay_fixture(&engine, pack, point);
    let ours = Dump::of(&engine).unwrap();
    let expected: Dump =
        serde_json::from_str(&fixture(pack, &format!("{point}.expected.json"))).unwrap();
    println!(
        "parity {pack} {point}: {} codes in {:?}",
        expected.sections.len(),
        t.elapsed()
    );
    assert_eq!(engine.errors(), Vec::<String>::new(), "pack errors");
    diff_report(&ours, &expected)
}

/// Replays `tests/fixtures/<pack>/<point>.jsonl` into `engine` (Session, no network).
pub fn replay_fixture(engine: &PackEngine, pack: &str, point: &str) {
    // A fresh cache dir: the user's real data package cache is never read or written.
    let cache = std::env::temp_dir().join(format!(
        "amethyst-parity-{}-{pack}-{point}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&cache);
    let replayed = replay(
        engine,
        &fixture(pack, &format!("{point}.jsonl")),
        &fixture(pack, "datapackage.json"),
        &cache,
    );
    let _ = std::fs::remove_dir_all(&cache);
    replayed.unwrap();
}
