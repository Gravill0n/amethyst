mod common;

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

#[test]
fn emerald_items_load_with_no_unsupported_types() {
    let Some(dir) = common::emerald_pack() else {
        return;
    };
    let lua = amethyst::lua::new_state().unwrap();
    amethyst::lua::tracker::install(&lua, Pack::open(&dir).unwrap()).unwrap();
    let (loaded, goal): (bool, i64) = lua
        .load(
            r#"
            local ok = true
            for _, f in ipairs({"events", "events_hosted", "hints", "items", "items_hosted", "pokemon", "settings"}) do
                ok = Tracker:AddItems("items/" .. f .. ".json") and ok
            end
            return ok, Tracker:ProviderCountForCode("goal_champion")
            "#,
        )
        .eval()
        .unwrap();
    assert!(loaded);
    assert_eq!(goal, 1, "Goal starts at stage 0 (Defeat Champion)");
    assert!(amethyst::lua::api_usage(&lua).unimplemented.is_empty());
}
