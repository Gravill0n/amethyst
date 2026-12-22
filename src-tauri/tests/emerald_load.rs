mod common;

use std::collections::BTreeMap;

use amethyst::ap::protocol::ClientMessage;
use amethyst::ap::session::HandlerEvent;
use amethyst::engine::PackEngine;
use amethyst::pack::Pack;
use serde_json::json;

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn emerald_opens_with_three_ap_variants() {
    let dir = common::emerald_pack();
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
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn emerald_init_runs_without_errors() {
    let dir = common::emerald_pack();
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
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn emerald_every_mapped_code_is_in_the_snapshot() {
    let dir = common::emerald_pack();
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

/// The pack's AP handlers after connecting as P4 on team 0: Clear with slot_data shaped like
/// the Emerald apworld's (every key the pack's `onClear` reads, plus one it ignores), a few
/// Items from `ITEM_MAPPING`, a checked location and the data storage replies.
/// `--nocapture` shows the API usage table after these events.
#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn emerald_ap_handlers_track_items_without_errors() {
    let dir = common::emerald_pack();
    let engine = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
    engine.set_session(amethyst::lua::archipelago::SessionInfo {
        team: 0,
        slot: 4,
        ..Default::default()
    });
    engine.dispatch(&HandlerEvent::Clear(json!({
        "goal": 0, "badges": 1, "hms": 1, "key_items": 1, "bikes": 1, "event_tickets": 0,
        "rods": 1, "overworld_items": 1, "hidden_items": 0, "npc_gifts": 1, "berry_trees": 0,
        "dexsanity": 0, "trainersanity": 0, "require_itemfinder": 0, "require_flash": 1,
        "elite_four_requirement": 0, "elite_four_count": 8, "norman_requirement": 0,
        "norman_count": 4, "legendary_hunt_catch": 0, "legendary_hunt_count": 1,
        "extra_boulders": 0, "extra_bumpy_slope": 0, "modify_118": 0,
        "normalize_encounter_rates": 0, "free_fly_location_id": 3,
        "hm_requirements": {"HM01 Cut": ["Stone Badge"], "HM02 Fly": ["Feather Badge"]},
        "remove_roadblocks": ["Route 110 Aqua Grunts"],
        "allowed_legendary_hunt_encounters": ["Groudon", "Kyogre"],
        "death_link": 0,
    })));
    for (index, id) in [(0, 3860339), (1, 3860226), (2, 3860272)] {
        engine.dispatch(&HandlerEvent::Item {
            index,
            id,
            name: String::new(),
            player: 4,
        });
    }
    engine.dispatch(&HandlerEvent::Location {
        id: 3860601,
        name: String::new(),
    });
    for (key, value) in [
        ("pokemon_emerald_events_0_4", json!(5)),
        ("pokemon_emerald_keys_0_4", json!(0)),
        ("pokemon_emerald_legendaries_0_4", json!(1)),
        ("_read_hints_0_4", json!([])),
    ] {
        engine.dispatch(&HandlerEvent::Retrieved {
            key: key.into(),
            value,
        });
    }
    println!(
        "API usage (Emerald init + AP handlers):\n{}",
        engine.api_usage()
    );
    assert_eq!(engine.errors(), Vec::<String>::new());
    let state: (bool, bool, bool, bool, bool, i64) = engine
        .lua()
        .load(
            r#"local function on(c) return Tracker:FindObjectForCode(c).Active end
            return on("hm01_cut"), on("stone_badge"), on("acro_bike"), on("hm03_surf"),
                Tracker.BulkUpdate,
                Tracker:FindObjectForCode("@Islands/Artisan Cave/B1F - Hidden Item 1").AvailableChestCount"#,
        )
        .eval()
        .unwrap();
    assert_eq!(state, (true, true, true, false, false, 0));
    let out = engine.take_outgoing();
    let keys: Vec<(&str, &str)> = out
        .iter()
        .map(|m| match m {
            ClientMessage::SetNotify(n) => ("SetNotify", n.keys[0].as_str()),
            ClientMessage::Get(g) => ("Get", g.keys[0].as_str()),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        keys,
        [
            ("SetNotify", "pokemon_emerald_events_0_4"),
            ("Get", "pokemon_emerald_events_0_4"),
            ("SetNotify", "pokemon_emerald_keys_0_4"),
            ("Get", "pokemon_emerald_keys_0_4"),
            ("SetNotify", "pokemon_emerald_legendaries_0_4"),
            ("Get", "pokemon_emerald_legendaries_0_4"),
            ("SetNotify", "_read_hints_0_4"),
            ("Get", "_read_hints_0_4"),
        ]
    );
}
