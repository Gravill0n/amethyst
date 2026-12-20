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

/// Loads every locations file through the pack's own `scripts/locations.lua`, then
/// runs only `location_mapping.lua` (data, no API calls) to read `LOCATION_MAPPING`
/// without the full pack init (T7).
#[test]
fn emerald_locations_load_and_every_mapped_code_resolves() {
    let Some(dir) = common::emerald_pack() else {
        return;
    };
    let pack = Pack::open(&dir).unwrap();
    let lua = amethyst::lua::new_state().unwrap();
    amethyst::lua::tracker::install(&lua, pack.clone()).unwrap();
    // Wraps AddLocations to collect its results.
    let wrap = |src: String| {
        format!(
            "local add, ok = Tracker.AddLocations, true\n\
             Tracker.AddLocations = function(t, f) ok = add(t, f) and ok end\n\
             {src}\nreturn ok"
        )
    };
    let loaded: bool = lua
        .load(wrap(pack.read_text("scripts/locations.lua").unwrap()))
        .eval()
        .unwrap();
    assert!(loaded);
    lua.load(
        pack.read_text("scripts/autotracking/location_mapping.lua")
            .unwrap(),
    )
    .exec()
    .unwrap();
    let (total, missing): (i64, Vec<String>) = lua
        .load(
            r#"
            local seen, total, missing = {}, 0, {}
            for _, codes in pairs(LOCATION_MAPPING) do
                for _, code in ipairs(codes) do
                    if code:sub(1, 1) == "@" and not seen[code] then
                        seen[code] = true
                        total = total + 1
                        local s = Tracker:FindObjectForCode(code)
                        if not (s and s.FullID and s.ChestCount >= 1) then
                            table.insert(missing, code)
                        end
                    end
                end
            end
            return total, missing
            "#,
        )
        .eval()
        .unwrap();
    assert_eq!(total, 909);
    assert!(missing.is_empty(), "unresolved: {missing:?}");
    assert!(amethyst::lua::api_usage(&lua).unimplemented.is_empty());
}

/// Loads items, locations and the logic scripts (definitions only, no full init),
/// then reads `.AccessibilityLevel` of every mapped section. Levels are not checked
/// here (parity fixtures do that); only that evaluation runs without errors.
#[test]
fn emerald_mapped_sections_evaluate() {
    let Some(dir) = common::emerald_pack() else {
        return;
    };
    let pack = Pack::open(&dir).unwrap();
    let lua = amethyst::lua::new_state().unwrap();
    amethyst::lua::tracker::install(&lua, pack.clone()).unwrap();
    for script in [
        "scripts/items.lua",
        "scripts/locations.lua",
        "scripts/utils.lua",
        "scripts/logic.lua",
        "scripts/autotracking/location_mapping.lua",
    ] {
        lua.load(pack.read_text(script).unwrap()).exec().unwrap();
    }
    let (total, levels): (i64, Vec<i64>) = lua
        .load(
            r#"
            local seen, total, levels = {}, 0, {}
            for _, codes in pairs(LOCATION_MAPPING) do
                for _, code in ipairs(codes) do
                    if code:sub(1, 1) == "@" and not seen[code] then
                        seen[code] = true
                        total = total + 1
                        table.insert(levels, Tracker:FindObjectForCode(code).AccessibilityLevel)
                    end
                end
            end
            return total, levels
            "#,
        )
        .eval()
        .unwrap();
    assert_eq!(total, 909);
    assert!(levels.iter().all(|l| [0, 1, 3, 5, 6, 7].contains(l)));
    assert!(amethyst::lua::api_usage(&lua).unimplemented.is_empty());
}
