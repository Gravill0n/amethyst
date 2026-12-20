//! `Tracker` item API and `ScriptHost:AddWatchForCode`, state kept per Lua state.
//!
//! Behaviour follows PopTracker 0.35.4 (`api/lua/definition/poptracker.lua`,
//! `src/core/tracker.cpp`, `src/core/scripthost.cpp`): lookups are ASCII
//! case-insensitive and the first loaded item that can provide a code wins;
//! watches fire synchronously, in registration order, after an item's state
//! actually changed, with the watched code as the only argument.

use mlua::{
    AppDataRefMut, Function, Lua, MetaMethod, Result, Table, UserData, UserDataMethods, Value,
};

use super::{record_unimplemented, stub};
use crate::pack::Pack;
use crate::pack::items::{Item, parse_items};

/// Tracker data of one Lua state (stored as app data).
struct TrackerState {
    pack: Pack,
    items: Vec<Item>,
    watches: Vec<Watch>,
}

struct Watch {
    name: String,
    code: String,
    callback: Function,
}

/// Binds the item API onto the (guarded) `Tracker` and `ScriptHost` globals.
/// Files passed to `Tracker:AddItems` are read from `pack`.
pub fn install(lua: &Lua, pack: Pack) -> Result<()> {
    lua.set_app_data(TrackerState {
        pack,
        items: Vec::new(),
        watches: Vec::new(),
    });
    let g = lua.globals();
    let tracker: Table = g.get("Tracker")?;
    tracker.raw_set("AddItems", lua.create_function(add_items)?)?;
    tracker.raw_set(
        "ProviderCountForCode",
        lua.create_function(|lua, (_, code): (Value, String)| {
            Ok(state(lua)
                .items
                .iter()
                .map(|i| i.provider_count(&code))
                .sum::<u32>())
        })?,
    )?;
    tracker.raw_set(
        "FindObjectForCode",
        lua.create_function(|lua, (_, code): (Value, String)| {
            // ponytail: linear scan per lookup; cache by code if it shows up in profiles.
            Ok(state(lua)
                .items
                .iter()
                .position(|i| i.can_provide(&code))
                .map(ItemRef))
        })?,
    )?;
    let script_host: Table = g.get("ScriptHost")?;
    script_host.raw_set("AddWatchForCode", lua.create_function(add_watch)?)?;
    Ok(())
}

fn state(lua: &Lua) -> AppDataRefMut<'_, TrackerState> {
    lua.app_data_mut::<TrackerState>()
        .expect("tracker::install sets the state before binding the API")
}

fn add_items(lua: &Lua, (_, path): (Value, String)) -> Result<bool> {
    let text = state(lua).pack.read_text(&path);
    match text.and_then(|t| parse_items(&t)) {
        Ok((items, skipped)) => {
            for ty in skipped {
                record_unimplemented(lua, &format!("item type {ty}"));
            }
            state(lua).items.extend(items);
            Ok(true)
        }
        Err(e) => {
            eprintln!("Tracker:AddItems({path}) failed: {e}");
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
            eprintln!("watch callback for code {code} failed: {e}");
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
                "Active" => Value::Boolean(active),
                "CurrentStage" => Value::Integer(stage),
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
                    fire_watches(lua, this.0);
                }
                Ok(())
            },
        );
    }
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
        lua.load("Tracker:AddMaps('x')").exec().unwrap();
        assert!(api_usage(&lua).unimplemented.contains("Tracker:AddMaps"));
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
