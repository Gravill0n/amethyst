//! The `Archipelago` global: handler registration, `PlayerNumber`/`TeamNumber`, and
//! `Get`/`SetNotify`, which queue packets for the caller to send.
//!
//! Behaviour follows PopTracker 0.35.4 (`src/ap/archipelago.cpp`, `src/ap/aptracker.h`,
//! luaglue `lua_json.h`; read for behaviour only):
//! - `Add*Handler(name, fn)` returns true; handlers run in registration order and the
//!   name only labels errors (a second handler of the same name does not replace one).
//! - Handler args: Clear(slot_data), Item(index, id, name, player), Location(id, name),
//!   Retrieved(key, value), SetReply(key, value, original_value), Bounced(packet).
//!   JSON integers stay Lua integers, `null` is nil, arrays are 1-based; every handler
//!   gets its own converted copy.
//! - A failing handler is logged and the next one runs; after a failing Clear handler
//!   `Tracker.BulkUpdate` is switched off (replaying queued watches).
//! - `PlayerNumber`/`TeamNumber` are -1 until the slot is connected.
//! - `Get`/`SetNotify(keys)` take a table of strings; they return false (sending
//!   nothing) for anything else or while not connected, true once queued.

use mlua::{Function, IntoLua, Lua, MultiValue, Result, Table, Value};
use serde_json::Value as Json;

use super::{bind, record_used, report_error, tracker};
use crate::ap::protocol::{ClientMessage, Get, SetNotify};
use crate::ap::session::HandlerEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Clear,
    Item,
    Location,
    Bounced,
    Retrieved,
    SetReply,
}

/// Archipelago data of one Lua state (stored as app data).
struct ApState {
    team: i64,
    slot: i64,
    handlers: Vec<(Kind, String, Function)>,
    outgoing: Vec<ClientMessage>,
}

/// Binds the API onto the (guarded) `Archipelago` global.
pub fn install(lua: &Lua) -> Result<()> {
    lua.set_app_data(ApState {
        team: -1,
        slot: -1,
        handlers: Vec::new(),
        outgoing: Vec::new(),
    });
    let ap: Table = lua.globals().get("Archipelago")?;
    for (key, kind) in [
        ("AddClearHandler", Kind::Clear),
        ("AddItemHandler", Kind::Item),
        ("AddLocationHandler", Kind::Location),
        ("AddBouncedHandler", Kind::Bounced),
        ("AddRetrievedHandler", Kind::Retrieved),
        ("AddSetReplyHandler", Kind::SetReply),
    ] {
        let add = lua.create_function(move |lua, (_, name, f): (Value, String, Value)| {
            let Value::Function(f) = f else {
                return Ok(false);
            };
            state(lua).handlers.push((kind, name, f));
            Ok(true)
        })?;
        bind(lua, &ap, "Archipelago", key, add)?;
    }
    let get = lua.create_function(|lua, (_, keys): (Value, Value)| {
        Ok(queue(lua, "Get", keys, |keys| {
            ClientMessage::Get(Get { keys })
        }))
    })?;
    bind(lua, &ap, "Archipelago", "Get", get)?;
    let notify = lua.create_function(|lua, (_, keys): (Value, Value)| {
        Ok(queue(lua, "SetNotify", keys, |keys| {
            ClientMessage::SetNotify(SetNotify { keys })
        }))
    })?;
    bind(lua, &ap, "Archipelago", "SetNotify", notify)?;
    bind_props(lua, &ap)
}

/// Serves `PlayerNumber` and `TeamNumber` ahead of the unimplemented guard.
fn bind_props(lua: &Lua, ap: &Table) -> Result<()> {
    let meta = ap
        .metatable()
        .ok_or_else(|| mlua::Error::runtime("Archipelago must be guarded"))?;
    let guard: Function = meta.raw_get("__index")?;
    let index = lua.create_function(move |lua, (t, key): (Table, Value)| {
        let name = match &key {
            Value::String(s) => s.to_string_lossy(),
            _ => String::new(),
        };
        let value = match name.as_str() {
            "PlayerNumber" => state(lua).slot,
            "TeamNumber" => state(lua).team,
            _ => return guard.call::<Value>((t, key)),
        };
        record_used(lua, &format!("Archipelago.{name}"));
        Ok(Value::Integer(value))
    })?;
    meta.raw_set("__index", index)
}

/// Queues `make(keys)` if `keys` is a table of strings and a slot is connected.
fn queue(lua: &Lua, api: &str, keys: Value, make: fn(Vec<String>) -> ClientMessage) -> bool {
    let strings = match keys {
        Value::Table(t) => t
            .pairs::<Value, Value>()
            .map(|kv| match kv {
                Ok((_, Value::String(s))) => Some(s.to_string_lossy()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>(),
        _ => None,
    };
    let Some(strings) = strings else {
        eprintln!("Archipelago.{api}: keys must be array/table of string!");
        return false;
    };
    let mut st = state(lua);
    if st.slot < 0 {
        return false;
    }
    st.outgoing.push(make(strings));
    true
}

fn state(lua: &Lua) -> mlua::AppDataRefMut<'_, ApState> {
    lua.app_data_mut::<ApState>()
        .expect("archipelago::install sets the state before binding the API")
}

/// Sets what `PlayerNumber`/`TeamNumber` read, and enables `Get`/`SetNotify`.
/// Call it before dispatching the slot's `Clear`.
pub fn set_slot(lua: &Lua, team: i64, slot: i64) {
    let mut st = state(lua);
    st.team = team;
    st.slot = slot;
}

/// Packets queued by `Get`/`SetNotify` since the last call, oldest first.
pub fn take_outgoing(lua: &Lua) -> Vec<ClientMessage> {
    std::mem::take(&mut state(lua).outgoing)
}

/// Runs every handler registered for `event`, in registration order.
/// `HandlerEvent::Error` and `HandlerEvent::Print` have no Lua handler and are ignored.
pub fn dispatch(lua: &Lua, event: &HandlerEvent) {
    let kind = match event {
        HandlerEvent::Clear(_) => Kind::Clear,
        HandlerEvent::Item { .. } => Kind::Item,
        HandlerEvent::Location { .. } => Kind::Location,
        HandlerEvent::Retrieved { .. } => Kind::Retrieved,
        HandlerEvent::SetReply { .. } => Kind::SetReply,
        HandlerEvent::Bounced(_) => Kind::Bounced,
        HandlerEvent::Error(_) | HandlerEvent::Print(_) => return,
    };
    let handlers: Vec<(String, Function)> = state(lua)
        .handlers
        .iter()
        .filter(|(k, _, _)| *k == kind)
        .map(|(_, name, f)| (name.clone(), f.clone()))
        .collect();
    for (name, f) in handlers {
        let result = args(lua, event).and_then(|a| f.call::<()>(a));
        if let Err(e) = result {
            report_error(
                lua,
                format!("Error calling Archipelago {kind:?}Handler for {name}: {e}"),
            );
            if kind == Kind::Clear {
                tracker::set_bulk_update(lua, false);
            }
        }
    }
}

fn args(lua: &Lua, event: &HandlerEvent) -> Result<MultiValue> {
    let s = |s: &str| lua.create_string(s).map(Value::String);
    Ok(MultiValue::from_vec(match event {
        HandlerEvent::Clear(data) | HandlerEvent::Bounced(data) => vec![json_to_lua(lua, data)?],
        HandlerEvent::Item {
            index,
            id,
            name,
            player,
        } => vec![
            Value::Integer(*index),
            Value::Integer(*id),
            s(name)?,
            Value::Integer(*player),
        ],
        HandlerEvent::Location { id, name } => vec![Value::Integer(*id), s(name)?],
        HandlerEvent::Retrieved { key, value } => vec![s(key)?, json_to_lua(lua, value)?],
        HandlerEvent::SetReply {
            key,
            value,
            original_value,
        } => vec![
            s(key)?,
            json_to_lua(lua, value)?,
            json_to_lua(lua, original_value)?,
        ],
        HandlerEvent::Error(_) | HandlerEvent::Print(_) => Vec::new(),
    }))
}

/// JSON as PopTracker hands it to Lua: integers that fit stay integers, `null` is nil,
/// arrays become 1-based tables (a `null` element leaves a hole).
pub fn json_to_lua(lua: &Lua, json: &Json) -> Result<Value> {
    Ok(match json {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Boolean(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
        },
        Json::String(s) => s.as_str().into_lua(lua)?,
        Json::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (i, v) in a.iter().enumerate() {
                t.raw_set(i + 1, json_to_lua(lua, v)?)?;
            }
            Value::Table(t)
        }
        Json::Object(o) => {
            let t = lua.create_table_with_capacity(0, o.len())?;
            for (k, v) in o {
                t.raw_set(k.as_str(), json_to_lua(lua, v)?)?;
            }
            Value::Table(t)
        }
    })
}

#[cfg(test)]
mod tests {
    use crate::ap::protocol::{ClientMessage, Get, SetNotify};
    use crate::ap::session::HandlerEvent;
    use crate::engine::PackEngine;
    use crate::pack::Pack;
    use serde_json::json;
    use std::path::PathBuf;

    /// Minipack plus its AP handlers (`scripts/autotracking.lua`).
    fn engine() -> PackEngine {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let e = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
        let ok: bool = e
            .lua()
            .load(r#"return ScriptHost:LoadScript("scripts/autotracking.lua")"#)
            .eval()
            .unwrap();
        assert!(ok);
        e
    }

    /// Handler errors only (the minipack's init reports two script errors of its own).
    fn handler_errors(e: &PackEngine) -> Vec<String> {
        let mut errors = e.errors();
        errors.retain(|m| m.starts_with("Error calling Archipelago"));
        errors
    }

    fn log(e: &PackEngine) -> Vec<String> {
        e.lua().load("return LOG").eval().unwrap()
    }

    fn item(index: i64, id: i64) -> HandlerEvent {
        HandlerEvent::Item {
            index,
            id,
            name: format!("Item {id}"),
            player: 4,
        }
    }

    #[test]
    fn player_and_team_number_are_minus_one_until_the_slot_is_set() {
        let e = engine();
        let read = || -> (i64, i64) {
            e.lua()
                .load("return Archipelago.PlayerNumber, Archipelago.TeamNumber")
                .eval()
                .unwrap()
        };
        assert_eq!(read(), (-1, -1));
        e.set_slot(0, 4);
        assert_eq!(read(), (4, 0));
        let used = e.api_usage().used;
        assert!(used.contains("Archipelago.PlayerNumber"), "{used:?}");
        assert!(used.contains("Archipelago:AddClearHandler"), "{used:?}");
        let unimplemented = e.api_usage().unimplemented;
        assert!(
            !unimplemented.iter().any(|n| n.starts_with("Archipelago")),
            "{unimplemented:?}"
        );
    }

    #[test]
    fn clear_gets_slot_data_and_its_get_and_set_notify_are_queued() {
        let e = engine();
        e.set_slot(0, 4);
        e.dispatch(&HandlerEvent::Clear(
            json!({"goal": 2, "list": [1, "a", null, 3], "ratio": 1.5}),
        ));
        assert_eq!(
            log(&e),
            ["clear integer:2 integer:1 a nil integer:3 float:1.5"]
        );
        let got: (bool, bool) = e.lua().load("return GOT[1], GOT[2]").eval().unwrap();
        assert_eq!(got, (true, true));
        assert_eq!(
            e.take_outgoing(),
            [
                ClientMessage::SetNotify(SetNotify {
                    keys: vec!["k".into()]
                }),
                ClientMessage::Get(Get {
                    keys: vec!["k".into()]
                }),
            ]
        );
        assert!(e.take_outgoing().is_empty());
        assert_eq!(handler_errors(&e), Vec::<String>::new());
    }

    #[test]
    fn get_before_connect_or_with_bad_keys_returns_false_and_queues_nothing() {
        let e = engine();
        let before: bool = e
            .lua()
            .load(r#"return Archipelago:Get({"k"})"#)
            .eval()
            .unwrap();
        e.set_slot(0, 4);
        let bad: (bool, bool, bool) = e
            .lua()
            .load(r#"return Archipelago:Get("k"), Archipelago:Get({1}), Archipelago:SetNotify({"a", {}})"#)
            .eval()
            .unwrap();
        assert_eq!((before, bad), (false, (false, false, false)));
        assert!(e.take_outgoing().is_empty());
    }

    #[test]
    fn retrieved_and_set_reply_values_keep_integers() {
        let e = engine();
        e.dispatch(&HandlerEvent::Retrieved {
            key: "k".into(),
            value: json!(5),
        });
        e.dispatch(&HandlerEvent::SetReply {
            key: "k".into(),
            value: json!(6),
            original_value: json!(null),
        });
        assert_eq!(
            log(&e),
            [
                "retrieved k integer:5 integer:4 nil",
                "set_reply k integer:6 nil"
            ]
        );
    }

    #[test]
    fn item_location_and_bounced_handlers_get_poptracker_args() {
        let e = engine();
        e.dispatch(&item(0, 100));
        e.dispatch(&HandlerEvent::Location {
            id: 7,
            name: "Chest".into(),
        });
        e.dispatch(&HandlerEvent::Bounced(
            json!({"cmd": "Bounced", "data": {"type": "MapUpdate", "mapId": 6190}}),
        ));
        assert_eq!(
            log(&e),
            [
                "item integer:0 integer:100 Item 100 integer:4",
                "after integer:0",
                "location integer:7 Chest",
                "bounced MapUpdate integer:6190",
            ]
        );
        let sword: bool = e
            .lua()
            .load(r#"return Tracker:FindObjectForCode("sword").Active"#)
            .eval()
            .unwrap();
        assert!(sword);
    }

    #[test]
    fn a_failing_handler_is_logged_and_later_handlers_and_events_still_run() {
        let e = engine();
        e.dispatch(&item(0, 100));
        e.dispatch(&item(1, 101));
        assert_eq!(
            log(&e),
            [
                "item integer:0 integer:100 Item 100 integer:4",
                "after integer:0",
                "item integer:1 integer:101 Item 101 integer:4",
                "after integer:1",
            ]
        );
        let errors = handler_errors(&e);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors[0].starts_with("Error calling Archipelago ItemHandler for item throws:"),
            "{errors:?}"
        );
        assert!(errors[0].contains("item handler failed on purpose"));
    }

    #[test]
    fn a_failing_clear_handler_switches_bulk_update_off_and_replays_watches() {
        let e = engine();
        e.lua()
            .load(
                r#"Tracker:FindObjectForCode("sword").Active = true
                FIRED = 0
                ScriptHost:AddWatchForCode("w", "sword", function() FIRED = FIRED + 1 end)"#,
            )
            .exec()
            .unwrap();
        e.dispatch(&HandlerEvent::Clear(json!({"list": [], "fail": true})));
        let after: (bool, i64) = e
            .lua()
            .load("return Tracker.BulkUpdate, FIRED")
            .eval()
            .unwrap();
        assert_eq!(after, (false, 1));
        let errors = handler_errors(&e);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with("Error calling Archipelago ClearHandler for clear:"));
        assert!(errors[0].contains("clear failed on purpose"));
    }
}
