mod common;

use std::time::Instant;

use amethyst::engine::PackEngine;
use amethyst::pack::Pack;

#[test]
#[ignore = "needs AMETHYST_CELESTE_PACK"]
fn celeste_opens_as_map_tracker_variant() {
    let pack = Pack::open(&common::celeste_pack()).unwrap();
    assert_eq!(pack.manifest.package_uid, "celeste_poptracker");
    assert_eq!(pack.variant, "map_tracker");
    assert!(pack.matches_game("Celeste (Open World)"));
}

/// The pack's own `scripts/init.lua` runs, then autotracking (the `PopVersion`-gated AP
/// handlers and the `RunScriptAsync` path) replays each recorded point, all without touching
/// an unimplemented API. `--nocapture` shows the API usage table plus the load time and the
/// evaluation time per point: Celeste is the M2 stress test (~745 `^$CanAccess` rules).
#[test]
#[ignore = "needs AMETHYST_CELESTE_PACK"]
fn celeste_init_and_autotracking_run_without_unimplemented_apis() {
    for point in ["start", "mid", "near_goal"] {
        let t = Instant::now();
        let engine = PackEngine::load(Pack::open(&common::celeste_pack()).unwrap()).unwrap();
        let load = t.elapsed();
        let t = Instant::now();
        assert!(!engine.snapshot().sections.is_empty());
        let first_eval = t.elapsed();
        let t = Instant::now();
        common::replay_fixture(&engine, "celeste", point);
        let replay = t.elapsed();
        let t = Instant::now();
        engine.settle();
        engine.snapshot();
        let eval = t.elapsed();
        println!(
            "Celeste {point}: load {load:?}, first eval {first_eval:?}, \
             AP handlers {replay:?}, settle + eval {eval:?}"
        );
        let usage = engine.api_usage();
        if point == "near_goal" {
            println!("API usage (Celeste init + autotracking + logic):\n{usage}");
        }
        assert_eq!(engine.errors(), Vec::<String>::new(), "{point}");
        assert!(amethyst::lua::tracker::layouts(engine.lua()).contains_key("tracker_default"));
        assert_eq!(
            usage.unimplemented.len(),
            0,
            "{point}: {:?}",
            usage.unimplemented
        );
    }
}
