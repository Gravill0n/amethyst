//! Platinum accessibility parity with PopTracker 0.35.4 (slot P7, variant `standard`): same
//! replay and diff as `parity_emerald`, on the fixtures recorded per docs/m2-fixtures.md.

mod common;

fn parity(point: &str) -> Option<String> {
    let report = common::parity_report("platinum", &common::platinum_pack(), point);
    println!("{point}: {}", report.as_deref().unwrap_or("0 codes differ"));
    report
}

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn parity_start() {
    assert_eq!(parity("start"), None);
}

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn parity_mid() {
    assert_eq!(parity("mid"), None);
}

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn parity_near_goal() {
    assert_eq!(parity("near_goal"), None);
}

/// Pins compared by [`ui_parity`] (on the maps our UI shows), so a dropped map fails it.
const UI_PINS: usize = 2520;

fn ui_parity(point: &str) {
    let (report, pins) =
        common::ui_parity_report("platinum", &common::platinum_pack(), "standard", point);
    if let Some(report) = report {
        panic!("{point}: {report}");
    }
    assert_eq!(pins, UI_PINS, "{point}: pins compared");
}

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn ui_parity_start() {
    ui_parity("start");
}

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn ui_parity_mid() {
    ui_parity("mid");
}

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn ui_parity_near_goal() {
    ui_parity("near_goal");
}
