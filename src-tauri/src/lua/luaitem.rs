//! `ScriptHost:CreateLuaItem` items, following PopTracker v0.35.4 `src/core/luaitem.cpp`
//! and `src/core/tracker.cpp`.
//!
//! A LuaItem stores its known properties (`Name`, `Icon`, `IconMods`, `ItemState`,
//! `PotentialCodes`, the `*Func` callbacks, ...); unknown reads are `nil` and unknown
//! writes a Lua error, like there. It can provide a code if its `PotentialCodes` list
//! holds it exactly, else if `CanProvideCodeFunc(item, code)` is truthy; it then
//! provides `ProvidesCodeFunc(item, code)`. JSON items are searched first, then
//! LuaItems in creation order. A failing callback is logged and counts as `false`/0.
//! Changes (`Name`, `Icon`, `IconMods`, overlays, `:Set`) mark logic stale and fire
//! watches like a JSON item change.

use std::collections::HashMap;

use mlua::{
    AppDataRefMut, IntoLuaMulti, Lua, MetaMethod, Result, UserData, UserDataMethods, Value,
};

use super::{bind, record_used, report_error, tracker};
use crate::pack::items::Action;
use crate::packui::ItemUi;

/// One `ScriptHost:CreateLuaItem` item.
#[derive(Default)]
struct LuaItem {
    name: String,
    /// `.Icon` as set, including any `:mods` suffix.
    icon: String,
    icon_mods: Vec<String>,
    potential_codes: Option<Vec<String>>,
    /// `ItemState`, the `*Func` callbacks and `PotentialIcon`, by key, once assigned
    /// (assigning `nil` counts, like PopTracker's `LuaRef::valid`).
    slots: HashMap<&'static str, Value>,
    /// `:Set`/`:Get` values while no `ItemState` is assigned.
    properties: HashMap<String, Value>,
    overlay: String,
    overlay_color: String,
    overlay_background: String,
    overlay_align: String,
    overlay_font_size: i64,
}

/// LuaItems of one Lua state, in creation order (stored as app data).
#[derive(Default)]
struct LuaItems(Vec<LuaItem>);

/// Keys stored as-is and read back unchanged (luaitem.cpp:42-71 and 109-170).
const SLOTS: [&str; 11] = [
    "ItemState",
    "OnLeftClickFunc",
    "OnRightClickFunc",
    "OnMiddleClickFunc",
    "CanProvideCodeFunc",
    "ProvidesCodeFunc",
    "AdvanceToCodeFunc",
    "SaveFunc",
    "LoadFunc",
    "PropertyChangedFunc",
    "PotentialIcon",
];

/// Binds `ScriptHost:CreateLuaItem` onto the (guarded) `ScriptHost` global.
pub fn install(lua: &Lua) -> Result<()> {
    lua.set_app_data(LuaItems::default());
    let host: mlua::Table = lua.globals().get("ScriptHost")?;
    let create = lua.create_function(|lua, _: Value| {
        let mut items = items(lua);
        items.0.push(LuaItem::default());
        Ok(LuaItemRef(items.0.len() - 1))
    })?;
    bind(lua, &host, "ScriptHost", "CreateLuaItem", create)
}

/// Never held across a Lua allocation or call (see `tracker::state`).
fn items(lua: &Lua) -> AppDataRefMut<'_, LuaItems> {
    lua.app_data_mut::<LuaItems>()
        .expect("luaitem::install sets the items before binding the API")
}

/// First LuaItem that can provide `code`, in creation order.
pub fn find(lua: &Lua, code: &str) -> Option<usize> {
    candidates(lua, code).find(|&i| can_provide(lua, i, code))
}

/// `ProviderCountForCode` over all LuaItems (tracker.cpp:605-611).
pub fn provider_count(lua: &Lua, code: &str) -> i64 {
    candidates(lua, code)
        .filter(|&i| can_provide(lua, i, code))
        .map(|i| provides(lua, i, code))
        .sum()
}

/// The LuaItems that may provide `code`: those whose `PotentialCodes` hold it, and those
/// without `PotentialCodes` (they ask `CanProvideCodeFunc`). One borrow for the whole scan:
/// packs like Celeste have a thousand LuaItems.
fn candidates(lua: &Lua, code: &str) -> std::vec::IntoIter<usize> {
    let items = items(lua);
    let maybe = |item: &LuaItem| {
        (item.potential_codes.as_ref()).is_none_or(|codes| codes.iter().any(|c| c == code))
    };
    let found: Vec<usize> = (items.0.iter().enumerate())
        .filter(|(_, item)| maybe(item))
        .map(|(i, _)| i)
        .collect();
    found.into_iter()
}

/// luaitem.cpp:206-224: `PotentialCodes` (exact match) wins over `CanProvideCodeFunc`.
pub fn can_provide(lua: &Lua, i: usize, code: &str) -> bool {
    let f = {
        let items = items(lua);
        let item = &items.0[i];
        if let Some(codes) = &item.potential_codes {
            return codes.iter().any(|c| c == code);
        }
        item.slots.get("CanProvideCodeFunc").cloned()
    };
    match call(f, (LuaItemRef(i), code)) {
        None => false,
        Some(Ok(v)) => !matches!(v, Value::Nil | Value::Boolean(false)),
        Some(Err(e)) => {
            report_error(lua, format!("Error calling Item:CanProvideCode: {e}"));
            false
        }
    }
}

/// luaitem.cpp:226-255: a number (truncated) or boolean, anything else counts 0.
fn provides(lua: &Lua, i: usize, code: &str) -> i64 {
    let f = items(lua).0[i].slots.get("ProvidesCodeFunc").cloned();
    match call(f, (LuaItemRef(i), code)) {
        None => 0,
        Some(Ok(Value::Boolean(b))) => i64::from(b),
        Some(Ok(v)) => lua.coerce_number(v).ok().flatten().map_or(0, |n| n as i64),
        Some(Err(e)) => {
            report_error(lua, format!("Error calling Item:ProvidesCode: {e}"));
            0
        }
    }
}

/// What LuaItem `i` shows. `.IconMods` go on top of `.Icon`'s own `:mods` (`parseFullImg`);
/// a LuaItem has no count.
pub fn ui(lua: &Lua, i: usize) -> ItemUi {
    let items = items(lua);
    let item = &items.0[i];
    let mut icon = item.icon.clone();
    if !item.icon_mods.is_empty() {
        icon.push(if icon.contains(':') { ',' } else { ':' });
        icon.push_str(&item.icon_mods.join(","));
    }
    let mut ui = ItemUi {
        name: item.name.clone(),
        icon,
        overlay: item.overlay.clone(),
        overlay_color: item.overlay_color.clone(),
        overlay_bg: item.overlay_background.clone(),
        overlay_align: item.overlay_align.clone(),
        overlay_font_size: item.overlay_font_size,
        overridden: false,
    };
    ui.show_count(0, 0);
    ui
}

/// A click (luaitem.cpp:257-298): Secondary and Prev call `OnRightClickFunc`, Toggle
/// `OnMiddleClickFunc`, the rest `OnLeftClickFunc`, with the item. Returns whether a
/// callback ran without error; an error is logged.
pub fn click(lua: &Lua, i: usize, action: Action) -> bool {
    let (key, name) = match action {
        Action::Secondary | Action::Prev => ("OnRightClickFunc", "onRightClick"),
        Action::Toggle => ("OnMiddleClickFunc", "onMiddleClick"),
        Action::Primary | Action::Next => ("OnLeftClickFunc", "onLeftClick"),
    };
    let f = items(lua).0[i].slots.get(key).cloned();
    match call(f, LuaItemRef(i)) {
        None => false,
        Some(Ok(_)) => true,
        Some(Err(e)) => {
            report_error(lua, format!("Error calling Item:{name}: {e}"));
            false
        }
    }
}

/// Calls an assigned callback slot; `None` if it was never assigned.
fn call(f: Option<Value>, args: impl IntoLuaMulti) -> Option<Result<Value>> {
    Some(match f? {
        Value::Function(f) => f.call(args),
        v => Err(mlua::Error::runtime(format!(
            "attempt to call a {} value",
            v.type_name()
        ))),
    })
}

/// `:Get` (luaitem.cpp:301-322): from the `ItemState` table if one is assigned.
fn get(lua: &Lua, i: usize, key: &str) -> Result<Value> {
    let items = items(lua);
    let item = &items.0[i];
    match item.slots.get("ItemState") {
        Some(Value::Table(t)) => {
            let t = t.clone();
            drop(items);
            t.get(key)
        }
        Some(v) => Err(mlua::Error::runtime(format!(
            "attempt to index a {} value",
            v.type_name()
        ))),
        None => Ok(item.properties.get(key).cloned().unwrap_or(Value::Nil)),
    }
}

/// `:Set` (luaitem.cpp:324-354): stores a changed value, calls `PropertyChangedFunc`
/// (an error there is logged and skips the change event), then emits the change.
fn set(lua: &Lua, i: usize, key: String, value: Value) -> Result<()> {
    if get(lua, i, &key)? == value {
        return Ok(());
    }
    let (state, f) = {
        let mut items = items(lua);
        let item = &mut items.0[i];
        let state = item.slots.get("ItemState").cloned();
        if state.is_none() {
            item.properties.insert(key.clone(), value.clone());
        }
        (state, item.slots.get("PropertyChangedFunc").cloned())
    };
    if let Some(Value::Table(t)) = state {
        t.set(key.as_str(), value.clone())?;
    }
    if let Some(Err(e)) = call(f, (LuaItemRef(i), key, value)) {
        report_error(lua, format!("Error calling Item:propertyChanged: {e}"));
        return Ok(());
    }
    tracker::lua_item_changed(lua, i);
    Ok(())
}

/// Sets one overlay string field, emitting a change if it differs.
fn set_text(lua: &Lua, i: usize, text: String, field: fn(&mut LuaItem) -> &mut String) {
    let changed = {
        let mut items = items(lua);
        let slot = field(&mut items.0[i]);
        text != std::mem::replace(slot, text.clone())
    };
    if changed {
        tracker::lua_item_changed(lua, i);
    }
}

/// `luaL_checkstring`: strings and numbers, anything else is a Lua error.
fn check_string(lua: &Lua, key: &str, v: Value) -> Result<String> {
    lua.coerce_string(v)?
        .map(|s| s.to_string_lossy())
        .ok_or_else(|| mlua::Error::runtime(format!("{key}: string expected")))
}

/// PopTracker's `commasplit` (jsonutil.h:64-81): trimmed, empty parts kept but a
/// trailing comma ignored.
fn comma_split(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = s.split(',').map(|p| p.trim_matches(' ').into()).collect();
    if parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

/// Lua handle to a LuaItem (index into [`LuaItems`]).
pub struct LuaItemRef(pub usize);

impl UserData for LuaItemRef {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("Get", |lua, this, key: String| get(lua, this.0, &key));
        methods.add_method("Set", |lua, this, (key, value): (String, Value)| {
            set(lua, this.0, key, value)
        });
        methods.add_method("SetOverlay", |lua, this, t: String| {
            set_text(lua, this.0, t, |i| &mut i.overlay);
            Ok(())
        });
        methods.add_method("SetOverlayBackground", |lua, this, t: String| {
            set_text(lua, this.0, t, |i| &mut i.overlay_background);
            Ok(())
        });
        methods.add_method("SetOverlayAlign", |lua, this, t: String| {
            set_text(lua, this.0, t, |i| &mut i.overlay_align);
            Ok(())
        });
        methods.add_method("SetOverlayColor", |lua, this, t: String| {
            set_text(lua, this.0, t, |i| &mut i.overlay_color);
            Ok(())
        });
        methods.add_method("SetOverlayFontSize", |lua, this, size: i64| {
            let changed =
                size != std::mem::replace(&mut items(lua).0[this.0].overlay_font_size, size);
            if changed {
                tracker::lua_item_changed(lua, this.0);
            }
            Ok(())
        });
        // luaitem.cpp:23-97.
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            // Copied out first: creating Lua values may run a `__gc` that uses the items.
            enum Out {
                Text(String),
                Codes(Option<Vec<String>>),
                Owner,
                Slot(Value),
            }
            let out = {
                let items = items(lua);
                let item = &items.0[this.0];
                match key.as_str() {
                    "Name" => Out::Text(item.name.clone()),
                    "Icon" => Out::Text(item.icon.clone()),
                    "IconMods" => Out::Text(item.icon_mods.join(", ")),
                    "BadgeText" => Out::Text(item.overlay.clone()),
                    "BadgeTextColor" => Out::Text(item.overlay_color.clone()),
                    "MaskInput" => Out::Text(String::new()),
                    "Type" => Out::Text("custom".into()),
                    "Owner" => Out::Owner,
                    "PotentialCodes" => Out::Codes(item.potential_codes.clone()),
                    k if SLOTS.contains(&k) => {
                        Out::Slot(item.slots.get(k).cloned().unwrap_or(Value::Nil))
                    }
                    _ => return Ok(Value::Nil),
                }
            };
            let v = match out {
                Out::Text(s) => Value::String(lua.create_string(s)?),
                Out::Owner => Value::Table(lua.create_table()?),
                Out::Codes(Some(codes)) => Value::Table(lua.create_sequence_from(codes)?),
                Out::Codes(None) => Value::Nil,
                Out::Slot(v) => v,
            };
            record_used(lua, &format!("LuaItem.{key}"));
            Ok(v)
        });
        // luaitem.cpp:99-203.
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, this, (key, value): (String, Value)| {
                let i = this.0;
                let changed = match key.as_str() {
                    "Name" => {
                        let s = check_string(lua, &key, value)?;
                        s != std::mem::replace(&mut items(lua).0[i].name, s.clone())
                    }
                    "Icon" => {
                        let s = match value {
                            Value::Nil => String::new(),
                            v => check_string(lua, &key, v)?,
                        };
                        s != std::mem::replace(&mut items(lua).0[i].icon, s.clone())
                    }
                    "IconMods" => {
                        let mods = comma_split(&check_string(lua, &key, value)?);
                        mods != std::mem::replace(&mut items(lua).0[i].icon_mods, mods.clone())
                    }
                    "BadgeText" => {
                        let s = check_string(lua, &key, value)?;
                        set_text(lua, i, s, |i| &mut i.overlay);
                        false
                    }
                    "BadgeTextColor" => {
                        let s = check_string(lua, &key, value)?;
                        set_text(lua, i, s, |i| &mut i.overlay_color);
                        false
                    }
                    "MaskInput" => false,
                    "PotentialCodes" => {
                        let codes = match value {
                            Value::Nil => None,
                            Value::Table(t) => Some(
                                t.sequence_values::<Value>()
                                    .map(|v| check_string(lua, &key, v?))
                                    .collect::<Result<Vec<_>>>()?,
                            ),
                            _ => {
                                return Err(mlua::Error::runtime(
                                    "Unsupported type for \"PotentialCodes\" of \"LuaItem\". Expected table or nil.",
                                ));
                            }
                        };
                        items(lua).0[i].potential_codes = codes;
                        false
                    }
                    k => {
                        let Some(&slot) = SLOTS.iter().find(|&&s| s == k) else {
                            return Err(mlua::Error::runtime(format!(
                                "Unknown property \"{key}\" for \"LuaItem\""
                            )));
                        };
                        items(lua).0[i].slots.insert(slot, value);
                        false
                    }
                };
                record_used(lua, &format!("LuaItem.{key}"));
                if changed {
                    tracker::lua_item_changed(lua, i);
                }
                Ok(())
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::lua::{new_state, script_errors, tracker};
    use crate::pack::Pack;
    use mlua::Lua;
    use std::path::PathBuf;

    fn minipack_state() -> Lua {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let lua = new_state().unwrap();
        tracker::install(&lua, Pack::open(&dir).unwrap()).unwrap();
        let ok: bool = lua
            .load(r#"return Tracker:AddItems("items/items.json")"#)
            .eval()
            .unwrap();
        assert!(ok);
        lua
    }

    #[test]
    fn provides_code_func_adds_to_provider_count() {
        let lua = minipack_state();
        let out: (i64, i64, i64, i64) = lua
            .load(
                r#"
                local before = Tracker:ProviderCountForCode("x")
                local a = ScriptHost:CreateLuaItem()
                a.CanProvideCodeFunc = function(self, code) return code == "x" end
                a.ProvidesCodeFunc = function(self, code) return 2 end
                local b = ScriptHost:CreateLuaItem()
                b.PotentialCodes = {"x"}
                b.ProvidesCodeFunc = function(self, code) return true end
                -- ProvidesCodeFunc is only asked for codes the item can provide.
                local c = ScriptHost:CreateLuaItem()
                c.ProvidesCodeFunc = function() return 5 end
                return before, Tracker:ProviderCountForCode("x"),
                    Tracker:ProviderCountForCode("y"), Tracker:ProviderCountForCode("sword")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (0, 3, 0, 0));
    }

    /// PopTracker v0.35.4 src/core/luaitem.cpp:206-224 (`PotentialCodes` exact match
    /// first) and tracker.cpp:648-668 (JSON items, then LuaItems).
    #[test]
    fn find_object_tries_json_items_then_lua_items_in_creation_order() {
        let lua = minipack_state();
        let out: (bool, String, String, bool, bool) = lua
            .load(
                r#"
                local function item(name)
                    local i = ScriptHost:CreateLuaItem()
                    i.Name = name
                    return i
                end
                local a = item("a")
                a.CanProvideCodeFunc = function(self, code) return code == "y" or code == "sword" end
                local b = item("b")
                b.PotentialCodes = {"y", "z"}
                b.CanProvideCodeFunc = function() return true end
                return Tracker:FindObjectForCode("sword").Type == "toggle",
                    Tracker:FindObjectForCode("y").Name,
                    Tracker:FindObjectForCode("z").Name,
                    Tracker:FindObjectForCode("Z") == nil,
                    Tracker:FindObjectForCode("w") == nil
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (true, "a".into(), "b".into(), true, true));
    }

    #[test]
    fn callback_errors_are_logged_and_count_as_false_or_zero() {
        let lua = minipack_state();
        let out: (bool, i64, i64) = lua
            .load(
                r#"
                local a = ScriptHost:CreateLuaItem()
                a.CanProvideCodeFunc = function() error("can boom") end
                local b = ScriptHost:CreateLuaItem()
                b.PotentialCodes = {"q"}
                b.ProvidesCodeFunc = function() error("provides boom") end
                local c = ScriptHost:CreateLuaItem()
                c.PotentialCodes = {"q"}
                c.ProvidesCodeFunc = function() return {} end
                return Tracker:FindObjectForCode("nope") == nil,
                    Tracker:ProviderCountForCode("q"), Tracker:ProviderCountForCode("r")
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (true, 0, 0));
        let errors = script_errors(&lua).join("\n");
        assert!(errors.contains("can boom"), "{errors}");
        assert!(errors.contains("provides boom"), "{errors}");
    }

    /// PopTracker v0.35.4 src/core/luaitem.cpp:23-203 and 301-354.
    #[test]
    fn properties_round_trip_like_poptracker() {
        let lua = minipack_state();
        let out: (String, String, String, String, i64, String, bool, bool) = lua
            .load(
                r#"
                local i = ScriptHost:CreateLuaItem()
                i.Name = "Trainersanity"
                i.Icon = "images/t.png"
                i.IconMods = "overlay|images/o.png, @disabled,"
                i.PotentialCodes = {"opt_t"}
                local f = function() end
                i.SaveFunc = f
                return i.Name, i.Icon, i.IconMods, i.Type, #i.PotentialCodes,
                    i.PotentialCodes[1], i.SaveFunc == f, i.Unknown == nil
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(
            out,
            (
                "Trainersanity".into(),
                "images/t.png".into(),
                "overlay|images/o.png, @disabled".into(),
                "custom".into(),
                1,
                "opt_t".into(),
                true,
                true
            )
        );
        let err = lua
            .load("ScriptHost:CreateLuaItem().Foo = 1")
            .exec()
            .unwrap_err();
        assert!(
            err.to_string().contains("Unknown property \"Foo\""),
            "{err}"
        );
        let err = lua
            .load("ScriptHost:CreateLuaItem().PotentialCodes = 1")
            .exec()
            .unwrap_err();
        assert!(err.to_string().contains("Expected table or nil"), "{err}");
    }

    #[test]
    fn set_stores_in_item_state_and_fires_property_changed_and_watches() {
        let lua = minipack_state();
        let out: (i64, i64, String, i64, i64) = lua
            .load(
                r#"
                local fired, changed = 0, ""
                ScriptHost:AddWatchForCode("w", "opt_t", function() fired = fired + 1 end)
                local state = {}
                local i = ScriptHost:CreateLuaItem()
                i.ItemState = state
                i.PotentialCodes = {"opt_t"}
                i.PropertyChangedFunc = function(self, k, v) changed = changed .. k .. "=" .. tostring(v) .. ";" end
                i:Set("stage", 3)
                i:Set("stage", 3) -- unchanged: nothing fires
                local plain = ScriptHost:CreateLuaItem()
                plain:Set("type", "full")
                return state.stage, i:Get("stage"), changed, fired,
                    plain:Get("type") == "full" and 1 or 0
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (3, 3, "stage=3;".into(), 1, 1));
    }

    #[test]
    fn changes_drive_logic_and_bulk_update_queues_watches() {
        let lua = minipack_state();
        let out: (i64, i64, i64, i64) = lua
            .load(
                r#"
                local fired = 0
                ScriptHost:AddWatchForCode("w", "opt_t", function() fired = fired + 1 end)
                local i = ScriptHost:CreateLuaItem()
                i.PotentialCodes = {"opt_t"}
                i.ProvidesCodeFunc = function(self) return self:Get("n") or 0 end
                Tracker.BulkUpdate = true
                i:Set("n", 1)
                i.Name = "x"
                i:SetOverlay("7")
                local during = fired
                Tracker.BulkUpdate = false
                return during, fired, Tracker:ProviderCountForCode("opt_t"), #i.BadgeText
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (0, 1, 1, 1));
    }
}
