//! Real-pack Tracker tab smoke tests: each target pack and variant replays `mid`, builds the
//! [`PackUi`] + [`PackState`] snapshot, and every layout, map and image it references resolves
//! (images through `Pack::read_bytes`, as the `pack:` scheme serves them). Release timings:
//! `cargo test --release --test pack_ui -- --include-ignored --nocapture`.
mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use amethyst::engine::PackEngine;
use amethyst::pack::Pack;
use amethyst::packui::{build_state, build_ui};
use amethyst::slots::Overrides;
use serde_json::Value;

/// The extensions the `pack:` scheme serves (`PACK_IMAGE_TYPES` in src/app.rs).
const IMAGE_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "gif"];

/// Builds the snapshot of `pack` (`variant`) at `fixtures/<name>/mid`, prints sizes and timings,
/// and returns what does not resolve (empty when all is well). Panics on pack script errors.
fn check(name: &str, dir: &Path, variant: &str) -> (Vec<String>, Duration) {
    let pack = Pack::open(dir).unwrap().with_variant(variant).unwrap();
    let engine = PackEngine::load(pack.clone()).unwrap();
    common::replay_fixture(&engine, name, "mid");
    engine.settle();
    assert_eq!(engine.errors(), Vec::<String>::new(), "{name} {variant}");

    let t = Instant::now();
    let ui = build_ui(&engine, pack.smooth(), &pack.disabled_filter());
    let ui_took = t.elapsed();
    // The fastest of 3 builds, so one cold sample does not fail the timing bound.
    let (state, state_took) = (0..3)
        .map(|_| {
            let t = Instant::now();
            let state = build_state(&engine, &ui, &Overrides::default());
            (state, t.elapsed())
        })
        .min_by_key(|(_, took)| *took)
        .unwrap();
    println!(
        "{name} {variant}: PackUi {} bytes in {ui_took:?} ({} layouts, {} maps, {} pins, {} locations); \
         PackState {} bytes in {state_took:?} ({} items, {} sections)",
        serde_json::to_string(&ui).unwrap().len(),
        ui.layouts.len(),
        ui.maps.len(),
        ui.pins.values().map(Vec::len).sum::<usize>(),
        ui.locations.len(),
        serde_json::to_string(&state).unwrap().len(),
        state.items.len(),
        state.sections.len(),
    );

    let mut gaps = Vec::new();
    let Some(root) = &ui.root else {
        return (vec!["no root layout".into()], state_took);
    };
    assert!(ui.layouts.contains_key(root));

    let mut images = Vec::new();
    let mut nodes: Vec<&Value> = ui.layouts.values().collect();
    while let Some(n) = nodes.pop() {
        match n["type"].as_str() {
            Some("layout") => {
                if let Some(key) = n["key"].as_str()
                    && !ui.layouts.contains_key(key)
                {
                    gaps.push(format!("layout key {key}"));
                }
            }
            Some("map") => {
                for m in n["maps"].as_array().into_iter().flatten() {
                    if let Some(m) = m.as_str()
                        && !ui.maps.contains_key(m)
                    {
                        gaps.push(format!("map {m}"));
                    }
                }
            }
            Some("tabbed") => {
                for tab in n["tabs"].as_array().into_iter().flatten() {
                    // `iconOf` in src/pack/layout.tsx: `item` wins over `icon`.
                    if let Some(icon) = tab["item"].as_str().or(tab["icon"].as_str()) {
                        images.push(("tab icon", icon.to_owned()));
                    }
                    nodes.push(tab);
                }
            }
            _ => {}
        }
        match &n["content"] {
            c @ Value::Object(_) => nodes.push(c),
            Value::Array(cs) => nodes.extend(cs),
            _ => {}
        }
    }
    for item in state.items.values() {
        // `parseIcon` in src/pack/icon.ts: `path[:mods]`, mods split at `,`, `overlay|path|...`.
        let (path, mods) = item.icon.split_once(':').unwrap_or((&item.icon, ""));
        images.push(("item", path.to_owned()));
        for m in mods.split(',').map(str::trim) {
            if let Some(over) = m.strip_prefix("overlay|") {
                images.push(("item overlay", over.split('|').next().unwrap().to_owned()));
            }
        }
    }
    for map in ui.maps.values() {
        images.push(("map", map.img.clone()));
    }
    for loc in ui.locations.values() {
        for s in &loc.sections {
            images.extend(s.img.iter().map(|i| ("chest", i.clone())));
            images.extend(s.opened_img.iter().map(|i| ("chest opened", i.clone())));
        }
    }
    images.sort();
    images.dedup();
    let checked = images.len();
    for (what, path) in images {
        if path.is_empty() {
            continue;
        }
        let ext = Path::new(&path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if !IMAGE_EXTS.iter().any(|e| ext.as_deref() == Some(*e)) {
            gaps.push(format!("{what} {path}: extension not served"));
        } else if let Err(e) = pack.read_bytes(&path) {
            gaps.push(format!("{what} {path}: {e}"));
        }
    }
    println!("{name} {variant}: {checked} distinct image paths checked");
    (gaps, state_took)
}

#[test]
#[ignore = "needs AMETHYST_EMERALD_PACK"]
fn emerald_ui_resolves() {
    let (gaps, _) = check("emerald", &common::emerald_pack(), "standard");
    assert_eq!(gaps, Vec::<String>::new());
}

#[test]
#[ignore = "needs AMETHYST_PLATINUM_PACK"]
fn platinum_ui_resolves() {
    for variant in ["standard", "var_vertical"] {
        let (gaps, _) = check("platinum", &common::platinum_pack(), variant);
        assert_eq!(gaps, Vec::<String>::new(), "{variant}");
    }
}

#[test]
#[ignore = "needs AMETHYST_CELESTE_PACK"]
fn celeste_ui_resolves_and_state_builds_fast() {
    for variant in ["map_tracker", "map_tracker_with_logic"] {
        let (gaps, state_took) = check("celeste", &common::celeste_pack(), variant);
        assert_eq!(gaps, Vec::<String>::new(), "{variant}");
        // Looser than `packui::celeste_map_tracker_state_builds_fast` (50 ms, run alone): here after `mid`, next to the other pack tests.
        if variant == "map_tracker" && !cfg!(debug_assertions) {
            assert!(state_took.as_millis() < 100, "{state_took:?}");
        }
    }
}
