//! `amethyst-dev dump`: AP frames in, every `LOCATION_MAPPING` section's state out.
//!
//! Live and replay share [`step`], so a recorded transcript replays through exactly the code
//! the live connection ran. Output keys are the pack's `LOCATION_MAPPING` `@` codes, the same
//! keys the PopTracker dump (`tools/poptracker-dump/autotracking.lua`) prints, so parity is a
//! plain key-by-key compare.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ap::protocol::{ClientMessage, GameData};
use crate::ap::session::{HandlerEvent, Session};
use crate::engine::PackEngine;
use crate::lua::archipelago::SessionInfo;

/// The prefix of the PopTracker dump line.
pub const POPTRACKER_MARKER: &str = "AMETHYST_DUMP ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub level: i64,
    pub available: i64,
}

/// `{"sections": {"@code": {"level", "available"} | null}}`, sorted by code. `null`: the code
/// finds no section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dump {
    pub sections: BTreeMap<String, Option<Section>>,
}

impl Dump {
    /// Settles the engine ([`PackEngine::settle`]), then resolves every unique `@` code of
    /// the pack's `LOCATION_MAPPING` global (values are code lists, or one code string as in
    /// Celeste) like `Tracker:FindObjectForCode`.
    pub fn of(engine: &PackEngine) -> Result<Dump, String> {
        engine.settle();
        let codes: Option<Vec<String>> = engine
            .lua()
            .load(
                r#"if type(LOCATION_MAPPING) ~= "table" then return nil end
                local out = {}
                local function add(code)
                    if type(code) == "string" and code:sub(1, 1) == "@" then
                        out[#out + 1] = code
                    end
                end
                for _, v in pairs(LOCATION_MAPPING) do
                    if type(v) == "table" then
                        for _, code in ipairs(v) do add(code) end
                    else
                        add(v)
                    end
                end
                return out"#,
            )
            .eval()
            .map_err(|e| format!("reading LOCATION_MAPPING: {e}"))?;
        let codes = codes.ok_or("the pack defines no LOCATION_MAPPING table")?;
        let sections = codes
            .into_iter()
            .map(|code| {
                let s = engine.section_for_code(&code).map(|s| Section {
                    level: s.level as i64,
                    available: s.available,
                });
                (code, s)
            })
            .collect();
        Ok(Dump { sections })
    }

    /// The last `AMETHYST_DUMP` line of a PopTracker log. Its `_VERSION` and `PlayerNumber`
    /// are dropped: only `sections` is compared.
    pub fn from_poptracker_log(log: &str) -> Result<Dump, String> {
        let json = log
            .lines()
            .rev()
            .find_map(|l| l.split_once(POPTRACKER_MARKER).map(|(_, j)| j))
            .ok_or(format!("no {POPTRACKER_MARKER:?} line in the log"))?;
        serde_json::from_str(json).map_err(|e| format!("bad dump line: {e}"))
    }

    /// Pretty JSON, one key per line, so two dumps diff cleanly.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("dump always serialises")
    }
}

/// Runs one server text frame through `session` and `engine`: the session is set before its
/// `Clear` is dispatched, every event goes to the pack's handlers, and the packets to send are
/// the session's plus what the handlers queued (`Get`/`SetNotify`).
pub fn step(
    session: &mut Session,
    engine: &PackEngine,
    frame: &str,
) -> Result<Vec<ClientMessage>, String> {
    let mut out = session.handle_frame(frame, |s, ev| {
        if let (HandlerEvent::Clear(_), Some(info)) = (ev, SessionInfo::of(s)) {
            engine.set_session(info);
        }
        engine.dispatch(ev);
    })?;
    out.extend(engine.take_outgoing());
    Ok(out)
}

/// The line `--record` writes for an inbound frame: the frame without its `DataPackage`
/// packets (`None` if nothing is left). Unchanged frames are kept byte for byte.
pub fn record_line(frame: &str) -> Option<String> {
    let packets: Vec<Value> = serde_json::from_str(frame).ok()?;
    let is_dp = |p: &Value| p["cmd"] == "DataPackage";
    if !packets.iter().any(is_dp) && !frame.contains('\n') {
        return Some(frame.to_owned());
    }
    let kept: Vec<Value> = packets.into_iter().filter(|p| !is_dp(p)).collect();
    (!kept.is_empty()).then(|| Value::Array(kept).to_string())
}

/// What `--record-datapackage` writes: `{game: package}` for the connected slot's game.
pub fn slot_datapackage(session: &Session) -> Option<String> {
    let game = &session.slot()?.game;
    let data = session.datapackage(game)?;
    Some(serde_json::json!({ game: data }).to_string())
}

/// Feeds recorded frames (JSONL) through [`step`] after preloading `datapackage` (as written by
/// [`slot_datapackage`]). What the session would send is discarded; `cache_dir` is only read.
pub fn replay(
    engine: &PackEngine,
    frames: &str,
    datapackage: &str,
    cache_dir: &Path,
) -> Result<(), String> {
    let games: BTreeMap<String, GameData> =
        serde_json::from_str(datapackage).map_err(|e| format!("bad data package file: {e}"))?;
    let mut session = Session::new("", "", "", cache_dir);
    for (game, data) in &games {
        session.preload_datapackage(game, data);
    }
    for (n, line) in frames.lines().enumerate() {
        if !line.trim().is_empty() {
            step(&mut session, engine, line).map_err(|e| format!("frame {}: {e}", n + 1))?;
        }
    }
    if session.slot().is_none() {
        return Err("the recording has no Connected packet".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::Pack;
    use serde_json::json;
    use std::path::PathBuf;

    const GAME: &str = "Pokemon Minipack";

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amethyst-dump-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Minipack plus its AP handlers and a `LOCATION_MAPPING` like Emerald's.
    fn engine() -> PackEngine {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let e = PackEngine::load(Pack::open(&dir).unwrap()).unwrap();
        e.lua()
            .load(
                r#"assert(ScriptHost:LoadScript("scripts/autotracking.lua"))
                LOCATION_MAPPING = {
                    [1] = { "@Overworld/Cave/Chest", "sword" },
                    [2] = { "@Nowhere/Chest", "@Forms/Str/S" },
                }"#,
            )
            .exec()
            .unwrap();
        e
    }

    fn lua_log(e: &PackEngine) -> Vec<String> {
        e.lua().load("return LOG").eval().unwrap()
    }

    /// A live session's inbound frames, in order.
    fn live_frames() -> Vec<String> {
        [
            json!([{"cmd": "RoomInfo", "password": true, "games": [GAME], "tags": [],
                "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
                "generator_version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
                "permissions": {}, "hint_cost": 10, "location_check_points": 1,
                "datapackage_checksums": {"Archipelago": "a1", GAME: "e1"},
                "seed_name": "1", "time": 1.5}]),
            json!([{"cmd": "DataPackage", "data": {"games": {
                "Archipelago": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "a1"},
                GAME: {"item_name_to_id": {"Sword": 100}, "location_name_to_id": {"Chest": 7},
                    "checksum": "e1"}}}}]),
            json!([{"cmd": "Connected", "team": 0, "slot": 4,
                "players": [{"team": 0, "slot": 4, "alias": "Pal", "name": "P"}],
                "missing_locations": [9, 8], "checked_locations": [7],
                "slot_info": {"4": {"name": "P", "game": GAME, "type": 1, "group_members": []}},
                "slot_data": {"goal": 1, "list": [1, 2, 3, 4], "ratio": 0.5}},
                {"cmd": "ReceivedItems", "index": 0, "items": [{"item": 100, "location": 7, "player": 4}]}]),
            json!([{"cmd": "Retrieved", "keys": {"k": 4}}]),
        ]
        .iter()
        .map(Value::to_string)
        .collect()
    }

    #[test]
    fn step_sets_slot_before_clear_and_returns_handler_requests() {
        let e = engine();
        let mut s = Session::new("P", "secret", "u", temp_dir("step"));
        let frames = live_frames();
        let cmds = |out: Vec<ClientMessage>| -> Vec<String> {
            out.iter()
                .map(|m| {
                    serde_json::to_value(m).unwrap()["cmd"]
                        .as_str()
                        .unwrap()
                        .into()
                })
                .collect()
        };
        assert_eq!(
            cmds(step(&mut s, &e, &frames[0]).unwrap()),
            ["GetDataPackage"]
        );
        assert_eq!(cmds(step(&mut s, &e, &frames[1]).unwrap()), ["Connect"]);
        // The Clear handler's SetNotify/Get only go out once the slot is set.
        assert_eq!(
            cmds(step(&mut s, &e, &frames[2]).unwrap()),
            ["SetNotify", "Get"]
        );
        let player: i64 = e
            .lua()
            .load("return Archipelago.PlayerNumber")
            .eval()
            .unwrap();
        assert_eq!(player, 4);
        assert!(lua_log(&e).contains(&"item integer:0 integer:100 Sword integer:4".into()));
        assert_eq!(
            e.errors().len(),
            3,
            "item throws + broken.lua + missing.lua"
        );
    }

    #[test]
    fn replay_of_a_recording_matches_live() {
        let live = engine();
        let mut s = Session::new("P", "secret", "u", temp_dir("live"));
        let mut recorded = Vec::new();
        for f in live_frames() {
            recorded.extend(record_line(&f));
            step(&mut s, &live, &f).unwrap();
        }
        let dp = slot_datapackage(&s).unwrap();
        let jsonl = recorded.join("\n");
        assert_eq!(recorded.len(), 3, "DataPackage frame dropped");
        assert!(!jsonl.contains("secret") && !jsonl.contains("\"Connect\""));
        assert_eq!(
            serde_json::from_str::<Value>(&dp).unwrap(),
            json!({GAME: {"item_name_to_id": {"Sword": 100},
                "location_name_to_id": {"Chest": 7}, "checksum": "e1"}})
        );

        let replayed = engine();
        replay(&replayed, &jsonl, &dp, &temp_dir("replay")).unwrap();
        assert_eq!(
            lua_log(&replayed),
            lua_log(&live),
            "same handler calls, same names"
        );
        assert_eq!(Dump::of(&replayed), Dump::of(&live));
        assert_eq!(replayed.snapshot(), live.snapshot());
    }

    fn eval<T: mlua::FromLuaMulti>(e: &PackEngine, code: &str) -> T {
        e.lua().load(code).eval().unwrap()
    }

    #[test]
    fn replayed_connected_gives_the_archipelago_api_the_session() {
        let e = engine();
        let frames = live_frames().join("\n");
        let dp = json!({GAME: {"item_name_to_id": {"Sword": 100},
            "location_name_to_id": {"Chest": 7}, "checksum": "e1"}})
        .to_string();
        replay(&e, &frames, &dp, &temp_dir("session")).unwrap();
        let got: (String, String, String, String, String) = eval(
            &e,
            r#"local p = Archipelago.PlayerNumber
            return Archipelago:GetPlayerGame(p), Archipelago:GetPlayerAlias(p),
                Archipelago:GetItemName(100, Archipelago:GetPlayerGame(p)),
                Archipelago:GetItemName(5, "Pokemon Minipack"), Archipelago.Seed"#,
        );
        assert_eq!(
            got,
            (
                GAME.into(),
                "Pal".into(),
                "Sword".into(),
                "Unknown".into(),
                "1".into()
            )
        );
    }

    #[test]
    fn checked_and_missing_locations_follow_room_updates() {
        let e = engine();
        let mut s = Session::new("P", "secret", "u", temp_dir("rooms"));
        let mut frames = live_frames();
        frames.push(json!([{"cmd": "RoomUpdate", "checked_locations": [8]}]).to_string());
        frames.push(json!([{"cmd": "RoomUpdate", "checked_locations": [9, 8]}]).to_string());
        let read = |e: &PackEngine| -> (Vec<i64>, Vec<i64>) {
            eval(
                e,
                "return Archipelago.CheckedLocations, Archipelago.MissingLocations",
            )
        };
        assert_eq!(read(&e), (vec![], vec![]), "before Connected");
        for f in &frames {
            step(&mut s, &e, f).unwrap();
            if let Some(slot) = s.slot() {
                let want = (
                    slot.checked.iter().copied().collect(),
                    slot.missing.iter().copied().collect(),
                );
                assert_eq!(read(&e), want, "after {f}");
            }
        }
        assert_eq!(read(&e), (vec![7, 8, 9], vec![]));
    }

    #[test]
    fn replay_without_connected_fails() {
        let frames = live_frames()[..1].join("\n");
        assert!(replay(&engine(), &frames, "{}", &temp_dir("noconn")).is_err());
        assert!(replay(&engine(), "", "nope", &temp_dir("baddp")).is_err());
    }

    #[test]
    fn record_line_drops_datapackage_packets_only() {
        let room = r#"[{"cmd":"RoomInfo","time":1.25}]"#;
        assert_eq!(record_line(room).as_deref(), Some(room));
        assert_eq!(record_line(r#"[{"cmd":"DataPackage","data":{}}]"#), None);
        assert_eq!(
            record_line("[{\"cmd\":\"DataPackage\"},\n{\"cmd\":\"Bounced\"}]").as_deref(),
            Some(r#"[{"cmd":"Bounced"}]"#)
        );
    }

    #[test]
    fn dump_has_every_mapped_code_with_null_for_unknown() {
        let e = engine();
        let d = Dump::of(&e).unwrap();
        let keys: Vec<&str> = d.sections.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["@Forms/Str/S", "@Nowhere/Chest", "@Overworld/Cave/Chest"]
        );
        assert_eq!(d.sections["@Nowhere/Chest"], None);
        let chest = e.section_for_code("@Overworld/Cave/Chest").unwrap();
        assert_eq!(
            d.sections["@Overworld/Cave/Chest"],
            Some(Section {
                level: chest.level as i64,
                available: chest.available
            })
        );
        e.lua().load("LOCATION_MAPPING = nil").exec().unwrap();
        assert!(Dump::of(&e).is_err());
    }

    /// The PopTracker override block prints, after 3 s idle, a line `expected` reads back as
    /// exactly `Dump::of`. Celeste maps an id to one code string instead of a list.
    #[test]
    fn dump_lua_line_parses_and_matches_dump_of() {
        let e = engine();
        e.lua()
            .load(
                r#"LOCATION_MAPPING[3] = "@Overworld/Cave/Chest"
                LOCATION_MAPPING[4] = "@Str/Only"
                OUT = {}
                print = function(s) OUT[#OUT + 1] = s end"#,
            )
            .exec()
            .unwrap();
        e.lua()
            .load(include_str!("../../tools/poptracker-dump/dump.lua"))
            .exec()
            .unwrap();
        e.run_frames(5.0);
        let out = || e.lua().load("return OUT").eval::<Vec<String>>().unwrap();
        assert!(out().is_empty(), "no dump before any event");
        e.dispatch(&HandlerEvent::Clear(json!({"list": [1]})));
        e.run_frames(2.0);
        assert!(out().is_empty(), "no dump before 3 s idle");
        e.run_frames(1.0);
        let lines = out();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with(r#"AMETHYST_DUMP {"_VERSION":"Lua 5.3","PlayerNumber":-1,"#));
        let d = Dump::from_poptracker_log(&lines[0]).unwrap();
        assert!(d.sections.contains_key("@Str/Only"));
        assert_eq!(d, Dump::of(&e).unwrap());
    }

    // Celeste's `CanAccess` only knows its levels after a RunScriptAsync callback.
    #[test]
    fn dump_of_settles_async_scripts_first() {
        let e = engine();
        e.lua()
            .load(
                r#"assert(ScriptHost:LoadScript("scripts/async/logic.lua"))
                LOCATION_MAPPING = { [1] = "@Async/Open" }"#,
            )
            .exec()
            .unwrap();
        let d = Dump::of(&e).unwrap();
        assert_eq!(
            d.sections["@Async/Open"],
            Some(Section {
                level: 6,
                available: 1
            })
        );
    }

    #[test]
    fn expected_takes_the_last_poptracker_line_in_dump_format() {
        let log = r#"loading pack
AMETHYST_DUMP {"_VERSION":"Lua 5.3","PlayerNumber":4,"sections":{"@A/B":{"level":0,"available":1}}}
some noise
[Lua] AMETHYST_DUMP {"_VERSION":"Lua 5.3","PlayerNumber":4,"sections":{"@Z/Y":null,"@A/B":{"level":6,"available":1}}}
"#;
        let d = Dump::from_poptracker_log(log).unwrap();
        assert_eq!(
            d.to_json(),
            r#"{
  "sections": {
    "@A/B": {
      "level": 6,
      "available": 1
    },
    "@Z/Y": null
  }
}"#
        );
        assert_eq!(serde_json::from_str::<Dump>(&d.to_json()).unwrap(), d);
        assert!(Dump::from_poptracker_log("nothing here").is_err());
        assert!(Dump::from_poptracker_log("AMETHYST_DUMP {").is_err());
    }
}
