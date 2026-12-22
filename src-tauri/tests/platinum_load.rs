mod common;

use amethyst::engine::PackEngine;
use amethyst::pack::Pack;

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn platinum_opens_as_standard_ap_variant() {
    let pack = Pack::open(&common::platinum_pack()).unwrap();
    assert_eq!(pack.manifest.package_uid, "pokemon_platinum_ap");
    assert_eq!(pack.variant, "standard");
    assert!(pack.matches_game("Pokemon Platinum"));
}

/// The pack's own `scripts/init.lua` runs and its logic evaluates without touching an
/// unimplemented API. `--nocapture` shows the API usage table (init + one evaluation of every
/// access rule, no AP connection).
#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn platinum_init_runs_without_unimplemented_apis() {
    let engine = PackEngine::load(Pack::open(&common::platinum_pack()).unwrap()).unwrap();
    let snap = engine.snapshot();
    let usage = engine.api_usage();
    println!("API usage (Platinum init + logic):\n{usage}");
    assert_eq!(engine.errors(), Vec::<String>::new());
    assert_eq!(usage.unimplemented.len(), 0, "{:?}", usage.unimplemented);
    assert!(amethyst::lua::tracker::layouts(engine.lua()).contains_key("tracker_default"));
    assert!(!snap.sections.is_empty());
}
