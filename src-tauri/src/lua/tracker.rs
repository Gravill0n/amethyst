//! `Tracker` item API and `ScriptHost:AddWatchForCode`, state kept per Lua state.
//!
//! Behaviour follows PopTracker 0.35.4 (`api/lua/definition/poptracker.lua`,
//! `src/core/tracker.cpp`, `src/core/scripthost.cpp`): lookups are ASCII
//! case-insensitive and the first loaded item that can provide a code wins;
//! watches fire synchronously, in registration order, after an item's state
//! actually changed (or, under `Tracker.BulkUpdate`, when it is switched off), with the
//! watched code as the only argument.
//! `FindObjectForCode` sends `@` codes only to locations (`@loc/sec` first, then
//! `@loc`) and other codes only to items.
//! `.AccessibilityLevel` re-resolves all access rules ([`rules::compute`]) on the first
//! read after any item, location or chest change, so changes are batched for free.

use std::collections::HashMap;

use mlua::{
    AppDataRefMut, Function, IntoLua, Lua, MetaMethod, Result, Table, UserData, UserDataMethods,
    Value, Variadic,
};

use super::{bind, record_unimplemented, record_used, report_error, stub};
use crate::engine::{SectionState, Snapshot};
use crate::pack::Pack;
use crate::pack::items::{Item, parse_items};
use crate::pack::locations::Locations;
use crate::pack::rules::{self, AccessibilityLevel, Env, Levels};

/// Tracker data of one Lua state (stored as app data).
struct TrackerState {
    pack: Pack,
    items: Vec<Item>,
    locations: Locations,
    watches: Vec<Watch>,
    levels: Levels,
    /// `levels` predate a change.
    stale: bool,
    /// `levels` are being computed (reads meanwhile see `None`).
    updating: bool,
    /// `Tracker.BulkUpdate`: while on, item watches are queued in `bulk_items`
    /// (logic needs no deferral, it is lazy anyway).
    bulk_update: bool,
    /// Items changed during a bulk update, in change order (duplicates kept until replay).
    bulk_items: Vec<usize>,
    /// `bulk_items` are being replayed; a nested `BulkUpdate = false` is then a no-op.
    replaying: bool,
    /// `Tracker.AllowDeferredLogicUpdate`; stored only (logic is lazy).
    allow_deferred_logic_update: bool,
}

struct Watch {
    name: String,
    code: String,
    callback: Function,
}

/// Binds the item API onto the (guarded) `Tracker` and `ScriptHost` globals.
/// Files passed to `Tracker:AddItems` are read from `pack`.
pub fn install(lua: &Lua, pack: Pack) -> Result<()> {
    // PopTracker: on for `ap` variants of packs targeting the latest version.
    // ponytail: ignores settings.json `allow_deferred_logic_update` and `target_poptracker_version`; the value changes nothing here.
    let allow_deferred_logic_update = pack
        .manifest
        .variants
        .iter()
        .any(|v| v.uid == pack.variant && v.is_ap());
    lua.set_app_data(TrackerState {
        pack,
        items: Vec::new(),
        locations: Locations::default(),
        watches: Vec::new(),
        levels: Levels::default(),
        stale: true,
        updating: false,
        bulk_update: false,
        bulk_items: Vec::new(),
        replaying: false,
        allow_deferred_logic_update,
    });
    let g = lua.globals();
    let levels = lua.create_table()?;
    for (name, level) in AccessibilityLevel::ALL {
        levels.raw_set(name, level as i64)?;
    }
    g.raw_set("AccessibilityLevel", levels)?;
    let tracker: Table = g.get("Tracker")?;
    bind_props(lua, &tracker)?;
    let api = |key, f| bind(lua, &tracker, "Tracker", key, f);
    api("AddItems", lua.create_function(add_items)?)?;
    api("AddLocations", lua.create_function(add_locations)?)?;
    // UI only: nothing to evaluate in M0.
    api(
        "AddMaps",
        lua.create_function(|_, _: Variadic<Value>| Ok(true))?,
    )?;
    api(
        "AddLayouts",
        lua.create_function(|_, _: Variadic<Value>| Ok(true))?,
    )?;
    api(
        "UiHint",
        lua.create_function(|_, _: Variadic<Value>| Ok(()))?,
    )?;
    api(
        "ProviderCountForCode",
        lua.create_function(|lua, (_, code): (Value, String)| {
            Ok(provider_count(&state(lua).items, &code))
        })?,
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
            let item = st.items.iter().position(|i| i.can_provide(&code));
            drop(st);
            item.map(ItemRef).into_lua(lua)
        })?,
    )?;
    let script_host: Table = g.get("ScriptHost")?;
    bind(
        lua,
        &script_host,
        "ScriptHost",
        "AddWatchForCode",
        lua.create_function(add_watch)?,
    )
}

/// Serves `Tracker.BulkUpdate` and `Tracker.AllowDeferredLogicUpdate` from the state,
/// ahead of the unimplemented guard. Other new keys are stored on the table as usual.
fn bind_props(lua: &Lua, tracker: &Table) -> Result<()> {
    let meta = tracker
        .metatable()
        .ok_or_else(|| mlua::Error::runtime("Tracker must be guarded"))?;
    let guard: Function = meta.raw_get("__index")?;
    let index = lua.create_function(move |lua, (t, key): (Table, Value)| {
        let name = prop_name(&key);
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
    let mut i = 0;
    loop {
        let Some(idx) = state(lua).bulk_items.get(i).copied() else {
            break;
        };
        fire_watches(lua, idx);
        i += 1;
    }
    let mut st = state(lua);
    st.bulk_items.clear();
    st.bulk_update = false;
    st.replaying = false;
}

fn prop_name(key: &Value) -> String {
    match key {
        Value::String(s) => s.to_string_lossy(),
        _ => String::new(),
    }
}

fn state(lua: &Lua) -> AppDataRefMut<'_, TrackerState> {
    lua.app_data_mut::<TrackerState>()
        .expect("tracker::install sets the state before binding the API")
}

fn provider_count(items: &[Item], code: &str) -> i64 {
    items
        .iter()
        .map(|i| i64::from(i.provider_count(code)))
        .sum()
}

/// Recomputes the access levels if something changed since the last computation.
fn fresh_levels(lua: &Lua) {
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
    let levels = rules::compute(
        &locs,
        &mut LuaEnv {
            lua,
            memo: HashMap::new(),
        },
    );
    let mut st = state(lua);
    st.levels = levels;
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
        provider_count(&state(self.lua).items, code)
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

    fn level(&mut self, _: &str, _: &[String]) -> AccessibilityLevel {
        record_unimplemented(self.lua, "access rule ^$func");
        AccessibilityLevel::None
    }
}

/// Calls global `name` with string args, reading the result as PopTracker does: a number
/// (or numeric string) truncated, `true` as 1, anything else as 0. A missing function or
/// an error is logged and gives 0.
// ponytail: no instruction limit (PopTracker: 600000), add a count hook if a pack loops forever.
fn call_rule_func(lua: &Lua, name: &str, args: &[String]) -> i64 {
    let Ok(Value::Function(f)) = lua.globals().get::<Value>(name) else {
        eprintln!("Missing Lua function for ${name}");
        return 0;
    };
    match f.call::<Value>(Variadic::from_iter(args.iter().map(String::as_str))) {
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
            let mut st = state(lua);
            st.items.extend(items);
            st.stale = true;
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
    state(lua).stale = true;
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

/// Replaces any watch of the same name; returns the name.
fn add_watch(
    lua: &Lua,
    (_, name, code, callback): (Value, String, String, Function),
) -> Result<String> {
    if code == "*" {
        record_unimplemented(lua, "ScriptHost:AddWatchForCode(\"*\")");
    }
    let mut st = state(lua);
    st.watches.retain(|w| w.name != name);
    st.watches.push(Watch {
        name: name.clone(),
        code,
        callback,
    });
    Ok(name)
}

/// Calls every watch whose code item `idx` can provide. Re-reads the list each
/// step so callbacks may add watches or change items (nested firing).
/// A failing callback is logged and stops this round, like PopTracker.
fn fire_watches(lua: &Lua, idx: usize) {
    let mut i = 0;
    loop {
        let (code, callback) = {
            let st = state(lua);
            let Some(w) = st.watches.get(i) else {
                return;
            };
            i += 1;
            if !st.items[idx].can_provide(&w.code) {
                continue;
            }
            (w.code.clone(), w.callback.clone())
        };
        if let Err(e) = callback.call::<()>(code.as_str()) {
            report_error(lua, format!("watch callback for code {code} failed: {e}"));
            return;
        }
    }
}

/// Lua handle to an item (index into `TrackerState::items`).
struct ItemRef(usize);

impl UserData for ItemRef {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let (active, stage) = {
                let st = state(lua);
                let item = &st.items[this.0];
                (item.active(), item.current_stage())
            };
            Ok(match key.as_str() {
                "Active" => {
                    record_used(lua, "JsonItem.Active");
                    Value::Boolean(active)
                }
                "CurrentStage" => {
                    record_used(lua, "JsonItem.CurrentStage");
                    Value::Integer(stage)
                }
                _ => {
                    let full = format!("JsonItem.{key}");
                    record_unimplemented(lua, &full);
                    Value::Function(stub(lua, full)?)
                }
            })
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, this, (key, value): (String, Value)| {
                if matches!(key.as_str(), "Active" | "CurrentStage") {
                    record_used(lua, &format!("JsonItem.{key}"));
                }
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
                        let n = lua
                            .coerce_number(value)?
                            .ok_or_else(|| mlua::Error::runtime("CurrentStage: number expected"))?;
                        state(lua).items[this.0].set_current_stage(n as i64)
                    }
                    _ => {
                        record_unimplemented(lua, &format!("JsonItem.{key}"));
                        false
                    }
                };
                if changed {
                    let mut st = state(lua);
                    st.stale = true;
                    if st.bulk_update {
                        st.bulk_items.push(this.0);
                        return Ok(());
                    }
                    drop(st);
                    fire_watches(lua, this.0);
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
                "AccessibilityLevel" | "ChestCount" | "AvailableChestCount" | "FullID"
            ) {
                record_used(lua, &format!("LocationSection.{key}"));
            }
            if key == "AccessibilityLevel" {
                return Ok(Value::Integer(section_state(lua, this.0).level as i64));
            }
            let st = state(lua);
            let sec = &st.locations.sections[this.0];
            Ok(match key.as_str() {
                "ChestCount" => Value::Integer(sec.item_count),
                "AvailableChestCount" => Value::Integer(sec.available_chest_count()),
                "FullID" => Value::String(lua.create_string(&sec.full_id)?),
                _ => {
                    drop(st);
                    unknown_prop(lua, &format!("LocationSection.{key}"))?
                }
            })
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, this, (key, value): (String, Value)| {
                if key != "AvailableChestCount" {
                    record_unimplemented(lua, &format!("LocationSection.{key}"));
                    return Ok(());
                }
                record_used(lua, "LocationSection.AvailableChestCount");
                let n = lua
                    .coerce_number(value)?
                    .ok_or_else(|| mlua::Error::runtime("AvailableChestCount: number expected"))?;
                // ponytail: no section-changed handlers yet (AddOnLocationSectionChangedHandler is not M0).
                let mut st = state(lua);
                if st.locations.sections[this.0].set_available_chest_count(n as i64) {
                    st.stale = true;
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
    let st = state(lua);
    SectionState {
        level: rules::section_level(&st.locations, &st.levels, idx, |c| {
            provider_count(&st.items, c)
        }),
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
    fn add_items_reports_unsupported_types_and_missing_files() {
        let lua = minipack_state();
        assert!(
            api_usage(&lua)
                .unimplemented
                .contains("item type consumable")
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
            sword.BadgeText = "y"
            "#,
        )
        .exec()
        .unwrap();
        let u = api_usage(&lua).unimplemented;
        assert!(u.contains("JsonItem.SetOverlay"));
        assert!(u.contains("JsonItem.BadgeText"));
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
            local _ = s.Highlight
            s.CapturedItem = 1
            local _ = Tracker:FindObjectForCode("@Overworld").Owner
            "#,
        )
        .exec()
        .unwrap();
        let u = api_usage(&lua).unimplemented;
        assert!(u.contains("LocationSection.Highlight"));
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
    fn level_rules_are_recorded_as_unimplemented() {
        let lua = rules_state(
            r#"[{ "name": "F", "sections": [{ "name": "A", "access_rules": ["^$value|6"] }] }]"#,
        );
        let level: i64 = lua
            .load(r#"return Tracker:FindObjectForCode("@F/A").AccessibilityLevel"#)
            .eval()
            .unwrap();
        assert_eq!(level, 0);
        assert!(api_usage(&lua).unimplemented.contains("access rule ^$func"));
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
}
