mod common;

use std::collections::BTreeMap;

use amethyst::engine::PackEngine;
use amethyst::pack::Pack;

#[test]
fn emerald_opens_with_three_ap_variants() {
    let Some(dir) = common::emerald_pack() else {
        return;
    };
    let pack = Pack::open(&dir).unwrap();
    assert_eq!(pack.manifest.package_uid, "ap_emerald");
    let ap = pack.manifest.variants.iter().filter(|v| v.is_ap()).count();
    assert_eq!(ap, 3);
    assert_eq!(pack.variant, "standard");
    assert!(pack.matches_game("Pokemon Emerald"));
}

/// The pack's own `scripts/init.lua` loads everything and registers its watches, and
/// its logic evaluates. `--nocapture` shows the API usage table (ROADMAP M0 "Also
/// measure") of init plus one evaluation of every access rule, with no AP connection.
#[test]
fn emerald_init_runs_without_errors() {
    let Some(dir) = common::emerald_pack() else {
        return;
    };
    let engine = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
    let snap = engine.snapshot();
    println!("API usage (Emerald init + logic):\n{}", engine.api_usage());
    assert_eq!(engine.errors(), Vec::<String>::new());
    assert!(
        snap.sections.len() >= 909,
        "{} sections",
        snap.sections.len()
    );
    let (watches, goal): (usize, i64) = engine
        .lua()
        .load(r#"return #HOSTED_ITEMS * 2 + 1, Tracker:ProviderCountForCode("goal_champion")"#)
        .eval()
        .unwrap();
    assert_eq!(engine.watch_count(), watches, "initialize_watch_items()");
    assert_eq!(goal, 1, "Goal starts at stage 0 (Defeat Champion)");
}

/// Every `@` code of `LOCATION_MAPPING` (what the PopTracker dump reads) finds a
/// section, and that section is in the snapshot with the same state.
#[test]
fn emerald_every_mapped_code_is_in_the_snapshot() {
    let Some(dir) = common::emerald_pack() else {
        return;
    };
    let engine = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
    // code -> FullID of what FindObjectForCode finds
    let codes: BTreeMap<String, String> = engine
        .lua()
        .load(
            r#"
            local out = {}
            for _, codes in pairs(LOCATION_MAPPING) do
                for _, code in ipairs(codes) do
                    if code:sub(1, 1) == "@" then
                        local s = Tracker:FindObjectForCode(code)
                        out[code] = s and s.FullID or ""
                    end
                end
            end
            return out
            "#,
        )
        .eval()
        .unwrap();
    assert_eq!(codes.len(), 909);
    let snap = engine.snapshot();
    for (code, full_id) in &codes {
        let state = engine.section_for_code(code);
        assert!(state.is_some(), "{code} finds no section");
        assert_eq!(snap.sections.get(full_id).copied(), state, "{code}");
    }
    assert_eq!(engine.errors(), Vec::<String>::new());
}
