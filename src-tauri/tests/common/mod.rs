// Each test binary uses its own subset of these helpers.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use amethyst::dump::{Dump, UiExpected, UiSection, replay};
use amethyst::engine::PackEngine;
use amethyst::lua::tracker;
use amethyst::pack::Pack;
use amethyst::packui::{build_state, build_ui};
use amethyst::slots::Overrides;
use serde_json::{Value, json};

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

/// Replays `tests/fixtures/<pack>/<point>.jsonl` on the pack at `dir` (`variant`), settles,
/// builds `PackUi` + `PackState` and diffs them against `<point>.ui.expected.json`
/// ([`ui_diff_report`]). Panics on pack script errors.
pub fn ui_parity_report(
    pack: &str,
    dir: &Path,
    variant: &str,
    point: &str,
) -> (Option<String>, usize) {
    let t = Instant::now();
    let p = Pack::open(dir).unwrap().with_variant(variant).unwrap();
    let engine = PackEngine::load(p.clone()).unwrap();
    replay_fixture(&engine, pack, point);
    engine.settle();
    assert_eq!(engine.errors(), Vec::<String>::new(), "pack errors");
    let expected: UiExpected =
        serde_json::from_str(&fixture(pack, &format!("{point}.ui.expected.json"))).unwrap();
    let ours = ui_of(&engine, &p, &expected);
    let maps: Vec<&String> = (ours.pins.as_ref().unwrap()["pins"].as_object())
        .map(|m| m.keys().collect())
        .unwrap_or_default();
    let theirs = &expected.pins.as_ref().unwrap()["pins"];
    let pins = (maps.iter())
        .map(|m| theirs[m.as_str()].as_array().map_or(0, Vec::len))
        .sum();
    println!(
        "ui parity {pack} {point}: {} sections, {} locations, {pins} pins on {} maps {maps:?} in {:?}",
        expected.ui.sections.len(),
        expected.ui.locations.len(),
        maps.len(),
        t.elapsed()
    );
    (ui_diff_report(&ours, &expected), pins)
}

/// Our side of `expected`, in its shape: its section and location IDs resolved like
/// `FindObjectForCode("@" .. id)` (a location ID `A/B` finds section `B` of `A` first), our
/// pins for the maps our `PackUi` shows, and the visibility of its pin dump's sections (the
/// first section with that full ID).
fn ui_of(engine: &PackEngine, pack: &Pack, expected: &UiExpected) -> UiExpected {
    let ui = build_ui(engine, pack.smooth(), &pack.disabled_filter());
    let state = build_state(engine, &ui, &Overrides::default());
    let locs = tracker::locations(engine.lua());
    let snap = engine.snapshot();
    let sections = (expected.ui.sections.keys())
        .map(|id| {
            let s = locs.find_section(id).map(|i| {
                let (available, level, _, highlight, _) = state.sections[i];
                let count = locs.sections[i].item_count;
                UiSection {
                    level,
                    available,
                    count,
                    highlight,
                }
            });
            (id.clone(), s)
        })
        .collect();
    let locations = (expected.ui.locations.keys())
        .map(|id| {
            let level = match locs.find_section(id) {
                Some(i) => Some(state.sections[i].1),
                None => {
                    (locs.find_location(id)).map(|l| snap.locations[&locs.locations[l].id] as i64)
                }
            };
            (id.clone(), level)
        })
        .collect();
    let pins: BTreeMap<&String, Vec<Value>> = (ui.pins.iter())
        .map(|(map, list)| {
            let states = list.iter().zip(&state.pins[map]);
            (
                map,
                states
                    .map(|(p, (s, h))| json!([p.location, s, h]))
                    .collect(),
            )
        })
        .collect();
    let dump = expected
        .pins
        .as_ref()
        .expect("no AMETHYST_PINS dump in the fixture");
    let visible: BTreeMap<&String, bool> = (dump["sections"].as_object().unwrap().keys())
        .filter_map(|id| {
            let i = locs.sections.iter().position(|s| &s.full_id == id)?;
            Some((id, state.sections[i].2))
        })
        .collect();
    UiExpected {
        ui: amethyst::dump::UiDump {
            sections,
            locations,
        },
        pins: Some(json!({"pins": pins, "sections": visible})),
    }
}

/// Every compared value of a UI dump by a readable key: `section <id>`, `location <id>`,
/// `pin <map>#<n>` (`[location, state, highlight]`), `visible <id>`. Pins only for `maps`.
fn ui_entries(d: &UiExpected, maps: &BTreeSet<String>) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (id, s) in &d.ui.sections {
        out.insert(format!("section {id}"), json!(s));
    }
    for (id, l) in &d.ui.locations {
        out.insert(format!("location {id}"), json!(l));
    }
    let Some(dump) = &d.pins else { return out };
    for (map, list) in dump["pins"].as_object().into_iter().flatten() {
        if maps.contains(map) {
            for (n, p) in list.as_array().into_iter().flatten().enumerate() {
                out.insert(format!("pin {map}#{n}"), p.clone());
            }
        }
    }
    for (id, v) in dump["sections"].as_object().into_iter().flatten() {
        out.insert(format!("visible {id}"), v.clone());
    }
    out
}

/// `None` when equal, else the mismatch count plus the first [`SHOWN`] differing entries
/// ([`ui_entries`]), as [`diff_report`]. Pins are compared on the maps `ours` has only.
pub fn ui_diff_report(ours: &UiExpected, poptracker: &UiExpected) -> Option<String> {
    let maps: BTreeSet<String> = (ours.pins.as_ref())
        .and_then(|p| p["pins"].as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let ours = ui_entries(ours, &maps);
    let theirs = ui_entries(poptracker, &maps);
    let show =
        |m: &BTreeMap<String, Value>, k: &str| m.get(k).map_or("missing".into(), Value::to_string);
    let keys: BTreeSet<&String> = ours.keys().chain(theirs.keys()).collect();
    let lines: Vec<String> = keys
        .into_iter()
        .filter(|k| ours.get(*k) != theirs.get(*k))
        .map(|k| {
            format!(
                "{k}: ours {} vs poptracker {}",
                show(&ours, k),
                show(&theirs, k)
            )
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut report = format!("{} of {} entries differ", lines.len(), theirs.len());
    for l in lines.iter().take(SHOWN) {
        report.push('\n');
        report.push_str(l);
    }
    if lines.len() > SHOWN {
        report.push_str(&format!("\n... and {} more", lines.len() - SHOWN));
    }
    Some(report)
}
