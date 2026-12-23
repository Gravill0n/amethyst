//! Emerald accessibility parity with PopTracker 0.35.4: each recorded point replays through
//! Session + PackEngine (no network) and every `LOCATION_MAPPING` code's level and available
//! count must equal `<point>.expected.json`.

mod common;

use amethyst::dump::{Dump, UiExpected};
use common::{SHOWN, diff_report, fixture, ui_diff_report};
use serde_json::json;

fn parity(point: &str) {
    if let Some(report) = common::parity_report("emerald", &common::emerald_pack(), point) {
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

/// Pins compared by [`ui_parity`] (on the maps our UI shows), so a dropped map fails it.
const UI_PINS: usize = 2959;

fn ui_parity(point: &str) {
    let (report, pins) =
        common::ui_parity_report("emerald", &common::emerald_pack(), "standard", point);
    if let Some(report) = report {
        panic!("{point}: {report}");
    }
    assert_eq!(pins, UI_PINS, "{point}: pins compared");
}

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn ui_parity_start() {
    ui_parity("start");
}

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn ui_parity_mid() {
    ui_parity("mid");
}

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn ui_parity_near_goal() {
    ui_parity("near_goal");
}

#[test]
fn diff_report_lists_tampered_missing_and_extra_codes() {
    let expected: Dump = serde_json::from_str(&fixture("emerald", "mid.expected.json")).unwrap();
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
    let expected: Dump = serde_json::from_str(&fixture("emerald", "start.expected.json")).unwrap();
    let mut ours = expected.clone();
    ours.sections.clear();
    let report = diff_report(&ours, &expected).unwrap();
    let n = expected.sections.len();
    assert!(n > SHOWN);
    assert_eq!(report.lines().count(), 1 + SHOWN + 1);
    assert!(report.starts_with(&format!("{n} of {n} codes differ\n")));
    assert!(report.ends_with(&format!("... and {} more", n - SHOWN)));
}

#[test]
fn ui_diff_report_names_the_map_location_and_both_pin_values() {
    let expected: UiExpected =
        serde_json::from_str(&fixture("emerald", "mid.ui.expected.json")).unwrap();
    assert_eq!(ui_diff_report(&expected, &expected), None);

    let mut ours = expected.clone();
    let pin = &mut ours.pins.as_mut().unwrap()["pins"]["rt_104"][3];
    let before = pin.clone();
    pin[1] = json!(if before[1] == json!(1) { 2 } else { 1 });
    let after = pin.clone();

    let report = ui_diff_report(&ours, &expected).unwrap();
    let lines: Vec<&str> = report.lines().collect();
    assert!(lines[0].starts_with("1 of "), "{report}");
    assert_eq!(
        lines[1],
        format!("pin rt_104#3: ours {after} vs poptracker {before}")
    );
    assert!(lines[1].contains(before[0].as_str().unwrap()));
}
