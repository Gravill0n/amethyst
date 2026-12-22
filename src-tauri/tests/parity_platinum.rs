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

/// Pins the diffs found when recording; Task 10 fixes them and asserts `None` here.
#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn parity_near_goal() {
    let report = parity("near_goal").expect("near_goal diffs are fixed: assert None");
    let codes: Vec<&str> = report
        .lines()
        .skip(1)
        .map(|l| l.split(": ours ").next().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            "@Sandgem Town/Lab - First Item from Prof Oak",
            "@Sandgem Town/Lab - Item from Prof Rowan (After Regional Dex)",
        ]
    );
}
