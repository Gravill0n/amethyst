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
//! - Session reads (`archipelago.cpp:317-414`, `aptracker.h:250-282`, apclientpp
//!   `apclient.hpp:657-748`): before `Connected`, `GetPlayerGame`/`GetPlayerAlias`/
//!   `GetItemName` say "Unknown", `Seed` is nil and `CheckedLocations`/`MissingLocations`
//!   are empty. Integer args are `(int)luaL_checkinteger` (missing → 0), the game of
//!   `GetItemName` is `luaL_checkstring`. The location lists are fresh sorted arrays,
//!   updated before each Location handler runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mlua::{Function, IntoLua, Lua, MultiValue, Result, Table, Value};
use serde_json::Value as Json;

use super::{bind, record_used, report_error, tracker};
use crate::ap::protocol::{ClientMessage, Get, NetworkPlayer, SetNotify};
use crate::ap::session::{HandlerEvent, Session};
use crate::pack::Pack;

/// What the `Archipelago` API knows about the connected slot, built from `Connected`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionInfo {
    pub team: i64,
    pub slot: i64,
    pub seed: String,
    /// Roster for `GetPlayerAlias`.
    pub players: Vec<NetworkPlayer>,
    /// Game per slot number, for `GetPlayerGame`.
    pub games: BTreeMap<i64, String>,
    /// Item names per game from the session's data packages, for `GetItemName`.
    pub item_names: BTreeMap<String, HashMap<i64, String>>,
    pub checked: BTreeSet<i64>,
    pub missing: BTreeSet<i64>,
}

impl SessionInfo {
    /// The session's connected slot; `None` before `Connected`. Item names cover every
    /// game of the room (plus "Archipelago") whose package the session has.
    pub fn of(session: &Session) -> Option<SessionInfo> {
        let slot = session.slot()?;
        let games: BTreeMap<i64, String> = slot
            .slot_info
            .iter()
            .map(|(n, s)| (*n, s.game.clone()))
            .collect();
        let item_names = games
            .values()
            .map(String::as_str)
            .chain(["Archipelago"])
            .filter_map(|g| {
                let data = session.datapackage(g)?;
                let names = data
                    .item_name_to_id
                    .iter()
                    .map(|(name, id)| (*id, name.clone()))
                    .collect();
                Some((g.to_owned(), names))
            })
            .collect();
        Some(SessionInfo {
            team: slot.team,
            slot: slot.slot,
            seed: session.seed_name().to_owned(),
            players: slot.players.clone(),
            games,
            item_names,
            checked: slot.checked.clone(),
            missing: slot.missing.clone(),
        })
    }

    fn alias(&self, slot: i64) -> String {
        if slot == 0 {
            return "Server".into();
        }
        self.players
            .iter()
            .find(|p| p.team == self.team && p.slot == slot)
            .map_or_else(|| "Unknown".into(), |p| p.alias.clone())
    }

    fn game(&self, slot: i64) -> String {
        if slot == 0 {
            return "Archipelago".into();
        }
        self.games.get(&slot).cloned().unwrap_or_default()
    }

    fn item_name(&self, id: i64, game: &str) -> String {
        let found = if game.is_empty() {
            // apclientpp's global `_items`: every package, the last game (by name) wins.
            self.item_names.values().rev().find_map(|n| n.get(&id))
        } else {
            [game, "Archipelago"]
                .iter()
                .find_map(|g| self.item_names.get(*g)?.get(&id))
        };
        found.cloned().unwrap_or_else(|| "Unknown".into())
    }
}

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
    /// The selected variant has the `ap` flag (PopTracker gives it an AP backend).
    ap_backend: bool,
    session: Option<SessionInfo>,
    handlers: Vec<(Kind, String, Function)>,
    outgoing: Vec<ClientMessage>,
}

/// Binds the API onto the (guarded) `Archipelago` global, and `AutoTracker:GetConnectionState`.
pub fn install(lua: &Lua, pack: &Pack) -> Result<()> {
    lua.set_app_data(ApState {
        ap_backend: pack.is_ap(),
        session: None,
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
            state(lua)?.handlers.push((kind, name, f));
            Ok(true)
        })?;
        bind(lua, &ap, "Archipelago", key, add)?;
    }
    let get = lua.create_function(|lua, (_, keys): (Value, Value)| {
        queue(lua, "Get", keys, |keys| ClientMessage::Get(Get { keys }))
    })?;
    bind(lua, &ap, "Archipelago", "Get", get)?;
    let notify = lua.create_function(|lua, (_, keys): (Value, Value)| {
        queue(lua, "SetNotify", keys, |keys| {
            ClientMessage::SetNotify(SetNotify { keys })
        })
    })?;
    bind(lua, &ap, "Archipelago", "SetNotify", notify)?;
    // `(int)` casts as luaglue does (_luamethod.17.h:48-54).
    let int = |n: Option<i64>| n.unwrap_or(0) as i32 as i64;
    let alias = lua.create_function(move |lua, (_, slot): (Value, Option<i64>)| {
        read(lua, |s| s.alias(int(slot)))
    })?;
    bind(lua, &ap, "Archipelago", "GetPlayerAlias", alias)?;
    let game = lua.create_function(move |lua, (_, slot): (Value, Option<i64>)| {
        read(lua, |s| s.game(int(slot)))
    })?;
    bind(lua, &ap, "Archipelago", "GetPlayerGame", game)?;
    let item = lua.create_function(
        move |lua, (_, id, game): (Value, Option<i64>, mlua::LuaString)| {
            let game = game.to_string_lossy();
            read(lua, |s| s.item_name(int(id), &game))
        },
    )?;
    bind(lua, &ap, "Archipelago", "GetItemName", item)?;
    // PopTracker autotracker.h:184-195: "AP" is ConsoleConnected (3) once the slot is
    // connected, Disabled (0) before; a backend the pack doesn't have is Unavailable (-1).
    // ponytail: no memory backends, so "SNES"/"UAT"/connector names say -1 where PopTracker
    // says Disconnected (1) for a pack declaring them; both read as "not connected (== 3)".
    let conn = lua.create_function(|lua, (_, backend): (Value, String)| {
        let st = state(lua)?;
        Ok(match (backend.as_str(), st.ap_backend, &st.session) {
            ("AP", true, Some(_)) => 3,
            ("AP", true, None) => 0,
            _ => -1,
        })
    })?;
    let at: Table = lua.globals().get("AutoTracker")?;
    bind(lua, &at, "AutoTracker", "GetConnectionState", conn)?;
    bind_props(lua, &ap)
}

/// `f(session)`, or "Unknown" before `Connected` (aptracker.h:267-282).
fn read(lua: &Lua, f: impl FnOnce(&SessionInfo) -> String) -> Result<String> {
    Ok(state(lua)?
        .session
        .as_ref()
        .map_or_else(|| "Unknown".into(), f))
}

/// Serves the `Archipelago` properties ahead of the unimplemented guard.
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
        // Copied out first: building Lua values may run a `__gc` that calls the API.
        let read = |f: fn(&SessionInfo) -> Value| -> Result<Option<Value>> {
            Ok(state(lua)?.session.as_ref().map(f))
        };
        let ids = |f: fn(&SessionInfo) -> &BTreeSet<i64>| -> Result<Value> {
            let ids: Vec<i64> = state(lua)?
                .session
                .as_ref()
                .map(|s| f(s).iter().copied().collect())
                .unwrap_or_default();
            lua.create_sequence_from(ids).map(Value::Table)
        };
        let value = {
            match name.as_str() {
                "PlayerNumber" => read(|s| Value::Integer(s.slot))?.unwrap_or(Value::Integer(-1)),
                "TeamNumber" => read(|s| Value::Integer(s.team))?.unwrap_or(Value::Integer(-1)),
                "Seed" => {
                    let seed = state(lua)?.session.as_ref().map(|s| s.seed.clone());
                    seed.into_lua(lua)?
                }
                "CheckedLocations" => ids(|s| &s.checked)?,
                "MissingLocations" => ids(|s| &s.missing)?,
                "ClientStatus" => {
                    let t = lua.create_table()?;
                    for (k, v) in [
                        ("UNKNOWN", 0),
                        ("CONNECTED", 5),
                        ("READY", 10),
                        ("PLAYING", 20),
                        ("GOAL", 30),
                    ] {
                        t.raw_set(k, v)?;
                    }
                    Value::Table(t)
                }
                _ => return guard.call::<Value>((t, key)),
            }
        };
        record_used(lua, &format!("Archipelago.{name}"));
        Ok(value)
    })?;
    meta.raw_set("__index", index)
}

/// Queues `make(keys)` if `keys` is a table of strings and a slot is connected.
fn queue(
    lua: &Lua,
    api: &str,
    keys: Value,
    make: fn(Vec<String>) -> ClientMessage,
) -> Result<bool> {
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
        return Ok(false);
    };
    let mut st = state(lua)?;
    if st.session.is_none() {
        return Ok(false);
    }
    st.outgoing.push(make(strings));
    Ok(true)
}

/// The state, or a Lua error while it is borrowed: no borrow is held across a Lua allocation
/// or call, so only a re-entrant call (e.g. a `__gc` finalizer) could find it busy.
fn state(lua: &Lua) -> Result<mlua::AppDataRefMut<'_, ApState>> {
    match lua.try_app_data_mut::<ApState>() {
        Ok(Some(st)) => Ok(st),
        Ok(None) => Err(mlua::Error::runtime("Archipelago is not installed")),
        Err(_) => Err(mlua::Error::runtime("Archipelago state is busy")),
    }
}

/// Sets what the session reads (`PlayerNumber`, `Seed`, `GetItemName`, …) return, and
/// enables `Get`/`SetNotify`. Call it before dispatching the slot's `Clear`.
pub fn set_session(lua: &Lua, session: SessionInfo) {
    if let Ok(mut st) = state(lua) {
        st.session = Some(session);
    }
}

/// Packets queued by `Get`/`SetNotify` since the last call, oldest first.
pub fn take_outgoing(lua: &Lua) -> Vec<ClientMessage> {
    state(lua)
        .map(|mut st| std::mem::take(&mut st.outgoing))
        .unwrap_or_default()
}

/// Runs every handler registered for `event`, in registration order.
/// `HandlerEvent::Error`, `HandlerEvent::Print` and `HandlerEvent::HintPoints` have no Lua
/// handler and are ignored.
pub fn dispatch(lua: &Lua, event: &HandlerEvent) {
    let kind = match event {
        HandlerEvent::Clear(_) => Kind::Clear,
        HandlerEvent::Item { .. } => Kind::Item,
        HandlerEvent::Location { .. } => Kind::Location,
        HandlerEvent::Retrieved { .. } => Kind::Retrieved,
        HandlerEvent::SetReply { .. } => Kind::SetReply,
        HandlerEvent::Bounced(_) => Kind::Bounced,
        HandlerEvent::Error(_) | HandlerEvent::Print(_) | HandlerEvent::HintPoints(_) => return,
    };
    // aptracker.h:166-172: the lists change before the handlers run.
    let Ok(mut st) = state(lua) else { return };
    if let (HandlerEvent::Location { id, .. }, Some(s)) = (event, &mut st.session) {
        s.checked.insert(*id);
        s.missing.remove(id);
    }
    let handlers: Vec<(String, Function)> = st
        .handlers
        .iter()
        .filter(|(k, _, _)| *k == kind)
        .map(|(_, name, f)| (name.clone(), f.clone()))
        .collect();
    drop(st);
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
        HandlerEvent::Error(_) | HandlerEvent::Print(_) | HandlerEvent::HintPoints(_) => Vec::new(),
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
    use super::SessionInfo;
    use crate::ap::protocol::NetworkPlayer;
    use crate::ap::protocol::{ClientMessage, Get, SetNotify};
    use crate::ap::session::HandlerEvent;
    use crate::engine::PackEngine;
    use crate::pack::Pack;
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::path::PathBuf;

    /// Connected as P4 on team 0, nothing else known.
    fn p4() -> SessionInfo {
        SessionInfo {
            team: 0,
            slot: 4,
            ..SessionInfo::default()
        }
    }

    fn eval<T: mlua::FromLuaMulti>(e: &PackEngine, code: &str) -> T {
        e.lua().load(code).eval().unwrap()
    }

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

    // PopTracker v0.35.4 src/ap/archipelago.cpp:355-414 and src/ap/aptracker.h:250-282:
    // before a connection the getters say "Unknown", Seed is nil and the location lists
    // are empty tables; ClientStatus is apclientpp's enum (apclient.hpp:233-239).
    #[test]
    fn session_values_before_connect_follow_poptracker() {
        let e = engine();
        let got: (String, String, String, Option<String>, i64, i64) = eval(
            &e,
            r#"return Archipelago:GetPlayerGame(1), Archipelago:GetPlayerAlias(1),
                Archipelago:GetItemName(100, "G"), Archipelago.Seed,
                #Archipelago.CheckedLocations, #Archipelago.MissingLocations"#,
        );
        assert_eq!(
            got,
            (
                "Unknown".into(),
                "Unknown".into(),
                "Unknown".into(),
                None,
                0,
                0
            )
        );
        let status: (i64, i64, i64, i64, i64) = eval(
            &e,
            "local s = Archipelago.ClientStatus
            return s.UNKNOWN, s.CONNECTED, s.READY, s.PLAYING, s.GOAL",
        );
        assert_eq!(status, (0, 5, 10, 20, 30));
    }

    // PopTracker v0.35.4 src/core/autotracker.h:184-195 (getState by backend name), :163-169
    // (State: Unavailable -1, Disabled 0, ..., ConsoleConnected 3), :34-58 (an `ap` variant
    // gets an AP backend, Disabled until connected, ConsoleConnected at SLOT_CONNECTED).
    #[test]
    fn get_connection_state_reports_the_ap_slot_only() {
        let e = engine();
        let states = |e: &PackEngine| -> (i64, i64, i64, i64) {
            eval(
                e,
                r#"return AutoTracker:GetConnectionState("AP"), AutoTracker:GetConnectionState("SNES"),
                    AutoTracker:GetConnectionState("UAT"), AutoTracker:GetConnectionState("")"#,
            )
        };
        assert_eq!(states(&e), (0, -1, -1, -1));
        e.set_session(p4());
        assert_eq!(states(&e), (3, -1, -1, -1));
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let map_only = PackEngine::load(
            Pack::open(&dir)
                .unwrap()
                .with_variant("items_only")
                .unwrap(),
        )
        .unwrap();
        map_only.set_session(p4());
        assert_eq!(states(&map_only).0, -1, "no AP backend without the ap flag");
    }

    // luaglue _luamethod.17.h:81-82: a `const char*` argument is luaL_checkstring.
    #[test]
    fn get_item_name_needs_a_game() {
        let e = engine();
        let err = e
            .lua()
            .load("return Archipelago:GetItemName(100)")
            .exec()
            .unwrap_err();
        assert!(err.to_string().contains("GetItemName"), "{err}");
    }

    // apclientpp 79621690 apclient.hpp:657-748: alias of the own team (slot 0 is "Server"),
    // game from slot_info (0 is "Archipelago", unknown ""), item name from the game, then
    // "Archipelago", else "Unknown"; an empty game searches every package.
    #[test]
    fn session_lookups_follow_apclientpp() {
        let e = engine();
        let names = |pairs: &[(i64, &str)]| -> HashMap<i64, String> {
            pairs.iter().map(|(id, n)| (*id, n.to_string())).collect()
        };
        let player = |team, slot, alias: &str| NetworkPlayer {
            team,
            slot,
            alias: alias.into(),
            name: "n".into(),
        };
        e.set_session(SessionInfo {
            seed: "S1".into(),
            players: vec![player(1, 2, "Other team"), player(0, 2, "Two")],
            games: BTreeMap::from([(2, "Gm".into()), (4, "Mine".into())]),
            item_names: BTreeMap::from([
                ("Archipelago".into(), names(&[(-1, "Nothing")])),
                ("Gm".into(), names(&[(100, "Gm Sword")])),
                ("Mine".into(), names(&[(100, "Sword"), (7, "Bow")])),
            ]),
            checked: BTreeSet::from([3]),
            missing: BTreeSet::from([5, 4]),
            ..p4()
        });
        let aliases: (String, String, String) = eval(
            &e,
            "return Archipelago:GetPlayerAlias(0), Archipelago:GetPlayerAlias(2), Archipelago:GetPlayerAlias(9)",
        );
        assert_eq!(aliases, ("Server".into(), "Two".into(), "Unknown".into()));
        let games: (String, String, String) = eval(
            &e,
            "return Archipelago:GetPlayerGame(0), Archipelago:GetPlayerGame(2), Archipelago:GetPlayerGame(9)",
        );
        assert_eq!(games, ("Archipelago".into(), "Gm".into(), String::new()));
        let items: (String, String, String, String, String) = eval(
            &e,
            r#"return Archipelago:GetItemName(100, "Gm"), Archipelago:GetItemName(-1, "Gm"),
                Archipelago:GetItemName(7, "Gm"), Archipelago:GetItemName(100, ""),
                Archipelago:GetItemName(100, "Nope")"#,
        );
        assert_eq!(
            items,
            (
                "Gm Sword".into(),
                "Nothing".into(),
                "Unknown".into(),
                "Sword".into(),
                "Unknown".into()
            )
        );
        let rest: (String, Vec<i64>, Vec<i64>) = eval(
            &e,
            "return Archipelago.Seed, Archipelago.CheckedLocations, Archipelago.MissingLocations",
        );
        assert_eq!(rest, ("S1".into(), vec![3], vec![4, 5]));
        e.dispatch(&HandlerEvent::Location {
            id: 4,
            name: "L".into(),
        });
        let after: (Vec<i64>, Vec<i64>) = eval(
            &e,
            "return Archipelago.CheckedLocations, Archipelago.MissingLocations",
        );
        assert_eq!(after, (vec![3, 4], vec![5]));
        let used = e.api_usage().used;
        for name in [
            "Archipelago:GetItemName",
            "Archipelago.Seed",
            "Archipelago.MissingLocations",
        ] {
            assert!(used.contains(name), "{name} in {used:?}");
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
        e.set_session(p4());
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
        e.set_session(p4());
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
        e.set_session(p4());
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
    fn events_without_a_lua_handler_reach_no_handler() {
        let e = engine();
        e.dispatch(&HandlerEvent::HintPoints(3));
        e.dispatch(&HandlerEvent::Error("refused".into()));
        assert!(log(&e).is_empty());
        assert_eq!(handler_errors(&e), Vec::<String>::new());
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
        // The same message twice: kept once, counted twice (init.lua's 2 errors before).
        let errors = handler_errors(&e);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(e.error_count(), 4);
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
