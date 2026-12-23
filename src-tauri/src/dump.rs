//! `amethyst-dev dump`: AP frames in, every `LOCATION_MAPPING` section's state out.
//!
//! Live and replay share [`step`], so a recorded transcript replays through exactly the code
//! the live connection ran. Output keys are the pack's `LOCATION_MAPPING` `@` codes, the same
//! keys the PopTracker dump (`tools/poptracker-dump/dump.lua`) prints, so parity is a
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
/// The prefixes of the PopTracker UI and pin dump lines (`dump.lua` with a [`ui_codes`] chunk).
pub const UI_MARKER: &str = "AMETHYST_UI ";
pub const PINS_MARKER: &str = "AMETHYST_PINS ";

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
    /// [`PackEngine::location_mapping`] like `Tracker:FindObjectForCode`.
    pub fn of(engine: &PackEngine) -> Result<Dump, String> {
        engine.settle();
        let mapping = engine
            .location_mapping()
            .map_err(|e| format!("reading LOCATION_MAPPING: {e}"))?
            .ok_or("the pack defines no LOCATION_MAPPING table")?;
        let sections = mapping
            .into_values()
            .flatten()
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

/// The Lua chunk `make-override.sh` puts before `dump.lua`: `AMETHYST_UI_SECTIONS` (every
/// section full ID) and `AMETHYST_UI_LOCATIONS` (every location ID), in load order, a duplicate
/// ID kept at its first place (the one `FindObjectForCode` finds). Also returns the counts
/// `(sections, locations, map locations)`; map locations count every location, duplicates too.
/// It starts with a newline, like `dump.lua`, since a pack script may not end with one.
pub fn ui_codes(engine: &PackEngine) -> (String, [usize; 3]) {
    engine.settle();
    let locs = crate::lua::tracker::locations(engine.lua());
    let mut seen = std::collections::HashSet::new();
    let sections: Vec<&str> = locs
        .sections
        .iter()
        .map(|s| s.full_id.as_str())
        .filter(|id| seen.insert(*id))
        .collect();
    seen.clear();
    let locations: Vec<&str> = locs
        .locations
        .iter()
        .map(|l| l.id.as_str())
        .filter(|id| seen.insert(*id))
        .collect();
    let pins = locs.locations.iter().map(|l| l.map_locations.len()).sum();
    let table = |name: &str, ids: &[&str]| {
        let body: String = ids
            .iter()
            .map(|id| format!("{},\n", lua_quote(id)))
            .collect();
        format!("{name} = {{\n{body}}}\n")
    };
    let chunk = format!(
        "\n-- amethyst-dev ui-codes (see docs/m3-fixtures.md)\n{}{}",
        table("AMETHYST_UI_SECTIONS", &sections),
        table("AMETHYST_UI_LOCATIONS", &locations)
    );
    (chunk, [sections.len(), locations.len(), pins])
}

/// A Lua 5.3 string literal for `s`: control bytes as 3-digit `\ddd`, so a digit after one
/// still reads right (Rust's `{:?}` writes `\0`, which Lua reads as `\01` before a `1`).
fn lua_quote(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03}", c as u8)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSection {
    pub level: i64,
    pub available: i64,
    pub count: i64,
    pub highlight: i64,
}

/// An `AMETHYST_UI` line: every section and location `FindObjectForCode` resolves (`null`:
/// nothing, or not a section), sorted by ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiDump {
    pub sections: BTreeMap<String, Option<UiSection>>,
    pub locations: BTreeMap<String, Option<i64>>,
}

/// `<point>.ui.expected.json`: the last `AMETHYST_UI` line and the last `AMETHYST_PINS` line
/// (`null` without the patched PopTracker's `AmethystPins`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiExpected {
    pub ui: UiDump,
    pub pins: Option<Value>,
}

impl UiExpected {
    pub fn from_poptracker_log(log: &str) -> Result<UiExpected, String> {
        let last = |marker: &str| {
            log.lines()
                .rev()
                .find_map(|l| l.split_once(marker).map(|(_, j)| j))
        };
        let ui = last(UI_MARKER).ok_or(format!("no {UI_MARKER:?} line in the log"))?;
        let ui = serde_json::from_str(ui).map_err(|e| format!("bad UI line: {e}"))?;
        let pins = last(PINS_MARKER)
            .map(|j| serde_json::from_str(j).map_err(|e| format!("bad pins line: {e}")))
            .transpose()?;
        Ok(UiExpected { ui, pins })
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("UI dump always serialises")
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

    #[test]
    fn ui_codes_lists_every_section_and_location_once_in_load_order() {
        let e = engine();
        let (once, counts) = ui_codes(&e);
        // Loading a file again renames its locations to `ID[1]` (tracker.cpp:426-455): new IDs,
        // listed after the first ones.
        e.lua()
            .load(r#"Tracker:AddLocations("locations/map.json")"#)
            .exec()
            .unwrap();
        let (chunk, again) = ui_codes(&e);
        assert!(chunk.starts_with(once.split("}\n").next().unwrap()));
        assert!(chunk.contains("[1]"), "{chunk}");
        assert!(again.iter().zip(counts).all(|(a, c)| *a > c));

        let locs = crate::lua::tracker::locations(e.lua());
        let first = |ids: Vec<&String>| {
            let mut v: Vec<String> = Vec::new();
            for id in ids {
                if !v.contains(id) {
                    v.push(id.clone());
                }
            }
            v
        };
        let secs = first(locs.sections.iter().map(|s| &s.full_id).collect());
        let ls = first(locs.locations.iter().map(|l| &l.id).collect());
        assert!(secs.len() > 3 && ls.len() > 3, "{secs:?} {ls:?}");
        e.lua().load(&chunk).exec().unwrap();
        let got: (Vec<String>, Vec<String>) =
            eval(&e, "return AMETHYST_UI_SECTIONS, AMETHYST_UI_LOCATIONS");
        assert_eq!(got, (secs.clone(), ls.clone()));
        assert_eq!(again[..2], [secs.len(), ls.len()]);
    }

    #[test]
    fn ui_codes_quotes_ids_as_lua_strings() {
        let (chunk, _) = ui_codes(&engine());
        let lua = mlua::Lua::new();
        for odd in ["a\"b\\c\nd\u{1b}é\u{200b}", "a\u{0}1", "\u{7f}9\t"] {
            let back: String = lua
                .load(format!("return {}", lua_quote(odd)))
                .eval()
                .unwrap();
            assert_eq!(back, odd);
        }
        assert!(chunk.starts_with("\n-- amethyst-dev ui-codes"));
    }

    /// `dump.lua` with the `ui_codes` chunk prints, at the idle point, an `AMETHYST_UI` line
    /// with every section and location as our own Lua reads see them, after `AMETHYST_DUMP`;
    /// `AMETHYST_PINS` only once an `AmethystPins` global exists.
    #[test]
    fn dump_lua_prints_ui_line_and_pins_when_available() {
        let e = engine();
        let (chunk, _) = ui_codes(&e);
        e.lua()
            .load(
                r#"OUT = {}
                print = function(s) OUT[#OUT + 1] = s end
                Tracker:FindObjectForCode("@Overworld/Cave/Chest").Highlight = 3"#,
            )
            .exec()
            .unwrap();
        e.lua().load(&chunk).exec().unwrap();
        e.lua()
            .load(include_str!("../../tools/poptracker-dump/dump.lua"))
            .exec()
            .unwrap();
        e.dispatch(&HandlerEvent::Clear(json!({"list": [1]})));
        e.run_frames(3.0);
        let lines = e.lua().load("return OUT").eval::<Vec<String>>().unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with(POPTRACKER_MARKER));
        assert!(lines[1].starts_with(UI_MARKER));
        let log = lines.join("\n");
        let got = UiExpected::from_poptracker_log(&log).unwrap();
        assert_eq!(got.pins, None);

        let snap = e.snapshot();
        let locs = crate::lua::tracker::locations(e.lua());
        let views = crate::lua::tracker::section_views(e.lua());
        assert_eq!(got.ui.sections.len(), snap.sections.len());
        for (id, s) in &snap.sections {
            let i = locs.sections.iter().position(|x| &x.full_id == id).unwrap();
            let want = UiSection {
                level: s.level as i64,
                available: s.available,
                count: locs.sections[i].item_count,
                highlight: views[i].2,
            };
            assert_eq!(got.ui.sections[id], Some(want), "{id}");
        }
        assert_eq!(
            got.ui.sections["@Overworld/Cave/Chest".trim_start_matches('@')]
                .unwrap()
                .highlight,
            3
        );
        assert_eq!(got.ui.locations.len(), snap.locations.len());
        for (id, level) in &snap.locations {
            assert_eq!(got.ui.locations[id], Some(*level as i64), "{id}");
        }

        e.lua()
            .load(r#"function AmethystPins() return '{"pins":[[1,0]]}' end OUT = {}"#)
            .exec()
            .unwrap();
        e.dispatch(&HandlerEvent::Clear(json!({"list": [1]})));
        e.run_frames(3.0);
        let lines = e.lua().load("return OUT").eval::<Vec<String>>().unwrap();
        assert_eq!(lines.len(), 3, "{lines:?}");
        let got = UiExpected::from_poptracker_log(&lines.join("\n")).unwrap();
        assert_eq!(got.pins, Some(json!({"pins": [[1, 0]]})));
    }

    #[test]
    fn expected_ui_takes_the_last_lines_and_needs_a_ui_line() {
        let log = r#"AMETHYST_UI {"sections":{"A/B":null},"locations":{"A":1}}
AMETHYST_PINS {"old":true}
[Lua] AMETHYST_UI {"sections":{"Z/Y":{"level":6,"available":0,"count":2,"highlight":1}},"locations":{"Z":null}}
AMETHYST_PINS {"new":true}
"#;
        let got = UiExpected::from_poptracker_log(log).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&got.to_json()).unwrap(),
            json!({"ui": {"sections": {"Z/Y": {"level": 6, "available": 0, "count": 2, "highlight": 1}},
                "locations": {"Z": null}}, "pins": {"new": true}})
        );
        let no_pins = UiExpected::from_poptracker_log(log.lines().next().unwrap()).unwrap();
        assert_eq!(no_pins.pins, None);
        assert!(no_pins.to_json().contains("\"pins\": null"));
        let err =
            UiExpected::from_poptracker_log("AMETHYST_DUMP {}\nAMETHYST_PINS {}").unwrap_err();
        assert!(err.contains("AMETHYST_UI"), "{err}");
        assert!(UiExpected::from_poptracker_log("AMETHYST_UI {").is_err());
    }
}
