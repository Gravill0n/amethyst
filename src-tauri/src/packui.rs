//! What the Tracker tab shows, snapshotted on the engine thread after each evaluation (the Lua
//! state can't leave its thread).
//!
//! [`PackUi`] is the static part (layouts, maps, pins, popover sections), rebuilt only when the
//! pack adds layouts, maps or locations. [`PackState`] is the dynamic part, built per evaluation.
//! Both carry a revision from one process-wide counter. Field names are the IPC contract.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::engine::PackEngine;
use crate::lua::tracker;
use crate::pack::Smooth;
use crate::pack::locations::{Locations, Shape};
use crate::slots::Overrides;

/// Layout keys PopTracker tries as the main window's root, in order.
const ROOTS: [&str; 3] = ["tracker_default", "tracker_horizontal", "tracker_vertical"];
const SETTINGS: &str = "settings_popup";

pub(crate) fn next_rev() -> u64 {
    static REV: AtomicU64 = AtomicU64::new(0);
    REV.fetch_add(1, Ordering::Relaxed) + 1
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackUi {
    pub rev: u64,
    pub root: Option<String>,
    pub settings: Option<String>,
    /// Raw layouts reachable from `root` and `settings`, in the pack's order.
    pub layouts: Map<String, Value>,
    pub smooth: Smooth,
    /// `settings.json` `disabled_image_filter`: the filters `@disabled` stands for.
    pub disabled_filter: String,
    /// The maps those layouts show.
    pub maps: BTreeMap<String, MapUi>,
    /// Per map, its pins in PopTracker's order (`Tracker::getMapLocations`).
    pub pins: BTreeMap<String, Vec<Pin>>,
    /// The locations the pins show, by ID.
    pub locations: BTreeMap<String, LocationUi>,
    /// Item codes the layouts and the hosted items reference.
    #[serde(skip)]
    pub codes: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MapUi {
    pub img: String,
    pub location_size: i64,
    pub location_border_thickness: i64,
    pub location_shape: Option<&'static str>,
}

/// A map location, with the map's defaults applied (`trackerview.cpp:921-929`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pin {
    pub location: String,
    pub x: i64,
    pub y: i64,
    pub size: i64,
    pub border: i64,
    pub shape: Option<&'static str>,
    /// Location index and map location index.
    #[serde(skip)]
    pub at: (usize, usize),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocationUi {
    pub name: String,
    /// One per section of the location, in order (the index `click_section` takes).
    pub sections: Vec<SectionUi>,
}

/// A popover section as `MapTooltip` reads it (`maptooltip.cpp:94-110`): a `ref` shows its
/// target, an unresolved one is blank (no chests).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SectionUi {
    pub name: String,
    pub count: i64,
    /// Codes as written; those no item provides are missing from [`PackState::items`].
    pub hosted: Vec<String>,
    pub img: Option<String>,
    pub opened_img: Option<String>,
    pub overlay_bg: Option<String>,
    /// Index into [`PackState::sections`].
    pub real: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackState {
    pub rev: u64,
    pub ui_rev: u64,
    pub items: BTreeMap<String, ItemUi>,
    /// Per section index: `[available, level, visible, highlight, reach]`; `reach` is the
    /// rule level `Tracker::isReachable` gives, which `level` replaces with `Cleared`.
    pub sections: Vec<(i64, i64, bool, i64, i64)>,
    /// Per map, `[state, highlight]` aligned with [`PackUi::pins`].
    pub pins: BTreeMap<String, Vec<(i8, i64)>>,
    pub overrides: usize,
    pub hints: Vec<Hint>,
}

/// An item as `TrackerView::updateItem` shows it (`trackerview.cpp:597-670`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemUi {
    pub name: String,
    /// `path` or `path:mods`.
    pub icon: String,
    /// Empty: none. `.BadgeText` unless a count replaces it.
    pub overlay: String,
    pub overlay_color: String,
    pub overlay_bg: String,
    /// `left`, `center` or `right`.
    pub overlay_align: String,
    /// 0 or less: that much off the default size.
    pub overlay_font_size: i64,
    pub overridden: bool,
}

impl ItemUi {
    /// Applies `updateItem`'s rules to the raw overlay fields: a non-zero count replaces the
    /// text, green at its maximum; the default colour is light grey, the default alignment right.
    pub(crate) fn show_count(&mut self, count: i64, max_count: i64) {
        if self.overlay_color.is_empty() {
            self.overlay_color = if count != 0 && count == max_count {
                "#1fff1f"
            } else {
                "#dcdcdc"
            }
            .into();
        }
        if count != 0 {
            self.overlay = count.to_string();
        }
        if !matches!(self.overlay_align.as_str(), "left" | "center" | "right") {
            self.overlay_align = "right".into();
        }
    }
}

/// A `Tracker:UiHint`; the renderer applies those with a higher `seq` than it last applied.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hint {
    pub seq: u64,
    pub name: String,
    pub value: String,
}

/// One engine's [`PackUi`], rebuilt when its `ui_rev` changes.
pub struct UiCache {
    smooth: Smooth,
    disabled_filter: String,
    built: Option<(u64, Arc<PackUi>)>,
}

impl UiCache {
    pub fn new(smooth: Smooth, disabled_filter: String) -> UiCache {
        UiCache {
            smooth,
            disabled_filter,
            built: None,
        }
    }

    /// Forgets the built snapshot (a new engine starts its own `ui_rev`).
    pub fn clear(&mut self) {
        self.built = None;
    }

    pub fn get(&mut self, engine: &PackEngine) -> Arc<PackUi> {
        let rev = tracker::ui_rev(engine.lua());
        match &self.built {
            Some((r, ui)) if *r == rev => ui.clone(),
            _ => {
                let ui = Arc::new(build_ui(engine, self.smooth, &self.disabled_filter));
                self.built = Some((rev, ui.clone()));
                ui
            }
        }
    }
}

pub fn build_ui(engine: &PackEngine, smooth: Smooth, disabled_filter: &str) -> PackUi {
    let lua = engine.lua();
    let layouts = tracker::layouts(lua);
    let defs = tracker::maps(lua);
    let root = ROOTS
        .into_iter()
        .find(|k| layouts.contains_key(*k))
        .map(str::to_owned);
    let settings = layouts.contains_key(SETTINGS).then(|| SETTINGS.to_owned());
    let mut walk = Walk {
        layouts: &layouts,
        keys: BTreeSet::new(),
        codes: BTreeSet::new(),
        maps: BTreeSet::new(),
        all_maps: false,
    };
    for key in root.iter().chain(&settings) {
        walk.layout(key);
    }
    let Walk {
        keys,
        mut codes,
        maps,
        all_maps,
        ..
    } = walk;

    let locs = tracker::locations(lua);
    let mut ui_maps = BTreeMap::new();
    let mut pins = BTreeMap::new();
    let mut locations = BTreeMap::new();
    // `getMap` of an unknown name is blank: nothing to show.
    for (name, def) in defs.iter().filter(|(n, _)| all_maps || maps.contains(*n)) {
        ui_maps.insert(
            name.clone(),
            MapUi {
                img: def.img.clone(),
                location_size: def.location_size,
                location_border_thickness: def.location_border_thickness,
                location_shape: shape_name(def.location_shape),
            },
        );
        let mut list = Vec::new();
        for (li, loc) in locs.locations.iter().enumerate() {
            for (mi, ml) in loc.map_locations.iter().enumerate() {
                if &ml.map != name {
                    continue;
                }
                list.push(Pin {
                    location: loc.id.clone(),
                    x: ml.x,
                    y: ml.y,
                    size: if ml.size < 1 {
                        def.location_size
                    } else {
                        ml.size
                    },
                    border: if ml.border_thickness < 0 {
                        def.location_border_thickness
                    } else {
                        ml.border_thickness
                    },
                    shape: shape_name(if ml.shape == Shape::Unspecified {
                        def.location_shape
                    } else {
                        ml.shape
                    }),
                    at: (li, mi),
                });
                if !locations.contains_key(&loc.id) {
                    locations.insert(loc.id.clone(), location_ui(&locs, &loc.id));
                }
            }
        }
        pins.insert(name.clone(), list);
    }
    for loc in locations.values() {
        for s in &loc.sections {
            codes.extend(s.hosted.iter().cloned());
        }
    }
    PackUi {
        rev: next_rev(),
        root,
        settings,
        layouts: (layouts.into_iter())
            .filter(|(k, _)| keys.contains(k))
            .collect(),
        smooth,
        disabled_filter: disabled_filter.to_owned(),
        maps: ui_maps,
        pins,
        locations,
        codes,
    }
}

pub fn build_state(engine: &PackEngine, ui: &PackUi, overrides: &Overrides) -> PackState {
    let lua = engine.lua();
    // Saved keys may be any code of their item: compare the items' pin keys.
    let pinned: BTreeSet<String> = (overrides.items.keys())
        .filter_map(|k| tracker::pin_key(lua, k))
        .collect();
    let items = (ui.codes.iter())
        .filter_map(|code| {
            let mut item = tracker::item_ui(lua, code)?;
            item.overridden = !pinned.is_empty()
                && tracker::pin_key(lua, code).is_some_and(|k| pinned.contains(&k));
            Some((code.clone(), item))
        })
        .collect();
    let sections = (tracker::section_views(lua).into_iter().enumerate())
        .map(|(i, (s, visible, highlight))| {
            let reach = tracker::section_reach(lua, i) as i64;
            (s.available, s.level as i64, visible, highlight, reach)
        })
        .collect();
    let pins = (ui.pins.iter())
        .map(|(map, list)| {
            let states = list.iter().map(|p| tracker::pin_view(lua, p.at.0, p.at.1));
            (map.clone(), states.collect())
        })
        .collect();
    PackState {
        rev: next_rev(),
        ui_rev: ui.rev,
        items,
        sections,
        pins,
        overrides: overrides.items.len() + overrides.sections.len(),
        hints: tracker::hints(lua),
    }
}

fn shape_name(shape: Shape) -> Option<&'static str> {
    match shape {
        Shape::Unspecified => None,
        Shape::Rect => Some("rect"),
        Shape::Diamond => Some("diamond"),
        Shape::Trapezoid => Some("trapezoid"),
    }
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

/// The sections of the first location with ID `id` (the one a lookup by ID finds).
fn location_ui(locs: &Locations, id: &str) -> LocationUi {
    let loc = (locs.locations.iter())
        .find(|l| l.id == id)
        .expect("a loaded location's ID");
    let sections = loc.sections.iter().map(|&i| {
        let own = &locs.sections[i];
        match locs.real_section(i) {
            Some(r) => {
                let s = &locs.sections[r];
                SectionUi {
                    name: if own.name.is_empty() {
                        &s.name
                    } else {
                        &own.name
                    }
                    .clone(),
                    count: s.item_count,
                    hosted: s.hosted_items.clone(),
                    img: non_empty(&s.chest_unopened_img),
                    opened_img: non_empty(&s.chest_opened_img),
                    overlay_bg: non_empty(&s.overlay_background),
                    real: r,
                }
            }
            None => SectionUi {
                name: own.name.clone(),
                count: 0,
                hosted: Vec::new(),
                img: None,
                opened_img: None,
                overlay_bg: None,
                real: i,
            },
        }
    });
    LocationUi {
        name: loc.name.clone(),
        sections: sections.collect(),
    }
}

/// Collects what reachable layout nodes reference, like `TrackerView::addLayoutNode` and
/// `LayoutNode::FromJSON` read them.
struct Walk<'a> {
    layouts: &'a Map<String, Value>,
    keys: BTreeSet<String>,
    codes: BTreeSet<String>,
    maps: BTreeSet<String>,
    /// A `map` node without map names shows every map.
    all_maps: bool,
}

impl Walk<'_> {
    fn layout(&mut self, key: &str) {
        if let Some(node) = self.layouts.get(key)
            && self.keys.insert(key.to_owned())
        {
            self.node(node);
        }
    }

    fn node(&mut self, n: &Value) {
        let strings = |v: &Value| -> Vec<String> {
            (v.as_array().into_iter().flatten())
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        };
        match n["type"].as_str() {
            Some("item") => {
                // `item`, else `icon` (the same field as a tab's icon).
                if let Some(code) = n["item"].as_str().or(n["icon"].as_str())
                    && !code.is_empty()
                {
                    self.codes.insert(code.to_owned());
                }
            }
            Some("itemgrid") => {
                for row in n["rows"].as_array().into_iter().flatten() {
                    self.codes.extend(strings(row));
                }
            }
            Some("map") => {
                let maps = strings(&n["maps"]);
                self.all_maps |= maps.is_empty();
                self.maps.extend(maps);
            }
            Some("layout") => {
                if let Some(key) = n["key"].as_str() {
                    self.layout(key);
                }
            }
            Some("tabbed") => {
                // A tab is a "tab" node whatever its own type: only its content counts.
                for tab in n["tabs"].as_array().into_iter().flatten() {
                    self.content(tab);
                }
            }
            _ => {}
        }
        self.content(n);
    }

    fn content(&mut self, n: &Value) {
        match &n["content"] {
            c @ Value::Object(_) => self.node(c),
            Value::Array(nodes) => {
                for c in nodes.iter().filter(|c| c.is_object()) {
                    self.node(c);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Instant;

    use crate::pack::Pack;
    use crate::pack::items::ItemPin;

    fn minipack() -> PackEngine {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let e = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
        e.lua()
            .load(r#"Tracker:AddLocations("locations/pinned.json")"#)
            .exec()
            .unwrap();
        e.settle();
        e
    }

    fn smooth() -> Smooth {
        Smooth {
            items: true,
            maps: true,
        }
    }

    #[test]
    fn minipack_ui_holds_reachable_layouts_every_code_and_aligned_pins() {
        let e = minipack();
        let ui = build_ui(&e, smooth(), "grey");
        assert_eq!(ui.root.as_deref(), Some("tracker_default"));
        assert_eq!(ui.settings.as_deref(), Some("settings_popup"));
        assert_eq!(
            ui.layouts.keys().collect::<Vec<_>>(),
            ["tracker_default", "shared_items", "settings_popup"]
        );
        // `inset` is not on a reachable layout.
        assert_eq!(ui.maps.keys().collect::<Vec<_>>(), ["world"]);
        assert_eq!(ui.maps["world"].location_shape, Some("diamond"));
        let world = &ui.pins["world"];
        let at: Vec<_> = world.iter().map(|p| p.location.as_str()).collect();
        assert_eq!(at, ["Map/Hut", "Shrine"]);
        // The Shrine pin takes the map's size, border and shape.
        assert_eq!(
            (
                world[1].x,
                world[1].y,
                world[1].size,
                world[1].border,
                world[1].shape
            ),
            (5, 6, 24, 2, Some("diamond"))
        );
        assert_eq!(world[0].size, 16);
        assert_eq!(
            ui.locations.keys().collect::<Vec<_>>(),
            ["Map/Hut", "Shrine"]
        );

        // Layout codes, then the Shrine's hosted ones (`boss_a` has no item).
        let codes: Vec<_> = ui.codes.iter().map(String::as_str).collect();
        assert_eq!(
            codes,
            [
                "boss_a", "bow", "glove1", "mode", "rupee", "shield", "sword"
            ]
        );

        let locs = tracker::locations(e.lua());
        let shrine = &ui.locations["Shrine"].sections;
        let (gift, chest, gone) = (&shrine[0], &shrine[1], &shrine[2]);
        assert_eq!(gift.hosted, ["shield", "boss_a"]);
        assert_eq!(locs.sections[gift.real].full_id, "Shrine/Gift");
        assert_eq!(
            (chest.name.as_str(), chest.count),
            ("Chest", 3),
            "a ref shows its target"
        );
        assert_eq!(locs.sections[chest.real].full_id, "Overworld/Cave/Chest");
        assert_eq!((gone.name.as_str(), gone.count), ("Gone", 0));
        assert_eq!(locs.sections[gone.real].full_id, "Shrine/Gone");
        let hut = &ui.locations["Map/Hut"].sections;
        assert_eq!(hut[1].img.as_deref(), Some("images/bed.png"));
        assert_eq!(hut[1].opened_img.as_deref(), Some("images/hut_open.png"));

        let pin = ItemPin {
            active: false,
            stage: 0,
            count: 0,
        };
        // `Mirror_Shield` (a saved key that is not the item's first code) pins `shield` too.
        let overrides = Overrides {
            items: [("sword".to_owned(), pin), ("Mirror_Shield".to_owned(), pin)].into(),
            sections: [("Shrine/Gift".to_owned(), 1)].into(),
        };
        let state = build_state(&e, &ui, &overrides);
        assert_eq!(state.ui_rev, ui.rev);
        assert!(state.rev > ui.rev);
        assert_eq!(
            state.items.keys().collect::<Vec<_>>(),
            ["bow", "glove1", "mode", "rupee", "shield", "sword"]
        );
        assert!(state.items["sword"].overridden);
        assert!(state.items["shield"].overridden);
        assert!(!state.items["bow"].overridden);
        assert_eq!(state.overrides, 3);
        assert_eq!(state.sections.len(), locs.sections.len());
        assert_eq!(state.pins.keys().collect::<Vec<_>>(), ["world"]);
        assert_eq!(state.pins["world"].len(), world.len());
        for (pin, got) in world.iter().zip(&state.pins["world"]) {
            assert_eq!(*got, tracker::pin_view(e.lua(), pin.at.0, pin.at.1));
        }
        assert!(state.hints.is_empty());
        e.lua()
            .load(r#"Tracker:UiHint("ActivateTab", "Cave")"#)
            .exec()
            .unwrap();
        let hints = build_state(&e, &ui, &overrides).hints;
        assert_eq!(
            (hints[0].name.as_str(), hints[0].value.as_str()),
            ("ActivateTab", "Cave")
        );
    }

    #[test]
    fn a_cleared_section_keeps_its_rule_level_as_reach() {
        let e = minipack();
        let locs = tracker::locations(e.lua());
        let at = |id: &str| locs.sections.iter().position(|s| s.full_id == id).unwrap();
        let chest = at("Overworld/Cave/Chest");
        let town = (locs.locations.iter())
            .find(|l| l.id == "Overworld/Town")
            .unwrap()
            .sections[0];
        let ui = build_ui(&e, smooth(), "grey");
        let before = build_state(&e, &ui, &Overrides::default()).sections;
        assert_eq!(
            (before[chest].0, before[chest].1),
            (3, 0),
            "unreachable, 3 left"
        );
        for _ in 0..3 {
            e.click_section("Overworld/Cave", 0, true);
        }
        e.settle();
        let after = build_state(&e, &ui, &Overrides::default()).sections;
        assert_eq!(
            (after[chest].1, after[chest].4),
            (7, 0),
            "Cleared, still None"
        );
        assert_eq!(after[town].4, 0, "a ref reads its target");
    }

    #[test]
    fn items_show_counts_and_overlays_like_update_item() {
        let e = minipack();
        e.lua()
            .load(
                r##"local r = Tracker:FindObjectForCode("rupee")
                r.MaxCount = 5
                r.AcquiredCount = 3
                Tracker:FindObjectForCode("sword").BadgeText = "x"
                local l = ScriptHost:CreateLuaItem()
                l.Name = "Lua"
                l.Icon = "images/l.png:@disabled"
                l.IconMods = "overlay|images/o.png"
                l.PotentialCodes = { "luaitem" }
                l:SetOverlay("7")
                l:SetOverlayColor("#ff0000")
                l:SetOverlayAlign("center")"##,
            )
            .exec()
            .unwrap();
        let item = |code| tracker::item_ui(e.lua(), code).unwrap();
        let rupee = item("rupee");
        assert_eq!(
            (rupee.overlay.as_str(), rupee.overlay_color.as_str()),
            ("3", "#dcdcdc")
        );
        // JSON overlay fields; `badge_font_size` stands in for `overlay_font_size`.
        assert_eq!(
            (
                rupee.overlay_bg.as_str(),
                rupee.overlay_align.as_str(),
                rupee.overlay_font_size
            ),
            ("#000000", "left", 12)
        );
        assert_eq!(item("sword").overlay_align, "right", "the default");
        e.lua()
            .load(r#"Tracker:FindObjectForCode("rupee").AcquiredCount = 5"#)
            .exec()
            .unwrap();
        assert_eq!(item("rupee").overlay_color, "#1fff1f", "at its maximum");
        let sword = item("sword");
        assert_eq!(
            (sword.name.as_str(), sword.overlay.as_str()),
            ("Sword", "x")
        );
        assert_eq!(sword.icon, "images/sword.png:@disabled");
        let lua = item("luaitem");
        assert_eq!(
            lua.icon, "images/l.png:@disabled,overlay|images/o.png",
            "IconMods on top of the Icon's mods"
        );
        assert_eq!(
            (
                lua.overlay.as_str(),
                lua.overlay_color.as_str(),
                lua.overlay_align.as_str()
            ),
            ("7", "#ff0000", "center")
        );
        assert!(tracker::item_ui(e.lua(), "boss_a").is_none());
    }

    #[test]
    fn the_cache_rebuilds_only_when_the_registries_change() {
        let e = minipack();
        let mut cache = UiCache::new(smooth(), "grey".into());
        let first = cache.get(&e);
        e.lua()
            .load(r#"Tracker:FindObjectForCode("bow").CurrentStage = 1"#)
            .exec()
            .unwrap();
        e.settle();
        assert!(Arc::ptr_eq(&first, &cache.get(&e)), "an item change");

        // The `sword` watch swaps in layouts/swap.json.
        e.lua()
            .load(r#"Tracker:FindObjectForCode("sword").Active = true"#)
            .exec()
            .unwrap();
        e.settle();
        let swapped = cache.get(&e);
        assert!(swapped.rev > first.rev);
        assert_eq!(swapped.layouts["tracker_default"]["type"], "tabbed");
        assert!(swapped.maps.is_empty(), "the tabbed root shows no map");
        assert!(swapped.pins.is_empty());
        assert!(Arc::ptr_eq(&swapped, &cache.get(&e)));
    }

    /// Release build: `cargo test --release --lib packui -- --include-ignored --nocapture`.
    #[test]
    #[ignore = "needs AMETHYST_CELESTE_PACK"]
    fn celeste_map_tracker_state_builds_fast() {
        let path = std::env::var_os("AMETHYST_CELESTE_PACK").expect("set AMETHYST_CELESTE_PACK");
        let pack = Pack::open(&PathBuf::from(path)).unwrap();
        assert_eq!(pack.variant, "map_tracker");
        let e = PackEngine::load(pack.clone()).unwrap();
        e.settle();
        let ui = build_ui(&e, pack.smooth(), &pack.disabled_filter());
        // The fastest of 3 builds, so one cold sample does not fail the bound.
        let (state, took) = (0..3)
            .map(|_| {
                let start = Instant::now();
                let state = build_state(&e, &ui, &Overrides::default());
                (state, start.elapsed())
            })
            .min_by_key(|(_, took)| *took)
            .unwrap();
        let ui_bytes = serde_json::to_string(&ui).unwrap().len();
        let state_bytes = serde_json::to_string(&state).unwrap().len();
        eprintln!(
            "celeste: PackState in {took:?}, {state_bytes} bytes ({} items, {} sections, {} pins); PackUi {ui_bytes} bytes",
            state.items.len(),
            state.sections.len(),
            state.pins.values().map(Vec::len).sum::<usize>()
        );
        assert!(!state.items.is_empty() && !state.sections.is_empty());
        if !cfg!(debug_assertions) {
            assert!(took.as_millis() < 50, "{took:?}");
        }
    }
}
