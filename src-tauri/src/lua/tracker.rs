//! `Tracker` item API and `ScriptHost:AddWatchForCode`, state kept per Lua state.
//!
//! Behaviour follows PopTracker 0.35.4 (`api/lua/definition/poptracker.lua`,
//! `src/core/tracker.cpp`, `src/core/scripthost.cpp`): lookups are ASCII
//! case-insensitive and the first loaded item that can provide a code wins;
//! watches fire synchronously, in registration order, after an item's state
//! actually changed (or, under `Tracker.BulkUpdate`, when it is switched off), with the
//! watched code as the only argument (a `"*"` watch matches every item and gets its codes).
//! Section-changed handlers fire the same way after a section's cleared count or
//! highlight changed; frame handlers run on [`run_frames`].
//! `FindObjectForCode` sends `@` codes only to locations (`@loc/sec` first, then
//! `@loc`) and other codes only to items.
//! `.AccessibilityLevel` re-resolves all access rules ([`rules::compute`]) on the first
//! read after any item, location or chest change, so changes are batched for free.

use std::collections::{BTreeMap, HashMap, VecDeque};

use mlua::{
    AppDataRefMut, Function, IntoLua, Lua, MetaMethod, Result, Table, UserData, UserDataMethods,
    Value, Variadic,
};

use super::luaitem::{self, LuaItemRef};
use super::{bind, record_unimplemented, record_used, report_error, stub};
use crate::engine::{SectionClick, SectionState, Snapshot};
use crate::pack::Pack;
use crate::pack::items::{Action, Item, ItemPin, ItemType, parse_items};
use crate::pack::locations::{Locations, MapDef};
use crate::pack::rules::{self, AccessibilityLevel, Env, Levels, PinSection, Visibility};
use crate::packui::{Hint, ItemUi, next_rev};

/// Tracker data of one Lua state (stored as app data).
struct TrackerState {
    pack: Pack,
    items: Vec<Item>,
    /// Lowercased code → the JSON items that can provide it, in load order (codes never change).
    providers: HashMap<String, Vec<usize>>,
    /// Composite toggles and their left/right part items (indices into `items`).
    composites: Vec<(usize, [Option<usize>; 2])>,
    locations: Locations,
    watches: Vec<Watch>,
    levels: Levels,
    /// Computed with `levels`.
    visibility: Visibility,
    /// `levels` predate a change.
    stale: bool,
    /// `levels` are being computed (reads meanwhile see `None`).
    updating: bool,
    /// `Tracker.BulkUpdate`: while on, item watches are queued in `bulk_items`
    /// (logic needs no deferral, it is lazy anyway).
    bulk_update: bool,
    /// Items changed during a bulk update, in change order (duplicates kept until replay).
    bulk_items: Vec<ItemKey>,
    /// `bulk_items` are being replayed; a nested `BulkUpdate = false` is then a no-op.
    replaying: bool,
    /// `Tracker.AllowDeferredLogicUpdate`; stored only (logic is lazy).
    allow_deferred_logic_update: bool,
    /// Section `.Highlight` values other than `Highlight.None` (0), by section index.
    highlights: HashMap<usize, i64>,
    /// Sections changed during a bulk update, in change order (replayed without dedup).
    bulk_sections: Vec<usize>,
    /// `ScriptHost:AddOnFrameHandler` handlers, in registration order.
    frame_handlers: Vec<Handler>,
    /// `ScriptHost:AddOnLocationSectionChangedHandler` handlers, in registration order.
    section_handlers: Vec<Handler>,
    /// `Tracker:AddLayouts` layouts by key, raw JSON; a later key replaces the earlier one.
    layouts: serde_json::Map<String, serde_json::Value>,
    /// `Tracker:AddMaps` maps by name; a later name replaces the earlier one.
    maps: BTreeMap<String, MapDef>,
    /// Bumped by `AddLayouts`, `AddMaps` and `AddLocations`.
    ui_rev: u64,
    /// The last [`MAX_HINTS`] `Tracker:UiHint` calls, oldest first.
    hints: VecDeque<Hint>,
}

/// `Tracker:UiHint` calls kept for the renderer.
const MAX_HINTS: usize = 64;

/// A JSON item (index into `TrackerState::items`) or a LuaItem (index in [`luaitem`]).
#[derive(Clone, Copy, PartialEq)]
enum ItemKey {
    Json(usize),
    Lua(usize),
}

/// Callbacks are kept as any value: PopTracker's LuaRef accepts nil too (it fails when called).
struct Handler {
    name: String,
    callback: Value,
}

struct Watch {
    name: String,
    code: String,
    callback: Value,
}

/// Calls a stored callback, failing like `lua_pcall` on a value that isn't a function.
fn call_ref(callback: &Value, args: impl mlua::IntoLuaMulti) -> Result<()> {
    match callback {
        Value::Function(f) => f.call(args),
        v => Err(mlua::Error::runtime(format!(
            "attempt to call a {} value",
            v.type_name()
        ))),
    }
}

/// Binds the item API onto the (guarded) `Tracker` and `ScriptHost` globals.
/// Files passed to `Tracker:AddItems` are read from `pack`.
pub fn install(lua: &Lua, pack: Pack) -> Result<()> {
    // PopTracker: on for `ap` variants of packs targeting the latest version.
    // ponytail: ignores settings.json `allow_deferred_logic_update` and `target_poptracker_version`; the value changes nothing here.
    let allow_deferred_logic_update = pack.is_ap();
    lua.set_app_data(TrackerState {
        pack,
        items: Vec::new(),
        providers: HashMap::new(),
        composites: Vec::new(),
        locations: Locations::default(),
        watches: Vec::new(),
        levels: Levels::default(),
        visibility: Visibility::default(),
        stale: true,
        updating: false,
        bulk_update: false,
        bulk_items: Vec::new(),
        replaying: false,
        allow_deferred_logic_update,
        highlights: HashMap::new(),
        bulk_sections: Vec::new(),
        frame_handlers: Vec::new(),
        section_handlers: Vec::new(),
        layouts: serde_json::Map::new(),
        maps: BTreeMap::new(),
        ui_rev: 0,
        hints: VecDeque::new(),
    });
    luaitem::install(lua)?;
    let g = lua.globals();
    let levels = lua.create_table()?;
    for (name, level) in AccessibilityLevel::ALL {
        levels.raw_set(name, level as i64)?;
    }
    g.raw_set("AccessibilityLevel", levels)?;
    // PopTracker v0.35.4 src/core/locationsection.h:12-18, src/poptracker.cpp:1364-1370.
    let highlight = lua.create_table()?;
    for (name, n) in [
        ("Avoid", -1),
        ("None", 0),
        ("NoPriority", 1),
        ("Unspecified", 2),
        ("Priority", 3),
    ] {
        highlight.raw_set(name, n)?;
    }
    g.raw_set("Highlight", highlight)?;
    let tracker: Table = g.get("Tracker")?;
    bind_props(lua, &tracker)?;
    let api = |key, f| bind(lua, &tracker, "Tracker", key, f);
    api("AddItems", lua.create_function(add_items)?)?;
    api("AddLocations", lua.create_function(add_locations)?)?;
    api("AddMaps", lua.create_function(add_maps)?)?;
    api("AddLayouts", lua.create_function(add_layouts)?)?;
    // PopTracker asks the user before opening an https link; we never open links.
    api(
        "OpenLink",
        lua.create_function(|_, _: Variadic<Value>| Ok(false))?,
    )?;
    api("UiHint", lua.create_function(ui_hint)?)?;
    api(
        "ProviderCountForCode",
        lua.create_function(|lua, (_, code): (Value, String)| Ok(provider_count(lua, &code)))?,
    )?;
    api(
        "FindObjectForCode",
        lua.create_function(|lua, (_, code): (Value, String)| {
            // ponytail: linear scans per lookup; cache by code if it shows up in profiles.
            let st = state(lua);
            if let Some(path) = code.strip_prefix('@') {
                let sec = st.locations.find_section(path);
                let loc = st.locations.find_location(path);
                drop(st);
                return match (sec, loc) {
                    (Some(i), _) => SectionRef(i).into_lua(lua),
                    (None, Some(i)) => LocationRef(i).into_lua(lua),
                    _ => Ok(Value::Nil),
                };
            }
            drop(st);
            match find_item(lua, &code) {
                Some(ItemKey::Json(i)) => ItemRef(i).into_lua(lua),
                Some(ItemKey::Lua(i)) => LuaItemRef(i).into_lua(lua),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let script_host: Table = g.get("ScriptHost")?;
    let host = |key, f| bind(lua, &script_host, "ScriptHost", key, f);
    host("AddWatchForCode", lua.create_function(add_watch)?)?;
    host(
        "AddOnFrameHandler",
        lua.create_function(|lua, (_, name, callback): (Value, String, Value)| {
            add_handler(&mut state(lua).frame_handlers, name, callback)
        })?,
    )?;
    host(
        "AddOnLocationSectionChangedHandler",
        lua.create_function(|lua, (_, name, callback): (Value, String, Value)| {
            add_handler(&mut state(lua).section_handlers, name, callback)
        })?,
    )
}

/// PopTracker 0.35.4 `Tracker::UiHint` (tracker.cpp:674-677): kept for the renderer, which
/// applies them like `TrackerView` (trackerview.cpp:795-801, 936-960). `seq` is process-wide, so
/// it keeps growing across a reset's fresh engine.
fn ui_hint(lua: &Lua, (_, name, value): (Value, String, String)) -> Result<()> {
    let known = matches!(name.as_str(), "ActivateTab" | "reset")
        || name.starts_with("Zoom ")
        || name.starts_with("Pan ");
    if !known {
        record_unimplemented(lua, &format!("Tracker:UiHint {name}"));
    }
    let mut st = state(lua);
    if st.hints.len() == MAX_HINTS {
        st.hints.pop_front();
    }
    let seq = next_rev();
    st.hints.push_back(Hint { seq, name, value });
    Ok(())
}

/// The kept `Tracker:UiHint` calls, oldest first.
pub fn hints(lua: &Lua) -> Vec<Hint> {
    state(lua).hints.iter().cloned().collect()
}

/// Replaces the kept `Tracker:UiHint` calls (a reset keeps the old engine's).
pub fn set_hints(lua: &Lua, hints: Vec<Hint>) {
    state(lua).hints = hints.into();
}

/// Replaces any handler of the same name (appending it); returns the name.
fn add_handler(handlers: &mut Vec<Handler>, name: String, callback: Value) -> Result<String> {
    handlers.retain(|h| h.name != name);
    handlers.push(Handler {
        name: name.clone(),
        callback,
    });
    Ok(name)
}

/// Calls every frame handler with `elapsed` seconds. Re-reads the list each step so
/// handlers may change it; an error is logged and the next handler still runs
/// (PopTracker v0.35.4 src/core/scripthost.cpp:517-534).
// ponytail: one `elapsed` for all handlers (PopTracker times each one); per-handler clocks if a pack needs them.
pub fn run_frames(lua: &Lua, elapsed: f64) {
    let mut i = 0;
    loop {
        let Some((name, callback)) = state(lua)
            .frame_handlers
            .get(i)
            .map(|h| (h.name.clone(), h.callback.clone()))
        else {
            return;
        };
        i += 1;
        if let Err(e) = super::capped(lua, || call_ref(&callback, elapsed)) {
            report_error(lua, format!("Error calling frame handler {name}: {e}"));
        }
    }
}

/// Serves `Tracker.BulkUpdate`, `Tracker.AllowDeferredLogicUpdate` and the read-only
/// `Tracker.ActiveVariantUID` from the state, ahead of the unimplemented guard.
/// Other new keys are stored on the table as usual.
fn bind_props(lua: &Lua, tracker: &Table) -> Result<()> {
    let meta = tracker
        .metatable()
        .ok_or_else(|| mlua::Error::runtime("Tracker must be guarded"))?;
    let guard: Function = meta.raw_get("__index")?;
    let index = lua.create_function(move |lua, (t, key): (Table, Value)| {
        let name = prop_name(&key);
        if name == "ActiveVariantUID" {
            record_used(lua, "Tracker.ActiveVariantUID");
            let variant = state(lua).pack.variant.clone();
            return lua.create_string(variant).map(Value::String);
        }
        let value = match name.as_str() {
            "BulkUpdate" => state(lua).bulk_update,
            "AllowDeferredLogicUpdate" => state(lua).allow_deferred_logic_update,
            _ => return guard.call::<Value>((t, key)),
        };
        record_used(lua, &format!("Tracker.{name}"));
        Ok(Value::Boolean(value))
    })?;
    let new_index = lua.create_function(|lua, (t, key, value): (Table, Value, Value)| {
        let name = prop_name(&key);
        // PopTracker v0.35.4 src/core/tracker.cpp:748-749.
        if name == "ActiveVariantUID" {
            return Err(mlua::Error::runtime(
                "Tried to write read-only property Tracker.ActiveVariantUID",
            ));
        }
        if !matches!(name.as_str(), "BulkUpdate" | "AllowDeferredLogicUpdate") {
            return t.raw_set(key, value);
        }
        // PopTracker: numbers (and numeric strings) count as `!= 0`, anything else by truthiness.
        let truthy = !matches!(value, Value::Nil | Value::Boolean(false));
        let on = lua.coerce_number(value)?.map_or(truthy, |n| n != 0.0);
        record_used(lua, &format!("Tracker.{name}"));
        if name == "BulkUpdate" {
            set_bulk_update(lua, on);
        } else {
            state(lua).allow_deferred_logic_update = on;
        }
        Ok(())
    })?;
    meta.raw_set("__index", index)?;
    meta.raw_set("__newindex", new_index)
}

/// `Tracker.BulkUpdate`, read without counting as pack API usage.
pub fn bulk_update(lua: &Lua) -> bool {
    state(lua).bulk_update
}

/// Sets `Tracker.BulkUpdate`. Switching it off replays the queued item changes like
/// PopTracker: one watch round per item, keeping only each item's last change, in order.
/// BulkUpdate stays on during the replay, so changes made by watches meanwhile are
/// appended and replayed in the same pass. Switching it off from a watch during the
/// replay does nothing (PopTracker would re-enter and replay the whole queue again,
/// unboundedly); the running replay drains the queue and then switches it off.
pub fn set_bulk_update(lua: &Lua, on: bool) {
    {
        let mut st = state(lua);
        if st.replaying {
            return;
        }
        if on || !st.bulk_update {
            st.bulk_update = on;
            return;
        }
        st.replaying = true;
        let queued = std::mem::take(&mut st.bulk_items);
        st.bulk_items = queued
            .iter()
            .enumerate()
            .filter(|(i, idx)| !queued[i + 1..].contains(idx))
            .map(|(_, &idx)| idx)
            .collect();
    }
    // Items first, then sections, like PopTracker (tracker.cpp:744-756); either may grow meanwhile.
    let (mut i, mut j) = (0, 0);
    loop {
        let (item, section) = {
            let st = state(lua);
            (
                st.bulk_items.get(i).copied(),
                st.bulk_sections.get(j).copied(),
            )
        };
        if let Some(idx) = item {
            i += 1;
            fire_watches(lua, idx);
        } else if let Some(idx) = section {
            j += 1;
            fire_section_handlers(lua, idx);
        } else {
            break;
        }
    }
    let mut st = state(lua);
    st.bulk_items.clear();
    st.bulk_sections.clear();
    st.bulk_update = false;
    st.replaying = false;
}

fn prop_name(key: &Value) -> String {
    match key {
        Value::String(s) => s.to_string_lossy(),
        _ => String::new(),
    }
}

/// Never held across a Lua allocation or call (a `__gc` finalizer may run in any allocation and
/// call the API), so it is never found borrowed; a slip would panic the engine thread, which
/// then reports `Failed`.
// ponytail: infallible to keep the ~60 internal call sites plain; make it a `Result` if a re-entrant path appears.
fn state(lua: &Lua) -> AppDataRefMut<'_, TrackerState> {
    lua.app_data_mut::<TrackerState>()
        .expect("tracker::install sets the state before binding the API")
}

/// JSON items first, then LuaItems (tracker.cpp:571-617). LuaItem callbacks may use
/// the tracker, so no state borrow is held across them.
fn provider_count(lua: &Lua, code: &str) -> i64 {
    let json: i64 = {
        let st = state(lua);
        json_providers(&st, code)
            .iter()
            .map(|&i| st.items[i].provider_count(code))
            .sum()
    };
    json + luaitem::provider_count(lua, code)
}

fn can_provide(lua: &Lua, key: ItemKey, code: &str) -> bool {
    match key {
        ItemKey::Json(i) => state(lua).items[i].can_provide(code),
        ItemKey::Lua(i) => luaitem::can_provide(lua, i, code),
    }
}

/// The JSON items that can provide `code` (ASCII case-insensitive), in load order.
fn json_providers<'a>(st: &'a TrackerState, code: &str) -> &'a [usize] {
    st.providers
        .get(&code.to_ascii_lowercase())
        .map_or(&[], Vec::as_slice)
}

/// The codes `item` is indexed under: its own, then its stages' (a composite's stages are
/// its parts' codes).
fn provided_codes(item: &Item) -> impl Iterator<Item = &String> {
    let stages = (item.stages.iter()).filter(|_| item.kind != ItemType::CompositeToggle);
    item.codes.iter().chain(stages.flat_map(|s| &s.codes))
}

/// The key a manual pin on the JSON item `code` finds is saved under: the item's first
/// declared code that finds it, so every code of one item gives one key.
pub fn pin_key(lua: &Lua, code: &str) -> Option<String> {
    let ItemKey::Json(i) = find_item(lua, code)? else {
        return None;
    };
    let st = state(lua);
    provided_codes(&st.items[i])
        .find(|c| json_providers(&st, c).first() == Some(&i))
        .cloned()
}

/// Whether pins on codes `a` and `b` set the same JSON item, or a composite and one of its
/// parts (each pushes its state to the other, so only the latest click may stay pinned).
pub fn pins_overlap(lua: &Lua, a: &str, b: &str) -> bool {
    let (Some(ItemKey::Json(a)), Some(ItemKey::Json(b))) = (find_item(lua, a), find_item(lua, b))
    else {
        return false;
    };
    a == b
        || (state(lua).composites.iter()).any(|(c, parts)| {
            (*c == a && parts.contains(&Some(b))) || (*c == b && parts.contains(&Some(a)))
        })
}

/// The item a non-`@` code finds (`FindObjectForCode`, `getItemByCode`): the first
/// JSON item that can provide it, else the first LuaItem.
fn find_item(lua: &Lua, code: &str) -> Option<ItemKey> {
    let json = json_providers(&state(lua), code).first().copied();
    json.map(ItemKey::Json)
        .or_else(|| luaitem::find(lua, code).map(ItemKey::Lua))
}

/// A manual click on the item `code` finds (`Tracker::changeItemState`, tracker.cpp:948-979).
/// A JSON item changes like a Lua write (logic goes stale, composites follow, watches fire)
/// and its state after that is returned to pin, with its [`pin_key`]. A LuaItem only gets its
/// click callback.
pub fn click_item(lua: &Lua, code: &str, action: Action) -> Option<(String, ItemPin)> {
    match find_item(lua, code)? {
        ItemKey::Json(i) => {
            if !state(lua).items[i].change_state(action) {
                return None;
            }
            on_change(lua, i);
            let pin = state(lua).items[i].pin();
            Some((pin_key(lua, code)?, pin))
        }
        ItemKey::Lua(i) => {
            luaitem::click(lua, i, action);
            None
        }
    }
}

/// A manual click on section `index` of location ID `loc` (`MapTooltip::MakeLocationIcon`,
/// maptooltip.cpp:246-270). The first location with that exact ID is used and a `ref` acts on the
/// section it points to. With `clear_as_group`, each hosted item gets Primary (`clear`)
/// or Secondary first. Then the section clears or un-clears a chest: logic goes stale and
/// section handlers fire.
pub fn click_section(lua: &Lua, loc: &str, index: usize, clear: bool) -> SectionClick {
    let mut out = SectionClick::default();
    let Some((real, group, hosted)) = ({
        let st = state(lua);
        let locs = &st.locations;
        locs.locations.iter().find(|l| l.id == loc).and_then(|l| {
            let real = locs.real_section(*l.sections.get(index)?)?;
            let s = &locs.sections[real];
            Some((real, s.clear_as_group, s.hosted_items.clone()))
        })
    }) else {
        return out;
    };
    if group {
        let action = if clear {
            Action::Primary
        } else {
            Action::Secondary
        };
        out.items.extend(
            hosted
                .iter()
                .filter_map(|code| click_item(lua, code, action)),
        );
    }
    let changed = {
        let mut st = state(lua);
        let changed = st.locations.sections[real].click(clear);
        st.stale |= changed;
        changed
    };
    if changed {
        section_changed(lua, real);
        let st = state(lua);
        let s = &st.locations.sections[real];
        out.section = Some((s.full_id.clone(), s.cleared()));
    }
    out
}

/// Re-applies a manual item pin to the JSON item `code` finds, like a Lua write (watches
/// fire). `None` if no JSON item has `code`, else whether the state changed.
pub fn apply_item_pin(lua: &Lua, code: &str, pin: ItemPin) -> Option<bool> {
    let ItemKey::Json(i) = find_item(lua, code)? else {
        return None;
    };
    let changed = state(lua).items[i].set_pin(pin);
    if changed {
        on_change(lua, i);
    }
    Some(changed)
}

/// Re-applies a manual section pin (`cleared` chests) to the section `full_id` names, like a
/// Lua `.AvailableChestCount` write. `None` if there is no such section, else whether it changed.
pub fn apply_section_pin(lua: &Lua, full_id: &str, cleared: i64) -> Option<bool> {
    let changed = {
        let mut st = state(lua);
        let idx = st.locations.find_section(full_id)?;
        let s = &mut st.locations.sections[idx];
        let changed = s.set_available_chest_count(s.item_count - cleared);
        st.stale |= changed;
        changed.then_some(idx)
    };
    if let Some(idx) = changed {
        section_changed(lua, idx);
    }
    Some(changed.is_some())
}

/// LuaItem `i` changed (its `onChange`, tracker.cpp:1210-1227): logic goes stale and its
/// watches fire, or are queued during a bulk update.
// ponytail: LuaItems are never composite parts (PopTracker links them); add if a pack needs it.
pub(super) fn lua_item_changed(lua: &Lua, i: usize) {
    let mut st = state(lua);
    st.stale = true;
    if st.bulk_update {
        st.bulk_items.push(ItemKey::Lua(i));
    } else {
        drop(st);
        fire_watches(lua, ItemKey::Lua(i));
    }
}

/// Recomputes the access levels and visibility if something changed since the last computation.
pub fn fresh_levels(lua: &Lua) {
    let locs = {
        let mut st = state(lua);
        if !st.stale || st.updating {
            return;
        }
        st.stale = false;
        st.updating = true;
        st.levels = Levels::default();
        // ponytail: snapshot so rule funcs can use the tracker meanwhile; Rc the locations if this shows in profiles.
        st.locations.clone()
    };
    let mut env = LuaEnv {
        lua,
        memo: HashMap::new(),
    };
    let levels = rules::compute(&locs, &mut env);
    state(lua).levels = levels;
    let visibility = rules::compute_visibility(&locs, &mut env);
    let mut st = state(lua);
    st.visibility = visibility;
    st.updating = false;
}

/// Rule access to the Lua state. `$func` results are memoised per computation, like
/// PopTracker's provider count cache.
struct LuaEnv<'a> {
    lua: &'a Lua,
    memo: HashMap<(String, Vec<String>), i64>,
}

impl Env for LuaEnv<'_> {
    fn count(&mut self, code: &str) -> i64 {
        provider_count(self.lua, code)
    }

    fn call(&mut self, name: &str, args: &[String]) -> i64 {
        let key = (name.to_owned(), args.to_vec());
        if let Some(&n) = self.memo.get(&key) {
            return n;
        }
        let n = call_rule_func(self.lua, name, args);
        self.memo.insert(key, n);
        n
    }

    /// `^$name|args`: the memoised `$name|args` count cast to a level, like PopTracker
    /// (tracker.cpp:1123-1124). Off-enum values only need to be "met", so read as `Normal`.
    fn level(&mut self, name: &str, args: &[String]) -> AccessibilityLevel {
        let n = self.call(name, args);
        AccessibilityLevel::ALL
            .iter()
            .find(|(_, l)| *l as i64 == n)
            .map_or(AccessibilityLevel::Normal, |&(_, l)| l)
    }
}

/// Calls global `name` with string args, reading the result as PopTracker does: a number
/// (or numeric string) truncated, `true` as 1, anything else as 0. A missing function or
/// an error is logged and gives 0.
pub(super) fn call_rule_func(lua: &Lua, name: &str, args: &[String]) -> i64 {
    let Ok(Value::Function(f)) = lua.globals().get::<Value>(name) else {
        eprintln!("Missing Lua function for ${name}");
        return 0;
    };
    match super::capped(lua, || {
        f.call::<Value>(Variadic::from_iter(args.iter().map(String::as_str)))
    }) {
        Ok(Value::Boolean(b)) => i64::from(b),
        Ok(v) => lua.coerce_number(v).ok().flatten().map_or(0, |n| n as i64),
        Err(e) => {
            report_error(lua, format!("Error running ${name}: {e}"));
            0
        }
    }
}

fn add_items(lua: &Lua, (_, path): (Value, String)) -> Result<bool> {
    let json = state(lua).pack.read_json(&path);
    match json.and_then(|j| parse_items(&j)) {
        Ok((items, skipped)) => {
            for ty in skipped {
                record_unimplemented(lua, &format!("item type {ty}"));
            }
            for item in items {
                let idx = {
                    let mut st = state(lua);
                    let idx = st.items.len();
                    for code in provided_codes(&item) {
                        let list = st.providers.entry(code.clone()).or_default();
                        if list.last() != Some(&idx) {
                            list.push(idx);
                        }
                    }
                    st.items.push(item);
                    st.stale = true;
                    st.items.len() - 1
                };
                link_composite(lua, idx);
            }
            Ok(true)
        }
        Err(e) => {
            eprintln!("Tracker:AddItems({path}) failed: {e}");
            Ok(false)
        }
    }
}

fn add_locations(lua: &Lua, (_, path): (Value, String)) -> Result<bool> {
    let json = state(lua).pack.read_json(&path);
    let added = json.and_then(|j| state(lua).locations.add_json(&j));
    let mut st = state(lua);
    st.stale = true;
    st.ui_rev += 1;
    drop(st);
    match added {
        Ok(unsupported) => {
            for key in unsupported {
                record_unimplemented(lua, &key);
            }
            Ok(true)
        }
        Err(e) => {
            eprintln!("Tracker:AddLocations({path}) failed: {e}");
            Ok(false)
        }
    }
}

/// PopTracker 0.35.4 `Tracker::AddMaps` (tracker.cpp:478-503): an array of maps, each
/// replacing the map of the same name; entries without a string `name` are skipped.
fn add_maps(lua: &Lua, (_, path): (Value, String)) -> Result<bool> {
    let json = state(lua).pack.read_json(&path);
    let Ok(serde_json::Value::Array(maps)) = json else {
        eprintln!("Tracker:AddMaps({path}) failed: not a readable JSON array");
        return Ok(false);
    };
    let mut st = state(lua);
    for map in &maps {
        match map["name"].as_str() {
            Some(name) if map.is_object() => {
                st.maps.insert(name.to_owned(), MapDef::from_json(map));
            }
            _ => eprintln!("Tracker:AddMaps({path}): bad map"),
        }
    }
    st.ui_rev += 1;
    Ok(true)
}

/// PopTracker 0.35.4 `Tracker::AddLayouts` (tracker.cpp:505-538): an object of layouts,
/// each replacing the layout of the same key; non-object values are skipped. A legacy
/// `{"layouts": {...}}` file is unwrapped, a legacy broadcast layout becomes
/// `tracker_broadcast`.
fn add_layouts(lua: &Lua, (_, path): (Value, String)) -> Result<bool> {
    let json = state(lua).pack.read_json(&path);
    let Ok(serde_json::Value::Object(mut layouts)) = json else {
        eprintln!("Tracker:AddLayouts({path}) failed: not a readable JSON object");
        return Ok(false);
    };
    if let Some(serde_json::Value::Object(inner)) = layouts.get("layouts") {
        layouts = inner.clone();
    } else if layouts.get("type").is_some_and(|t| t.is_string())
        && layouts
            .get("content")
            .is_some_and(|c| c.is_array() || c.is_object())
    {
        layouts = serde_json::Map::from_iter([(
            "tracker_broadcast".to_owned(),
            serde_json::Value::Object(layouts),
        )]);
    }
    let mut st = state(lua);
    for (key, layout) in layouts {
        if !layout.is_object() {
            eprintln!("Tracker:AddLayouts({path}): bad layout {key}");
            continue;
        }
        st.layouts.insert(key, layout);
    }
    st.ui_rev += 1;
    Ok(true)
}

/// Layouts added so far, by key (raw JSON, in first-added order).
pub fn layouts(lua: &Lua) -> serde_json::Map<String, serde_json::Value> {
    state(lua).layouts.clone()
}

/// Maps added so far, by name.
pub fn maps(lua: &Lua) -> BTreeMap<String, MapDef> {
    state(lua).maps.clone()
}

/// Revision of the layouts, maps and locations; changes on every add.
pub fn ui_rev(lua: &Lua) -> u64 {
    state(lua).ui_rev
}

/// Replaces any watch of the same name; returns the name.
fn add_watch(
    lua: &Lua,
    (_, name, code, callback): (Value, String, String, Value),
) -> Result<String> {
    let mut st = state(lua);
    st.watches.retain(|w| w.name != name);
    st.watches.push(Watch {
        name: name.clone(),
        code,
        callback,
    });
    Ok(name)
}

/// Links a composite toggle to the items providing its left/right codes and takes
/// their state (PopTracker 0.35.4 src/core/tracker.cpp:261-300). Parts must be loaded
/// before the composite, like there.
// ponytail: composites are never parts; PopTracker links them on load but ignores them on change.
fn link_composite(lua: &Lua, idx: usize) {
    let stage = {
        let mut st = state(lua);
        if st.items[idx].kind != ItemType::CompositeToggle {
            return;
        }
        let parts = [1, 2].map(|side| {
            let code = st.items[idx].first_code(side)?;
            st.items
                .iter()
                .position(|i| i.can_provide(code))
                .filter(|&p| st.items[p].kind != ItemType::CompositeToggle)
        });
        let stage = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_some_and(|p| st.items[p].active()))
            .map(|(bit, _)| 1 << bit)
            .sum();
        st.composites.push((idx, parts));
        stage
    };
    if state(lua).items[idx].set_state(true, Some(stage)) {
        on_change(lua, idx);
    }
}

/// An item's state changed (PopTracker's `onChange`, tracker.cpp:202-253 and 267-277):
/// logic goes stale, a composite pushes its bits to its parts, the item's watches fire
/// (or are queued during a bulk update), then composites using it as a part follow.
fn on_change(lua: &Lua, idx: usize) {
    let parts = {
        let mut st = state(lua);
        st.stale = true;
        let stage = st.items[idx].current_stage() as usize;
        st.composites
            .iter()
            .find(|c| c.0 == idx)
            .map(|c| (c.1, stage))
    };
    if let Some((parts, stage)) = parts {
        for (bit, part) in parts.into_iter().enumerate() {
            let Some(part) = part else { continue };
            let on = stage & 1 << bit != 0;
            if state(lua).items[part].set_state(on, None) {
                on_change(lua, part);
            }
        }
    }
    {
        let mut st = state(lua);
        if st.bulk_update {
            st.bulk_items.push(ItemKey::Json(idx));
        } else {
            drop(st);
            fire_watches(lua, ItemKey::Json(idx));
        }
    }
    let linked: Vec<(usize, usize)> = state(lua)
        .composites
        .iter()
        .flat_map(|&(c, parts)| {
            (0..2)
                .filter(move |&bit| parts[bit] == Some(idx))
                .map(move |bit| (c, bit))
        })
        .collect();
    for (c, bit) in linked {
        let changed = {
            let mut st = state(lua);
            let on = st.items[idx].active();
            let stage = st.items[c].current_stage() as usize;
            let stage = if on {
                stage | 1 << bit
            } else {
                stage & !(1 << bit)
            };
            st.items[c].set_state(true, Some(stage))
        };
        if changed {
            on_change(lua, c);
        }
    }
}

/// Calls every watch whose code item `idx` can provide, and every `"*"` watch with the
/// item's codes (PopTracker's `getCodesString`). Re-reads the list each
/// step so callbacks may add watches or change items (nested firing).
/// A failing callback is logged and stops this round, like PopTracker.
/// A LuaItem has no codes, so `"*"` gets `""` (baseitem.cpp:6-14).
fn fire_watches(lua: &Lua, key: ItemKey) {
    let mut i = 0;
    loop {
        let Some((code, callback)) = state(lua)
            .watches
            .get(i)
            .map(|w| (w.code.clone(), w.callback.clone()))
        else {
            return;
        };
        i += 1;
        let arg = match key {
            _ if code != "*" && !can_provide(lua, key, &code) => continue,
            _ if code != "*" => code.clone(),
            ItemKey::Json(idx) => codes_string(&state(lua).items[idx]),
            ItemKey::Lua(_) => String::new(),
        };
        if let Err(e) = call_ref(&callback, arg) {
            report_error(lua, format!("watch callback for code {code} failed: {e}"));
            return;
        }
    }
}

/// Item codes, then each stage's codes, joined by `", "` (PopTracker v0.35.4
/// src/core/jsonitem.cpp:19-31 and 172-180, including its `", "` before an empty stage).
// ponytail: codes are lowercased on load (PopTracker keeps their case); keep raw codes if a pack compares mixed-case ones.
fn codes_string(item: &Item) -> String {
    let mut s = item.codes.join(", ");
    for stage in &item.stages {
        if !s.is_empty() {
            s += ", ";
        }
        s += &stage.codes.join(", ");
    }
    s
}

/// Section `idx` changed (PopTracker's section `onChange`, tracker.cpp:463-470): its
/// handlers fire now, or are queued during a bulk update.
fn section_changed(lua: &Lua, idx: usize) {
    {
        let mut st = state(lua);
        if st.bulk_update {
            st.bulk_sections.push(idx);
            return;
        }
    }
    fire_section_handlers(lua, idx);
}

/// Calls every section-changed handler with the section, re-reading the list each step.
/// A failing handler is logged and stops this round (PopTracker scripthost.cpp:154-172).
fn fire_section_handlers(lua: &Lua, idx: usize) {
    let mut i = 0;
    loop {
        let Some((name, callback)) = state(lua)
            .section_handlers
            .get(i)
            .map(|h| (h.name.clone(), h.callback.clone()))
        else {
            return;
        };
        i += 1;
        if let Err(e) = call_ref(&callback, SectionRef(idx)) {
            report_error(
                lua,
                format!("Error calling LocationSection handler for {name}: {e}"),
            );
            return;
        }
    }
}

/// Lua handle to an item (index into `TrackerState::items`).
struct ItemRef(usize);

impl UserData for ItemRef {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // jsonitem.h:274-288: UI-only overlay settings that still emit onChange.
        methods.add_method("SetOverlayAlign", |lua, this, align: String| {
            record_used(lua, "JsonItem:SetOverlayAlign");
            let changed = align
                != std::mem::replace(&mut state(lua).items[this.0].overlay_align, align.clone());
            if changed {
                on_change(lua, this.0);
            }
            Ok(())
        });
        methods.add_method("SetOverlayFontSize", |lua, this, size: i64| {
            record_used(lua, "JsonItem:SetOverlayFontSize");
            let changed =
                size != std::mem::replace(&mut state(lua).items[this.0].overlay_font_size, size);
            if changed {
                on_change(lua, this.0);
            }
            Ok(())
        });
        // PopTracker 0.35.4 src/core/jsonitem.cpp:372-438 (get) and 440-564 (set).
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let full = format!("JsonItem.{key}");
            // Strings are copied out first: creating them may run a `__gc` that uses the state.
            let v = {
                let st = state(lua);
                let item = &st.items[this.0];
                match key.as_str() {
                    "Active" => Ok(Value::Boolean(item.active())),
                    "CurrentStage" => Ok(Value::Integer(item.current_stage())),
                    "AcquiredCount" => Ok(Value::Integer(item.acquired_count())),
                    "MinCount" => Ok(Value::Integer(item.min_count)),
                    "MaxCount" => Ok(Value::Integer(item.max_count)),
                    "Increment" => Ok(Value::Integer(item.increment)),
                    "Decrement" => Ok(Value::Integer(item.decrement)),
                    "Type" => Err(item.kind.as_str().to_owned()),
                    "BadgeText" => Err(item.badge_text.clone()),
                    "BadgeTextColor" => Err(item.badge_text_color.clone()),
                    "Icon" => Err(item.icon()),
                    _ => {
                        drop(st);
                        return unknown_prop(lua, &full);
                    }
                }
            };
            let v = match v {
                Ok(v) => v,
                Err(text) => Value::String(lua.create_string(text)?),
            };
            record_used(lua, &full);
            Ok(v)
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, this, (key, value): (String, Value)| {
                let full = format!("JsonItem.{key}");
                // `luaL_checknumber`/`luaL_checkstring`: anything else (nil too) is a Lua error.
                let number = |v: Value| -> Result<i64> {
                    let n = lua.coerce_number(v)?;
                    n.map(|n| n as i64)
                        .ok_or_else(|| mlua::Error::runtime(format!("{key}: number expected")))
                };
                let string = |v: Value| -> Result<String> {
                    let s = lua.coerce_string(v)?;
                    s.map(|s| s.to_string_lossy())
                        .ok_or_else(|| mlua::Error::runtime(format!("{key}: string expected")))
                };
                let changed = match key.as_str() {
                    // PopTracker: integers count as `> 0`, anything else by Lua truthiness.
                    "Active" => {
                        let on = match value {
                            Value::Integer(n) => n > 0,
                            v => !matches!(v, Value::Nil | Value::Boolean(false)),
                        };
                        state(lua).items[this.0].set_active(on)
                    }
                    "CurrentStage" => {
                        let n = number(value)?;
                        state(lua).items[this.0].set_current_stage(n)
                    }
                    "AcquiredCount" => {
                        let n = number(value)?;
                        state(lua).items[this.0].set_acquired_count(n)
                    }
                    "MinCount" => {
                        let n = number(value)?;
                        state(lua).items[this.0].set_min_count(n)
                    }
                    "MaxCount" => {
                        let n = number(value)?;
                        state(lua).items[this.0].set_max_count(n)
                    }
                    "Increment" => {
                        state(lua).items[this.0].increment = number(value)?;
                        false
                    }
                    "Decrement" => {
                        state(lua).items[this.0].decrement = number(value)?;
                        false
                    }
                    // Overlay changes emit `onChange` too, so they fire watches.
                    "BadgeText" => {
                        let t = string(value)?;
                        let mut st = state(lua);
                        t != std::mem::replace(&mut st.items[this.0].badge_text, t.clone())
                    }
                    "BadgeTextColor" => {
                        let t = string(value)?;
                        let mut st = state(lua);
                        t != std::mem::replace(&mut st.items[this.0].badge_text_color, t.clone())
                    }
                    // Display only (`onDisplayChange`): no logic, no watches.
                    "Icon" => {
                        let icon = match value {
                            Value::Nil => None,
                            v => Some(string(v)?),
                        };
                        state(lua).items[this.0].set_icon(icon);
                        false
                    }
                    _ => {
                        record_unimplemented(lua, &full);
                        return Ok(());
                    }
                };
                record_used(lua, &full);
                if changed {
                    on_change(lua, this.0);
                }
                Ok(())
            },
        );
    }
}

/// Lua handle to a location section (index into `Locations::sections`).
/// Like PopTracker, a `ref` section is its own object here (`ChestCount` 0).
struct SectionRef(usize);

impl UserData for SectionRef {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            if matches!(
                key.as_str(),
                "AccessibilityLevel"
                    | "ChestCount"
                    | "AvailableChestCount"
                    | "FullID"
                    | "Highlight"
            ) {
                record_used(lua, &format!("LocationSection.{key}"));
            }
            if key == "AccessibilityLevel" {
                return Ok(Value::Integer(section_state(lua, this.0).level as i64));
            }
            if key == "FullID" {
                let id = state(lua).locations.sections[this.0].full_id.clone();
                return lua.create_string(id).map(Value::String);
            }
            let st = state(lua);
            let sec = &st.locations.sections[this.0];
            Ok(match key.as_str() {
                "ChestCount" => Value::Integer(sec.item_count),
                "AvailableChestCount" => Value::Integer(sec.available_chest_count()),
                "Highlight" => Value::Integer(st.highlights.get(&this.0).copied().unwrap_or(0)),
                _ => {
                    drop(st);
                    unknown_prop(lua, &format!("LocationSection.{key}"))?
                }
            })
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, this, (key, value): (String, Value)| {
                // PopTracker v0.35.4 src/core/locationsection.cpp:283-290: any number is
                // stored (UI only, no logic change); a change fires section handlers.
                if key == "Highlight" {
                    record_used(lua, "LocationSection.Highlight");
                    let n = lua
                        .coerce_number(value)?
                        .ok_or_else(|| mlua::Error::runtime("Highlight: number expected"))?
                        as i64;
                    let old = state(lua).highlights.insert(this.0, n).unwrap_or(0);
                    if old != n {
                        section_changed(lua, this.0);
                    }
                    return Ok(());
                }
                if key != "AvailableChestCount" {
                    record_unimplemented(lua, &format!("LocationSection.{key}"));
                    return Ok(());
                }
                record_used(lua, "LocationSection.AvailableChestCount");
                let n = lua
                    .coerce_number(value)?
                    .ok_or_else(|| mlua::Error::runtime("AvailableChestCount: number expected"))?;
                let changed = {
                    let mut st = state(lua);
                    let changed = st.locations.sections[this.0].set_available_chest_count(n as i64);
                    st.stale |= changed;
                    changed
                };
                if changed {
                    section_changed(lua, this.0);
                }
                Ok(())
            },
        );
    }
}

/// Lua handle to a location (index into `Locations::locations`).
/// `.AccessibilityLevel` is the location's own rule result (never `Cleared`), like PopTracker.
struct LocationRef(usize);

impl UserData for LocationRef {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            if key == "AccessibilityLevel" {
                record_used(lua, "Location.AccessibilityLevel");
                fresh_levels(lua);
                return Ok(Value::Integer(state(lua).levels.location(this.0) as i64));
            }
            unknown_prop(lua, &format!("Location.{key}"))
        });
    }
}

/// Section `idx` as its Lua `.AccessibilityLevel` / `.AvailableChestCount` read it.
fn section_state(lua: &Lua, idx: usize) -> SectionState {
    fresh_levels(lua);
    let hosted = state(lua).locations.sections[idx].hosted_items.clone();
    let counts: HashMap<String, i64> = hosted
        .into_iter()
        .map(|c| {
            let n = provider_count(lua, &c);
            (c, n)
        })
        .collect();
    let reach = section_reach(lua, idx);
    let st = state(lua);
    SectionState {
        reach,
        level: rules::section_level(&st.locations, &st.levels, idx, |c| counts[c]),
        available: st.locations.sections[idx].available_chest_count(),
    }
}

/// The section a `@` code finds (as `Tracker:FindObjectForCode`), with its state.
pub fn section_for_code(lua: &Lua, code: &str) -> Option<SectionState> {
    let idx = state(lua).locations.find_section(code.strip_prefix('@')?)?;
    Some(section_state(lua, idx))
}

/// Every section and location by full ID, as the Lua reads see them. A duplicate ID
/// keeps the first in load order, which is the one a lookup by that ID finds.
pub fn snapshot(lua: &Lua) -> Snapshot {
    fresh_levels(lua);
    let mut snap = Snapshot::default();
    let n = state(lua).locations.sections.len();
    for i in 0..n {
        let id = state(lua).locations.sections[i].full_id.clone();
        snap.sections
            .entry(id)
            .or_insert_with(|| section_state(lua, i));
    }
    let st = state(lua);
    for (i, loc) in st.locations.locations.iter().enumerate() {
        snap.locations
            .entry(loc.id.clone())
            .or_insert(st.levels.location(i));
    }
    snap
}

/// Whether section `idx` is shown (`Tracker::isVisible(loc, sec)`).
pub fn section_visible(lua: &Lua, idx: usize) -> bool {
    fresh_levels(lua);
    let st = state(lua);
    st.visibility.section(&st.locations, idx)
}

/// The pin state of map location `ml` of location `loc` (`CalculateLocationState`).
pub fn pin_state(lua: &Lua, loc: usize, ml: usize) -> i8 {
    match pin_sections(lua, loc, ml) {
        Some(secs) => rules::pin_state(&secs),
        None => -1,
    }
}

/// The pin highlight of map location `ml` of location `loc` (`CalculateLocationHighlight`).
pub fn location_highlight(lua: &Lua, loc: usize, ml: usize) -> i64 {
    pin_sections(lua, loc, ml).map_or(0, |secs| rules::pin_highlight(&secs))
}

/// [`pin_state`] and [`location_highlight`] in one pass.
pub fn pin_view(lua: &Lua, loc: usize, ml: usize) -> (i8, i64) {
    match pin_sections(lua, loc, ml) {
        Some(secs) => (rules::pin_state(&secs), rules::pin_highlight(&secs)),
        None => (-1, 0),
    }
}

/// The loaded locations and sections.
pub fn locations(lua: &Lua) -> Locations {
    state(lua).locations.clone()
}

/// `Tracker::isReachable(loc, sec)` (tracker.cpp:1162-1168): the rule level of the section
/// `idx` shows (its `ref` target), never `Cleared`. The popover colours section names by it.
fn section_reach(lua: &Lua, idx: usize) -> AccessibilityLevel {
    fresh_levels(lua);
    let st = state(lua);
    (st.locations.real_section(idx)).map_or(AccessibilityLevel::None, |r| st.levels.section(r))
}

/// Every section, by index: its Lua state, whether it shows, and its `Highlight`.
pub fn section_views(lua: &Lua) -> Vec<(SectionState, bool, i64)> {
    fresh_levels(lua);
    let n = state(lua).locations.sections.len();
    (0..n)
        .map(|i| {
            let s = section_state(lua, i);
            let st = state(lua);
            let visible = st.visibility.section(&st.locations, i);
            (s, visible, st.highlights.get(&i).copied().unwrap_or(0))
        })
        .collect()
}

/// What the item a layout code finds shows (`Tracker::getItemByCode`, then
/// `TrackerView::updateItem`); `None` if no item provides `code`.
pub fn item_ui(lua: &Lua, code: &str) -> Option<ItemUi> {
    match find_item(lua, code)? {
        ItemKey::Json(i) => {
            let st = state(lua);
            let item = &st.items[i];
            let mut ui = ItemUi {
                name: item.name.clone(),
                icon: item.icon(),
                overlay: item.badge_text.clone(),
                overlay_color: item.badge_text_color.clone(),
                overlay_bg: item.overlay_background.clone(),
                overlay_align: item.overlay_align.clone(),
                overlay_font_size: item.overlay_font_size,
                overridden: false,
            };
            ui.show_count(item.acquired_count(), item.max_count);
            Some(ui)
        }
        ItemKey::Lua(i) => Some(luaitem::ui(lua, i)),
    }
}

/// The sections pin `ml` of `loc` reads, or `None` when the pin is hidden. An unresolved
/// `ref` (a blank section) is left out. (PopTracker looks the location up by ID, which is
/// `loc` itself: duplicate IDs are renamed at load.)
fn pin_sections(lua: &Lua, loc: usize, ml: usize) -> Option<Vec<PinSection>> {
    fresh_levels(lua);
    let reals: Vec<usize> = {
        let st = state(lua);
        if !st.visibility.map_location(loc, ml) {
            return None;
        }
        let locs = &st.locations;
        locs.locations[loc]
            .sections
            .iter()
            .filter_map(|&s| locs.real_section(s))
            .collect()
    };
    let secs = reals.into_iter().map(|r| {
        let codes = state(lua).locations.sections[r].hosted_items.clone();
        // `getItemByCode(code).getType() != NONE`: some JSON item or LuaItem provides it.
        let hosted = codes
            .iter()
            .filter(|c| {
                !json_providers(&state(lua), c).is_empty() || luaitem::find(lua, c).is_some()
            })
            .map(|c| provider_count(lua, c) != 0)
            .collect();
        let st = state(lua);
        let s = &st.locations.sections[r];
        PinSection {
            visible: st.visibility.sections.get(r).copied().unwrap_or(true),
            cleared: s.available_chest_count() <= 0,
            item_count: s.item_count,
            hosted,
            level: st.levels.section(r),
            highlight: st.highlights.get(&r).copied().unwrap_or(0),
        }
    });
    Some(secs.collect())
}

/// Number of `ScriptHost:AddWatchForCode` watches.
pub fn watch_count(lua: &Lua) -> usize {
    state(lua).watches.len()
}

/// Records `full` and returns a no-op stub for it.
fn unknown_prop(lua: &Lua, full: &str) -> Result<Value> {
    record_unimplemented(lua, full);
    Ok(Value::Function(stub(lua, full.to_owned())?))
}

#[cfg(test)]
mod items {
    use super::*;
    use crate::lua::{api_usage, new_state};
    use std::path::PathBuf;

    fn minipack_state() -> Lua {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let lua = new_state().unwrap();
        install(&lua, Pack::open(&dir).unwrap()).unwrap();
        let ok: bool = lua
            .load(r#"return Tracker:AddItems("items/items.json")"#)
            .eval()
            .unwrap();
        assert!(ok);
        lua
    }

    #[test]
    fn ui_hints_are_kept_in_order_capped_and_unknown_names_logged_once() {
        let lua = minipack_state();
        lua.load(
            r#"Tracker:UiHint("ActivateTab", "Cave")
               Tracker:UiHint("Zoom Overworld", 2.5)
               Tracker:UiHint("Pan Overworld[1]", "100,100")
               Tracker:UiHint("reset", "")
               Tracker:UiHint("Flash", "x")
               Tracker:UiHint("Flash", "y")"#,
        )
        .exec()
        .unwrap();
        let got = hints(&lua);
        let names: Vec<_> = got
            .iter()
            .map(|h| (h.name.as_str(), h.value.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("ActivateTab", "Cave"),
                ("Zoom Overworld", "2.5"),
                ("Pan Overworld[1]", "100,100"),
                ("reset", ""),
                ("Flash", "x"),
                ("Flash", "y"),
            ]
        );
        assert!(got.windows(2).all(|w| w[0].seq < w[1].seq));
        let unimplemented = api_usage(&lua).unimplemented;
        let hint_names: Vec<_> = (unimplemented.iter())
            .filter(|n| n.starts_with("Tracker:UiHint"))
            .collect();
        assert_eq!(hint_names, ["Tracker:UiHint Flash"]);

        lua.load(r#"for i = 1, 100 do Tracker:UiHint("ActivateTab", tostring(i)) end"#)
            .exec()
            .unwrap();
        let got = hints(&lua);
        assert_eq!(got.len(), MAX_HINTS);
        assert_eq!(got[0].value, "37");
        assert_eq!(got[63].value, "100");
    }

    #[test]
    fn add_items_reports_unsupported_types_and_missing_files() {
        let lua = minipack_state();
        assert!(api_usage(&lua).unimplemented.is_empty());
        let ok: bool = lua
            .load(r#"return Tracker:AddItems("items/types.json")"#)
            .eval()
            .unwrap();
        assert!(ok);
        assert!(
            api_usage(&lua)
                .unimplemented
                .contains("item type toggle_badged")
        );
        let ok: bool = lua
            .load(r#"return Tracker:AddItems("items/nope.json")"#)
            .eval()
            .unwrap();
        assert!(!ok);
    }

    #[test]
    fn add_items_reads_jsonc() {
        let lua = minipack_state();
        let active: bool = lua
            .load(
                r#"assert(Tracker:AddItems("items/commented.jsonc"))
                return Tracker:FindObjectForCode("lamp").Active"#,
            )
            .eval()
            .unwrap();
        assert!(!active, "Lamp loaded, inactive");
    }

    #[test]
    fn setting_active_fires_watch_once_and_provides_code() {
        let lua = minipack_state();
        let out: (i64, i64, String, i64) = lua
            .load(
                r#"
                local fired, arg = 0, nil
                ScriptHost:AddWatchForCode("w", "SWORD", function(code) fired = fired + 1; arg = code end)
                local before = Tracker:ProviderCountForCode("sword")
                Tracker:FindObjectForCode("sword").Active = 1
                Tracker:FindObjectForCode("sword").Active = true
                return before, fired, arg, Tracker:ProviderCountForCode("sword")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (0, 1, "SWORD".into(), 1));
    }

    #[test]
    fn find_object_for_unknown_code_is_nil() {
        let lua = minipack_state();
        let v: Value = lua
            .load(r#"return Tracker:FindObjectForCode("nope")"#)
            .eval()
            .unwrap();
        assert!(v.is_nil());
    }

    #[test]
    fn current_stage_get_set_clamps_and_drives_provider_count() {
        let lua = minipack_state();
        let out: (i64, i64, i64, i64, i64) = lua
            .load(
                r#"
                local mode = Tracker:FindObjectForCode("mode")
                local a = mode.CurrentStage
                mode.CurrentStage = 0
                local b = Tracker:ProviderCountForCode("mode_a")
                mode.CurrentStage = 99
                local gloves = Tracker:FindObjectForCode("glove2")
                local off = Tracker:ProviderCountForCode("glove1")
                gloves.CurrentStage = 1
                return a, b, mode.CurrentStage, off, Tracker:ProviderCountForCode("glove1")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (1, 1, 1, 0, 1));
    }

    #[test]
    fn watches_fire_nested_and_replace_by_name() {
        let lua = minipack_state();
        let log: String = lua
            .load(
                r#"
                local log = {}
                ScriptHost:AddWatchForCode("a", "sword", function() table.insert(log, "old") end)
                ScriptHost:AddWatchForCode("a", "sword", function(c)
                    table.insert(log, c)
                    Tracker:FindObjectForCode("glove1").CurrentStage = 2
                end)
                ScriptHost:AddWatchForCode("b", "glove2", function(c) table.insert(log, c) end)
                Tracker:FindObjectForCode("sword").Active = true
                return table.concat(log, ",")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(log, "sword,glove2");
    }

    #[test]
    fn failing_watch_is_reported_once_and_stops_the_rest_of_that_change() {
        let lua = minipack_state();
        let log: String = lua
            .load(
                r#"
                local log = {}
                ScriptHost:AddWatchForCode("bad", "sword", function() error("boom") end)
                ScriptHost:AddWatchForCode("after", "sword", function(c) table.insert(log, c) end)
                ScriptHost:AddWatchForCode("g", "glove1", function(c) table.insert(log, c) end)
                Tracker:FindObjectForCode("sword").Active = true
                table.insert(log, "|")
                Tracker:FindObjectForCode("glove1").CurrentStage = 1
                return table.concat(log, ",")
                "#,
            )
            .eval()
            .unwrap();
        // Like PopTracker: the error ends that change's watch round (no "sword" from
        // "after"), the setter itself does not raise, and the next change fires normally.
        assert_eq!(log, "|,glove1");
        let errors = crate::lua::script_errors(&lua);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("watch callback for code sword failed:")
                && errors[0].contains("boom"),
            "{errors:?}"
        );
    }

    // PopTracker v0.35.4 luaglue _luamethod.17.h:87-90 refs any value as a LuaRef (nil gives
    // LUA_REFNIL, which LuaRef::valid() accepts, luaref.h:7), so scripthost.cpp:324-336 adds a
    // watch with a nil callback (FRLG 4.1.3 watch.lua:42 does); calling it fails like any error.
    #[test]
    fn a_nil_callback_is_added_and_fails_when_called() {
        let lua = minipack_state();
        let name: String = lua
            .load(
                r#"local name = ScriptHost:AddWatchForCode("nil", "sword", undefined_function)
                ScriptHost:AddOnFrameHandler("nil", nil)
                ScriptHost:AddOnLocationSectionChangedHandler("nil", nil)
                Tracker:FindObjectForCode("sword").Active = true
                return name"#,
            )
            .eval()
            .unwrap();
        assert_eq!(name, "nil");
        run_frames(&lua, 0.0);
        let errors = crate::lua::script_errors(&lua);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors
                .iter()
                .all(|e| e.contains("attempt to call a nil value")),
            "{errors:?}"
        );
    }

    // PopTracker v0.35.4 src/core/scripthost.cpp:132-139 (a "*" watch matches every item
    // and gets its codes string, jsonitem.cpp:19-31) and tracker.cpp:744-749 (BulkUpdate replay).
    #[test]
    fn wildcard_watch_fires_once_per_change_with_the_items_codes() {
        let lua = minipack_state();
        let log: String = lua
            .load(
                r#"
                local log = {}
                ScriptHost:AddWatchForCode("all", "*", function(c) table.insert(log, c) end)
                local sword = Tracker:FindObjectForCode("sword")
                sword.Active = true
                sword.Active = true
                Tracker:FindObjectForCode("glove1").CurrentStage = 1
                Tracker.BulkUpdate = true
                sword.Active = false
                Tracker:FindObjectForCode("bow").CurrentStage = 0
                sword.Active = true
                table.insert(log, "[")
                Tracker.BulkUpdate = false
                return table.concat(log, "|")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(log, "sword|glove1, glove2|[|bow, silver_bow|sword");
        assert!(api_usage(&lua).unimplemented.is_empty());
    }

    #[test]
    fn bulk_update_defers_watches_and_replays_them_deduplicated_by_last_change() {
        let lua = minipack_state();
        let log: (String, String) = lua
            .load(
                r#"
                local log = {}
                ScriptHost:AddWatchForCode("s", "sword", function(c) table.insert(log, c) end)
                ScriptHost:AddWatchForCode("g", "glove1", function(c) table.insert(log, c) end)
                Tracker.BulkUpdate = true
                Tracker:FindObjectForCode("sword").Active = true
                Tracker:FindObjectForCode("glove1").CurrentStage = 1
                Tracker:FindObjectForCode("sword").Active = false
                Tracker.BulkUpdate = true
                local during = table.concat(log, ",")
                Tracker.BulkUpdate = false
                return during, table.concat(log, ",")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(log, (String::new(), "glove1,sword".into()));
    }

    #[test]
    fn changes_made_while_replaying_bulk_updates_fire_in_the_same_replay() {
        let lua = minipack_state();
        let log: (String, bool) = lua
            .load(
                r#"
                local log, bulk = {}, nil
                ScriptHost:AddWatchForCode("s", "sword", function(c)
                    table.insert(log, c)
                    if bulk == nil then bulk = Tracker.BulkUpdate end
                    Tracker:FindObjectForCode("glove1").CurrentStage = 1
                end)
                ScriptHost:AddWatchForCode("g", "glove1", function(c) table.insert(log, c) end)
                Tracker.BulkUpdate = true
                Tracker:FindObjectForCode("sword").Active = true
                Tracker.BulkUpdate = false
                Tracker:FindObjectForCode("sword").Active = false
                return table.concat(log, ","), bulk
                "#,
            )
            .eval()
            .unwrap();
        // The glove change during replay is queued (BulkUpdate is still on) and replayed
        // next; the later sword change fires directly (glove1 does not change again).
        assert_eq!(log, ("sword,glove1,sword".into(), true));
    }

    #[test]
    fn releasing_bulk_update_inside_its_replay_is_a_no_op() {
        let lua = minipack_state();
        let out: (String, bool, bool) = lua
            .load(
                r#"
                local log, during = {}, nil
                ScriptHost:AddWatchForCode("s", "sword", function(c)
                    table.insert(log, c)
                    Tracker.BulkUpdate = false
                    if during == nil then during = Tracker.BulkUpdate end
                    Tracker:FindObjectForCode("glove1").CurrentStage = 1
                end)
                ScriptHost:AddWatchForCode("g", "glove1", function(c)
                    table.insert(log, c)
                    Tracker.BulkUpdate = false
                end)
                Tracker.BulkUpdate = true
                Tracker:FindObjectForCode("sword").Active = true
                Tracker.BulkUpdate = false
                return table.concat(log, ","), during, Tracker.BulkUpdate
                "#,
            )
            .eval()
            .unwrap();
        // The nested release changes nothing: the outer replay keeps draining (including
        // the glove change queued meanwhile), then switches BulkUpdate off once.
        assert_eq!(out, ("sword,glove1".into(), true, false));
    }

    #[test]
    fn unknown_item_property_is_a_recorded_stub() {
        let lua = minipack_state();
        lua.load(
            r#"
            local sword = Tracker:FindObjectForCode("sword")
            sword:SetOverlay("x")
            sword.IconMods = "y"
            "#,
        )
        .exec()
        .unwrap();
        let u = api_usage(&lua).unimplemented;
        assert!(u.contains("JsonItem.SetOverlay"));
        assert!(u.contains("JsonItem.IconMods"));
    }

    fn typed_state() -> Lua {
        let lua = minipack_state();
        lua.load(r#"assert(Tracker:AddItems("items/types.json"))"#)
            .exec()
            .unwrap();
        lua
    }

    // PopTracker 0.35.4 src/core/jsonitem.cpp:408-438 (get), 536-563 (set).
    #[test]
    fn ui_properties_round_trip_and_record_as_used() {
        let lua = typed_state();
        let out: (String, String, String, String, String, String) = lua
            .load(
                r##"
                local m = Tracker:FindObjectForCode("marker")
                local icon = m.Icon
                m.BadgeText = 12
                m.BadgeTextColor = "#00ff00"
                m.Icon = "images/other.png"
                local over = m.Icon
                m.Icon = nil
                return m.Type, icon, m.BadgeText, m.BadgeTextColor, over, m.Icon
                "##,
            )
            .eval()
            .unwrap();
        assert_eq!(
            out,
            (
                "static".into(),
                "images/marker.png".into(),
                "12".into(),
                "#00ff00".into(),
                "images/other.png".into(),
                String::new()
            )
        );
        let usage = api_usage(&lua);
        for key in ["Type", "BadgeText", "BadgeTextColor", "Icon"] {
            assert!(usage.used.contains(&format!("JsonItem.{key}")), "{key}");
        }
        assert!(
            !usage
                .unimplemented
                .iter()
                .any(|u| u.starts_with("JsonItem.")),
            "{:?}",
            usage.unimplemented
        );
    }

    // jsonitem.h:259-295: overlay changes emit onChange, so code watches fire;
    // jsonitem.cpp:536-556: Icon only emits onDisplayChange.
    #[test]
    fn badge_text_changes_fire_watches_and_icon_does_not() {
        let lua = typed_state();
        let fired: i64 = lua
            .load(
                r##"
                local fired = 0
                ScriptHost:AddWatchForCode("w", "marker", function() fired = fired + 1 end)
                local m = Tracker:FindObjectForCode("marker")
                m.BadgeText = "a"
                m.BadgeText = "a"
                m.BadgeTextColor = "#fff"
                m.Icon = "x.png"
                return fired
                "##,
            )
            .eval()
            .unwrap();
        assert_eq!(fired, 2);
    }

    // jsonitem.h:274-288: SetOverlayAlign/SetOverlayFontSize store the value and emit
    // onChange only when it differs (Celeste's hint and death-counter items call them).
    #[test]
    fn overlay_align_and_font_size_fire_watches_on_change() {
        let lua = typed_state();
        let fired: i64 = lua
            .load(
                r##"
                local fired = 0
                ScriptHost:AddWatchForCode("w", "marker", function() fired = fired + 1 end)
                local m = Tracker:FindObjectForCode("marker")
                m:SetOverlayAlign("left")
                m:SetOverlayAlign("left")
                m:SetOverlayFontSize(14)
                m:SetOverlayFontSize(14)
                return fired
                "##,
            )
            .eval()
            .unwrap();
        assert_eq!(fired, 2);
        let u = api_usage(&lua);
        assert!(u.used.contains("JsonItem:SetOverlayAlign"));
        assert!(
            !u.unimplemented.iter().any(|n| n.starts_with("JsonItem")),
            "{:?}",
            u.unimplemented
        );
    }

    // jsonitem.cpp:373-404 (get) and 441-535 (set).
    #[test]
    fn consumable_counts_from_lua() {
        let lua = typed_state();
        let out: (i64, i64, i64, i64, i64, i64, i64, bool) = lua
            .load(
                r#"
                local fired = 0
                ScriptHost:AddWatchForCode("w", "arrow", function() fired = fired + 1 end)
                local a = Tracker:FindObjectForCode("arrow")
                a.AcquiredCount = a.AcquiredCount + a.Increment * 3
                a.AcquiredCount = 3
                a.MaxCount = 2
                local h = Tracker:FindObjectForCode("heart")
                return a.AcquiredCount, Tracker:ProviderCountForCode("arrow"), fired,
                    h.MinCount, h.MaxCount, h.Increment, a.MaxCount, a.Active
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (2, 2, 2, 1, 5, 2, 2, true));
    }

    // tracker.cpp:261-300 (parts → composite, initial state) and 215-247 (composite → parts).
    #[test]
    fn composite_follows_its_parts_and_drives_them() {
        let lua = typed_state();
        let out: (i64, i64, i64, i64, bool, bool, i64) = lua
            .load(
                r#"
                local fired = 0
                ScriptHost:AddWatchForCode("w", "grab", function() fired = fired + 1 end)
                local g = Tracker:FindObjectForCode("grab")
                local initial = g.CurrentStage
                Tracker:FindObjectForCode("l_grab").Active = true
                local both = g.CurrentStage
                local count = Tracker:ProviderCountForCode("grab")
                g.CurrentStage = 0
                return initial, both, count, fired,
                    Tracker:FindObjectForCode("l_grab").Active,
                    Tracker:FindObjectForCode("r_grab").Active,
                    Tracker:ProviderCountForCode("grab")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (2, 3, 2, 2, false, false, 0));
    }

    // jsonitem.cpp:474: `CurrentStage =` reads the value with `luaL_checknumber`, which
    // raises a Lua error for nil (docs/m0-report.md "CurrentStage = nil"); we do the same.
    #[test]
    fn current_stage_nil_is_a_lua_error_like_poptracker() {
        let lua = minipack_state();
        let err = lua
            .load(r#"Tracker:FindObjectForCode("bow").CurrentStage = nil"#)
            .exec()
            .unwrap_err();
        assert!(err.to_string().contains("number expected"), "{err}");
        let ok: i64 = lua
            .load(r#"local b = Tracker:FindObjectForCode("bow"); b.CurrentStage = "0"; return b.CurrentStage"#)
            .eval()
            .unwrap();
        assert_eq!(ok, 0, "numeric strings are numbers to luaL_checknumber");
    }

    #[test]
    fn tracker_guard_still_catches_unknown_methods() {
        let lua = minipack_state();
        lua.load("Tracker:AddClasses('x')").exec().unwrap();
        assert!(api_usage(&lua).unimplemented.contains("Tracker:AddClasses"));
    }

    #[test]
    fn states_have_separate_items() {
        let a = minipack_state();
        let b = minipack_state();
        a.load(r#"Tracker:FindObjectForCode("sword").Active = true"#)
            .exec()
            .unwrap();
        let n: i64 = b
            .load(r#"return Tracker:ProviderCountForCode("sword")"#)
            .eval()
            .unwrap();
        assert_eq!(n, 0);
    }

    // tracker.cpp:948-979 (changeItemState): the item a code finds changes like a Lua
    // write, so watches fire and logic goes stale; the result is the state to pin.
    #[test]
    fn click_item_fires_watches_marks_logic_stale_and_returns_the_pin() {
        let lua = minipack_state();
        lua.load(r#"fired = 0; ScriptHost:AddWatchForCode("w", "sword", function() fired = fired + 1 end)"#)
            .exec()
            .unwrap();
        fresh_levels(&lua);
        let pin = click_item(&lua, "SWORD", Action::Primary);
        assert_eq!(
            pin,
            Some((
                "sword".to_owned(),
                ItemPin {
                    active: true,
                    stage: 0,
                    count: 0
                }
            )),
            "keyed by the item's declared code"
        );
        assert!(state(&lua).stale);
        assert_eq!(
            click_item(&lua, "sword", Action::Primary),
            None,
            "no change, no pin"
        );
        assert_eq!(click_item(&lua, "nope", Action::Primary), None);
        let fired: i64 = lua.globals().get("fired").unwrap();
        assert_eq!(fired, 1);
        assert_eq!(provider_count(&lua, "sword"), 1);
    }

    // jsonitem.cpp:348-358 plus tracker.cpp:215-247: a composite click drives its parts.
    #[test]
    fn click_composite_drives_its_parts() {
        let lua = typed_state();
        let (_, pin) = click_item(&lua, "grab", Action::Primary).unwrap();
        assert_eq!((pin.active, pin.stage), (true, 3), "right part starts on");
        assert_eq!(
            click_item(&lua, "grab", Action::Secondary).unwrap().1.stage,
            1
        );
        let (l, r): (bool, bool) = lua
            .load(r#"return Tracker:FindObjectForCode("l_grab").Active, Tracker:FindObjectForCode("r_grab").Active"#)
            .eval()
            .unwrap();
        assert_eq!((l, r), (true, false));
        assert_eq!(click_item(&lua, "marker", Action::Primary), None, "static");
    }

    // luaitem.cpp:257-298: right/back → OnRightClickFunc, middle → OnMiddleClickFunc,
    // left/forward → OnLeftClickFunc, each with the item; errors are logged. Not pinned.
    #[test]
    fn click_lua_item_calls_its_click_funcs() {
        let lua = minipack_state();
        lua.load(
            r#"
            log = {}
            local i = ScriptHost:CreateLuaItem()
            i.Name = "L"
            i.PotentialCodes = {"lua"}
            i.OnLeftClickFunc = function(self) table.insert(log, "left " .. self.Name) end
            i.OnRightClickFunc = function(self) table.insert(log, "right") end
            i.OnMiddleClickFunc = function(self) error("boom") end
            local quiet = ScriptHost:CreateLuaItem()
            quiet.PotentialCodes = {"quiet"}
            "#,
        )
        .exec()
        .unwrap();
        for a in [
            Action::Primary,
            Action::Next,
            Action::Secondary,
            Action::Prev,
            Action::Toggle,
        ] {
            assert_eq!(click_item(&lua, "lua", a), None);
        }
        assert_eq!(click_item(&lua, "quiet", Action::Primary), None);
        let log: String = lua.load("return table.concat(log, ',')").eval().unwrap();
        assert_eq!(log, "left L,left L,right,right");
        let errors = crate::lua::script_errors(&lua);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("Error calling Item:onMiddleClick:"),
            "{errors:?}"
        );
    }
}

#[cfg(test)]
mod locations {
    use super::*;
    use crate::lua::{api_usage, new_state};
    use std::path::PathBuf;

    fn minipack_state() -> Lua {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let lua = new_state().unwrap();
        install(&lua, Pack::open(&dir).unwrap()).unwrap();
        let ok: bool = lua
            .load(
                r#"return Tracker:AddItems("items/items.json")
                    and Tracker:AddLocations("locations/locations.json")"#,
            )
            .eval()
            .unwrap();
        assert!(ok);
        lua
    }

    #[test]
    fn section_lookup_exposes_counts_and_full_id() {
        let lua = minipack_state();
        let out: (i64, i64, String, String) = lua
            .load(
                r#"
                local s = Tracker:FindObjectForCode("@Overworld/Cave/Chest")
                local inner = Tracker:FindObjectForCode("@Cave/\u{200b}Inner/\u{200b}Item")
                return s.ChestCount, s.AvailableChestCount, s.FullID, inner.FullID
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(
            out,
            (
                3,
                3,
                "Overworld/Cave/Chest".into(),
                "Overworld/Cave/\u{200b}Inner/\u{200b}Item".into()
            )
        );
    }

    #[test]
    fn available_chest_count_writes_are_clamped_and_shared() {
        let lua = minipack_state();
        let out: (i64, i64, i64) = lua
            .load(
                r#"
                local a = Tracker:FindObjectForCode("@Overworld/Cave/Chest")
                local b = Tracker:FindObjectForCode("@Cave/Chest")
                a.AvailableChestCount = a.AvailableChestCount - 1
                local x = b.AvailableChestCount
                b.AvailableChestCount = -5
                local y = a.AvailableChestCount
                a.AvailableChestCount = 99
                return x, y, b.AvailableChestCount
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (2, 2, 3));
    }

    #[test]
    fn at_codes_find_locations_and_never_items() {
        let lua = minipack_state();
        let out: (bool, bool, bool, bool) = lua
            .load(
                r#"
                return Tracker:FindObjectForCode("@Overworld/Cave") ~= nil,
                    Tracker:FindObjectForCode("@sword") == nil,
                    Tracker:FindObjectForCode("Overworld/Cave/Chest") == nil,
                    Tracker:FindObjectForCode("@Overworld/Cave/Nope") == nil
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (true, true, true, true));
    }

    #[test]
    fn unknown_section_and_location_props_are_recorded_stubs() {
        let lua = minipack_state();
        lua.load(
            r#"
            local s = Tracker:FindObjectForCode("@Overworld/Cave/Chest")
            local _ = s.Owner
            s.CapturedItem = 1
            local _ = Tracker:FindObjectForCode("@Overworld").Owner
            "#,
        )
        .exec()
        .unwrap();
        let u = api_usage(&lua).unimplemented;
        assert!(u.contains("LocationSection.Owner"));
        assert!(u.contains("LocationSection.CapturedItem"));
        assert!(u.contains("Location.Owner"));
        assert!(u.contains("location parent"));
    }

    /// `minipack_state` plus the fixture's `scripts/logic.lua` and `json` as extra locations.
    fn rules_state(json: &str) -> Lua {
        let lua = minipack_state();
        let logic = state(&lua).pack.read_text("scripts/logic.lua").unwrap();
        lua.load(logic).exec().unwrap();
        state(&lua)
            .locations
            .add_json(&serde_json::from_str(json).unwrap())
            .unwrap();
        lua
    }

    #[test]
    fn section_highlight_round_trips_like_poptracker() {
        let lua = minipack_state();
        let (before, after, other, err): (i64, i64, i64, String) = lua
            .load(
                r#"
                local s = Tracker:FindObjectForCode("@Overworld/Cave/Chest")
                local before = s.Highlight
                s.Highlight = Highlight.Priority
                local ok, e = pcall(function() s.Highlight = "high" end)
                assert(not ok)
                return before, Tracker:FindObjectForCode("@Overworld/Cave/Chest").Highlight,
                    Highlight.Avoid, tostring(e)
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!((before, after, other), (0, 3, -1));
        assert!(err.contains("number expected"), "{err}");
        let u = api_usage(&lua);
        assert!(u.used.contains("LocationSection.Highlight"));
        // The minipack's own `location parent` gap is the only one.
        assert_eq!(u.unimplemented.len(), 1, "{:?}", u.unimplemented);
    }

    // PopTracker v0.35.4: sections emit onChange on a cleared-count or highlight change
    // (locationsection.cpp:265-291), queued under BulkUpdate (tracker.cpp:463-470, 758-762);
    // each handler gets the section (scripthost.cpp:154-172).
    #[test]
    fn section_changed_handlers_fire_on_chest_count_and_highlight_changes() {
        let lua = minipack_state();
        let (log, during): (String, i64) = lua
            .load(
                r#"
                local log = {}
                ScriptHost:AddOnLocationSectionChangedHandler("h", function(s)
                    table.insert(log, s.FullID .. "=" .. s.AvailableChestCount .. "/" .. s.Highlight)
                end)
                local s = Tracker:FindObjectForCode("@Overworld/Cave/Chest")
                s.AvailableChestCount = 3
                s.AvailableChestCount = 2
                s.Highlight = Highlight.Priority
                s.Highlight = Highlight.Priority
                Tracker.BulkUpdate = true
                s.AvailableChestCount = 1
                s.AvailableChestCount = 0
                local during = #log
                Tracker.BulkUpdate = false
                return table.concat(log, ","), during
                "#,
            )
            .eval()
            .unwrap();
        let id = "Overworld/Cave/Chest";
        assert_eq!(
            log,
            format!("{id}=2/0,{id}=2/3,{id}=0/3,{id}=0/3"),
            "no change, no call; bulk changes are replayed in order, not deduplicated"
        );
        assert_eq!(during, 2);
    }

    #[test]
    fn active_variant_is_read_only_and_open_link_is_a_no_op() {
        let lua = minipack_state();
        let (variant, opened, write_err): (String, bool, String) = lua
            .load(
                r#"
                local ok, e = pcall(function() Tracker.ActiveVariantUID = "x" end)
                assert(not ok)
                return Tracker.ActiveVariantUID, Tracker:OpenLink("https://example.com", ""), tostring(e)
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(variant, "standard");
        assert!(!opened);
        assert!(write_err.contains("read-only"), "{write_err}");
        let u = api_usage(&lua);
        assert!(u.used.contains("Tracker.ActiveVariantUID"));
        assert!(u.used.contains("Tracker:OpenLink"));
        assert_eq!(u.unimplemented.len(), 1, "{:?}", u.unimplemented);
    }

    #[test]
    fn accessibility_level_enum_is_global() {
        let lua = minipack_state();
        let v: Vec<i64> = lua
            .load(
                r#"local L = AccessibilityLevel
                return {L.None, L.Partial, L.Inspect, L.SequenceBreak, L.Normal, L.Cleared}"#,
            )
            .eval()
            .unwrap();
        assert_eq!(v, [0, 1, 3, 5, 6, 7]);
    }

    #[test]
    fn levels_follow_item_and_chest_changes() {
        let lua = minipack_state();
        let out: Vec<i64> = lua
            .load(
                r#"
                local s = Tracker:FindObjectForCode("@Forms/Str/S")
                local loc = Tracker:FindObjectForCode("@Forms/Str")
                local out = {s.AccessibilityLevel, loc.AccessibilityLevel}
                Tracker:FindObjectForCode("sword").Active = true
                table.insert(out, s.AccessibilityLevel)
                table.insert(out, loc.AccessibilityLevel)
                s.AvailableChestCount = 0
                table.insert(out, s.AccessibilityLevel)
                table.insert(out, loc.AccessibilityLevel)
                return out
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, [0, 0, 6, 6, 7, 6]);
    }

    #[test]
    fn rule_funcs_get_string_args_and_results_count_like_poptracker() {
        let lua = rules_state("[]");
        let mut env = LuaEnv {
            lua: &lua,
            memo: HashMap::new(),
        };
        let mut call = |name: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            env.call(name, &args)
        };
        assert_eq!(call("value", &["2.9"]), 2, "numeric string, truncated");
        assert_eq!(call("value", &["-1.5"]), -1);
        assert_eq!(call("value", &["true"]), 1);
        assert_eq!(call("value", &["nil"]), 0);
        assert_eq!(call("value", &["yes"]), 0);
        assert_eq!(call("has", &["shield"]), 1, "initially active");
        assert_eq!(call("has", &["shield", "2"]), 0);
        assert_eq!(call("missing", &[]), 0);
        assert_eq!(call("boom", &[]), 0);
    }

    /// Rule code counts include LuaItems (PopTracker v0.35.4 src/core/tracker.cpp:605-611).
    #[test]
    fn lua_item_counts_satisfy_rule_codes() {
        let lua = rules_state(
            r#"[{ "name": "L", "sections": [
                { "name": "Two", "access_rules": ["x:2"] },
                { "name": "Three", "access_rules": ["x:3"] }
            ]}]"#,
        );
        let out: (i64, i64) = lua
            .load(
                r#"
                local i = ScriptHost:CreateLuaItem()
                i.PotentialCodes = {"x"}
                i.ProvidesCodeFunc = function() return 2 end
                return Tracker:FindObjectForCode("@L/Two").AccessibilityLevel,
                    Tracker:FindObjectForCode("@L/Three").AccessibilityLevel
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (6, 0));
    }

    #[test]
    fn erroring_func_fails_its_group_once_per_evaluation() {
        let lua = rules_state(
            r#"[{ "name": "F", "sections": [
                { "name": "A", "access_rules": ["$boom", "[$boom],sword"] },
                { "name": "B", "access_rules": ["$boom,sword"] },
                { "name": "C", "access_rules": ["$has|sword"] }
            ]}]"#,
        );
        let out: (i64, i64, i64, i64) = lua
            .load(
                r#"
                local function at(p) return Tracker:FindObjectForCode(p).AccessibilityLevel end
                Tracker:FindObjectForCode("sword").Active = true
                return at("@F/A"), at("@F/B"), at("@F/C"), boom_calls
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (5, 0, 6, 1));
    }

    #[test]
    fn level_rules_map_func_results_to_levels_like_poptracker() {
        // PopTracker v0.35.4 src/core/tracker.cpp:1123-1124: `^$f|a` is
        // `static_cast<AccessibilityLevel>(ProviderCountForCode("$f|a"))`, the same cached
        // count as `$f|a` (tracker.cpp:571-586, :158-163): numbers truncated, true = 1,
        // anything else 0. Values outside the enum behave as met (only 0/3/5 are tested).
        let lua = rules_state(
            r#"[{ "name": "F", "sections": [
                { "name": "normal", "access_rules": ["^$value|6"] },
                { "name": "seqbreak", "access_rules": ["^$value|5.9"] },
                { "name": "inspect", "access_rules": ["^$value|3"] },
                { "name": "inspect_braces", "access_rules": ["{^$value|3}"] },
                { "name": "true_is_partial_met", "access_rules": ["^$value|true"] },
                { "name": "off_enum_met", "access_rules": ["^$value|2"] },
                { "name": "nil", "access_rules": ["^$value|nil"] },
                { "name": "none_optional", "access_rules": ["[^$value|0]"] },
                { "name": "boom", "access_rules": ["^$boom", "[^$boom],sword"] },
                { "name": "boom_count", "access_rules": ["$boom"] }
            ]}]"#,
        );
        let out: Vec<i64> = lua
            .load(
                r#"
                Tracker:FindObjectForCode("sword").Active = true
                local out = {}
                for _, n in ipairs({"normal", "seqbreak", "inspect", "inspect_braces",
                        "true_is_partial_met", "off_enum_met", "nil", "none_optional",
                        "boom", "boom_count"}) do
                    table.insert(out, Tracker:FindObjectForCode("@F/" .. n).AccessibilityLevel)
                end
                table.insert(out, boom_calls)
                return out
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, [6, 5, 3, 3, 6, 6, 0, 5, 5, 0, 1]);
        assert!(!api_usage(&lua).unimplemented.contains("access rule ^$func"));
    }

    #[test]
    fn add_locations_reads_jsonc() {
        let lua = minipack_state();
        let count: i64 = lua
            .load(
                r#"assert(Tracker:AddLocations("locations/commented.jsonc"))
                return Tracker:FindObjectForCode("@Docks/Crate").ChestCount"#,
            )
            .eval()
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn add_locations_reports_missing_files() {
        let lua = minipack_state();
        let ok: bool = lua
            .load(r#"return Tracker:AddLocations("locations/nope.json")"#)
            .eval()
            .unwrap();
        assert!(!ok);
    }

    /// The ID of the location `path` finds.
    fn loc(lua: &Lua, path: &str) -> String {
        let st = state(lua);
        st.locations.locations[st.locations.find_location(path).unwrap()]
            .id
            .clone()
    }

    // maptooltip.cpp:246-270 and locationsection.cpp:153-173: a click on a `ref` section
    // clears or un-clears one chest of the real one; handlers fire and logic goes stale.
    #[test]
    fn click_section_clears_one_chest_of_the_real_section() {
        let lua = minipack_state();
        lua.load(
            r#"log = {}
            ScriptHost:AddOnLocationSectionChangedHandler("h", function(s)
                table.insert(log, s.FullID .. "=" .. s.AvailableChestCount)
            end)"#,
        )
        .exec()
        .unwrap();
        fresh_levels(&lua);
        let town = loc(&lua, "Overworld/Town");
        let id = "Overworld/Cave/Chest".to_owned();
        let c = click_section(&lua, &town, 0, true);
        assert_eq!(c.section, Some((id.clone(), 1)));
        assert!(c.items.is_empty());
        assert!(state(&lua).stale);
        click_section(&lua, &town, 0, true);
        click_section(&lua, &town, 0, true);
        assert_eq!(
            click_section(&lua, &town, 0, true),
            SectionClick::default(),
            "all cleared"
        );
        assert_eq!(
            click_section(&lua, &town, 0, false).section,
            Some((id.clone(), 2))
        );
        assert_eq!(
            click_section(&lua, &town, 1, true),
            SectionClick::default(),
            "unresolved ref"
        );
        assert_eq!(click_section(&lua, &town, 9, true), SectionClick::default());
        let log: String = lua.load("return table.concat(log, ',')").eval().unwrap();
        assert_eq!(log, format!("{id}=2,{id}=1,{id}=0,{id}=1"));
    }

    // maptooltip.cpp:255-262 with a JSON hosted item: the click pins its final state
    // alongside the whole group's cleared count.
    #[test]
    fn click_clear_as_group_section_pins_hosted_json_items() {
        let lua = minipack_state();
        lua.load(r#"assert(Tracker:AddLocations("locations/group.json"))"#)
            .exec()
            .unwrap();
        let altar = loc(&lua, "Altar");
        let id = "Altar/Offering".to_owned();
        let on = ItemPin {
            active: true,
            stage: 0,
            count: 0,
        };
        let off = ItemPin {
            active: false,
            ..on
        };
        assert_eq!(
            click_section(&lua, &altar, 0, true),
            SectionClick {
                items: vec![("sword".into(), on)],
                section: Some((id.clone(), 2)),
            }
        );
        assert_eq!(provider_count(&lua, "sword"), 1);
        assert_eq!(
            click_section(&lua, &altar, 0, false),
            SectionClick {
                items: vec![("sword".into(), off)],
                section: Some((id, 0)),
            }
        );
    }

    // maptooltip.cpp:255-262: with clear_as_group the hosted items get Primary (clear) or
    // Secondary (un-clear) first; locationsection.cpp:156,167 then clear all chests at once.
    #[test]
    fn click_clear_as_group_section_clicks_hosted_items() {
        let lua = minipack_state();
        lua.load(
            r#"log = {}
            local a = ScriptHost:CreateLuaItem()
            a.PotentialCodes = {"boss_a"}
            a.OnLeftClickFunc = function() table.insert(log, "a left") end
            a.OnRightClickFunc = function() table.insert(log, "a right") end"#,
        )
        .exec()
        .unwrap();
        let cave = loc(&lua, "Overworld/Cave");
        assert_eq!(
            click_section(&lua, &cave, 1, true),
            SectionClick::default(),
            "no chests"
        );
        click_section(&lua, &cave, 1, false);
        let log: String = lua.load("return table.concat(log, ',')").eval().unwrap();
        assert_eq!(log, "a left,a right");

        let chest = state(&lua).locations.find_section("Cave/Chest").unwrap();
        let mut s = state(&lua).locations.sections[chest].clone();
        s.clear_as_group = true;
        assert!(s.click(true));
        assert_eq!(s.cleared(), s.item_count);
        assert!(s.click(false));
        assert_eq!(s.cleared(), 0);
    }
}

#[cfg(test)]
mod ui {
    use super::*;
    use crate::engine::PackEngine;
    use crate::pack::locations::Shape;
    use std::path::PathBuf;

    fn minipack() -> PackEngine {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        PackEngine::load(Pack::open(&dir).unwrap()).unwrap()
    }

    fn eval<T: mlua::FromLuaMulti>(lua: &Lua, code: &str) -> T {
        lua.load(code).eval().unwrap()
    }

    #[test]
    fn init_merges_layouts_and_replaces_maps_by_name() {
        let e = minipack();
        let layouts = layouts(e.lua());
        let keys: Vec<_> = layouts.keys().map(String::as_str).collect();
        assert_eq!(keys, ["tracker_default", "shared_items", "settings_popup"]);
        assert_eq!(layouts["tracker_default"]["type"], "container");
        let maps = maps(e.lua());
        assert_eq!(maps.keys().collect::<Vec<_>>(), ["inset", "world"]);
        assert_eq!(
            maps["world"],
            MapDef {
                img: "images/world.png".into(),
                location_size: 24,
                location_border_thickness: 2,
                location_shape: Shape::Diamond,
            }
        );
        assert_eq!(
            maps["inset"],
            MapDef {
                img: "images/inset2.png".into(),
                location_size: 40,
                location_border_thickness: 8,
                location_shape: Shape::Unspecified,
            }
        );
    }

    // locations/map.json: Map/Hut has a pin restricted to sword+bow and a force-hidden one.
    #[test]
    fn pins_follow_visibility_rules_chests_and_highlights() {
        let e = minipack();
        let hut = state(e.lua()).locations.find_location("Map/Hut").unwrap();
        assert_eq!(e.pin_state(hut, 0), -1, "restricted: needs sword and bow");
        let _: () = eval(
            e.lua(),
            r#"Tracker:FindObjectForCode("sword").Active = true
            Tracker:FindObjectForCode("bow").Active = true
            Tracker:FindObjectForCode("@Map/Hut/Bed").Highlight = Highlight.Priority"#,
        );
        assert_eq!(e.pin_state(hut, 0), 1);
        assert_eq!(e.location_highlight(hut, 0), 3);
        assert_eq!(e.pin_state(hut, 1), -1, "an empty force rule always hides");
        assert_eq!(e.location_highlight(hut, 1), 0);
        let _: () = eval(
            e.lua(),
            r#"Tracker:FindObjectForCode("@Map/Hut/Pot").AvailableChestCount = 0
            Tracker:FindObjectForCode("@Map/Hut/Bed").AvailableChestCount = 0"#,
        );
        assert_eq!(e.pin_state(hut, 0), 0);
        assert_eq!(e.location_highlight(hut, 0), 0);
    }

    #[test]
    fn section_visibility_follows_inherited_rules() {
        let e = minipack();
        let st = state(e.lua());
        let chest = st.locations.find_section("Overworld/Cave/Chest").unwrap();
        let town = st.locations.locations[st.locations.find_location("Overworld/Town").unwrap()]
            .sections[0];
        drop(st);
        assert!(!e.section_visible(chest), "Overworld needs map_on");
        assert!(
            !e.section_visible(town),
            "inherited, and its ref target is hidden too"
        );
    }

    #[test]
    fn watch_swaps_a_layout_and_bumps_ui_rev() {
        let e = minipack();
        let rev = ui_rev(e.lua());
        let _: () = eval(
            e.lua(),
            r#"Tracker:FindObjectForCode("sword").Active = true"#,
        );
        assert!(ui_rev(e.lua()) > rev);
        let layouts = layouts(e.lua());
        assert_eq!(layouts["tracker_default"]["type"], "tabbed");
        assert_eq!(layouts.len(), 3, "other keys kept");
    }

    #[test]
    fn add_maps_layouts_and_locations_bump_ui_rev() {
        let e = minipack();
        for call in [
            r#"Tracker:AddMaps("maps/maps.json")"#,
            r#"Tracker:AddLayouts("layouts/swap.json")"#,
            r#"Tracker:AddLocations("locations/commented.jsonc")"#,
        ] {
            let rev = ui_rev(e.lua());
            assert!(eval::<bool>(e.lua(), &format!("return {call}")), "{call}");
            assert!(ui_rev(e.lua()) > rev, "{call}");
        }
    }

    #[test]
    fn bad_layout_and_map_files_return_false() {
        let e = minipack();
        let (rev, errors) = (ui_rev(e.lua()), e.errors());
        for call in [
            r#"Tracker:AddLayouts("layouts/broken.json")"#,
            r#"Tracker:AddLayouts("layouts/nope.json")"#,
            r#"Tracker:AddLayouts("maps/maps.json")"#,
            r#"Tracker:AddMaps("layouts/swap.json")"#,
            r#"Tracker:AddMaps("maps/nope.json")"#,
        ] {
            assert!(!eval::<bool>(e.lua(), &format!("return {call}")), "{call}");
        }
        assert_eq!(ui_rev(e.lua()), rev);
        assert_eq!(layouts(e.lua())["tracker_default"]["type"], "container");
        assert_eq!(e.errors(), errors, "logged, not script errors");
    }

    #[test]
    fn legacy_layouts_wrapper_and_broadcast_layout() {
        let lua = crate::lua::new_state().unwrap();
        let pack = crate::engine::temp_pack("legacy-layouts", "");
        let dir = std::env::temp_dir().join(format!(
            "amethyst-temp-pack-legacy-layouts-{}",
            std::process::id()
        ));
        std::fs::write(
            dir.join("wrapped.json"),
            r#"{"layouts": {"tracker_default": {"type": "array"}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("broadcast.json"),
            r#"{"type": "array", "content": []}"#,
        )
        .unwrap();
        install(&lua, pack).unwrap();
        let _: () = eval(
            &lua,
            r#"assert(Tracker:AddLayouts("wrapped.json"))
            assert(Tracker:AddLayouts("broadcast.json"))"#,
        );
        let keys: Vec<_> = layouts(&lua).keys().cloned().collect();
        assert_eq!(keys, ["tracker_default", "tracker_broadcast"]);
    }
}
