//! One loaded PopTracker pack: a sandboxed Lua state that ran the pack's `scripts/init.lua`.
//!
//! Like PopTracker, a failing script does not stop loading: errors are logged and kept
//! ([`PackEngine::errors`]), and the engine is returned anyway.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use mlua::{Lua, Result};

use crate::ap::protocol::ClientMessage;
use crate::ap::session::HandlerEvent;
use crate::lua::archipelago::SessionInfo;
use crate::lua::{self, ApiUsage, archipelago, asyncscript, scripthost, tracker};
use crate::pack::Pack;
use crate::pack::items::{Action, ItemPin};
use crate::pack::rules::AccessibilityLevel;

/// A section as Lua reads it: `.AccessibilityLevel` and `.AvailableChestCount`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionState {
    pub level: AccessibilityLevel,
    /// `Tracker::isReachable`: its rule level, never `Cleared`. Lua doesn't read it.
    pub reach: AccessibilityLevel,
    pub available: i64,
}

/// Every section and location by full ID (`Location/Child/Section`), sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub sections: BTreeMap<String, SectionState>,
    /// A location's `.AccessibilityLevel` (its own rules; never `Cleared`).
    pub locations: BTreeMap<String, AccessibilityLevel>,
}

/// What a manual section click changed, to pin: hosted items by code (`clear_as_group`)
/// and the real section's full ID with its cleared count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SectionClick {
    pub items: Vec<(String, ItemPin)>,
    pub section: Option<(String, i64)>,
}

/// [`PackEngine::settle`] passes before it gives up on callbacks that keep queueing.
const SETTLE_PASSES: usize = 100;

pub struct PackEngine {
    lua: Lua,
    /// When frame handlers last ran from [`PackEngine::settle`] (or the load).
    last_frame: Cell<Instant>,
}

impl PackEngine {
    /// Creates a fresh state for `pack` (its selected variant) and runs `scripts/init.lua`.
    /// Only a broken Lua runtime is an `Err`; pack script errors land in [`Self::errors`].
    pub fn load(pack: Pack) -> Result<PackEngine> {
        Self::load_stoppable(pack, Arc::default())
    }

    /// [`Self::load`]; setting `stop` makes the state's Lua code error from then on (see
    /// [`lua::set_stop`]), even during `init.lua`.
    pub fn load_stoppable(pack: Pack, stop: Arc<AtomicBool>) -> Result<PackEngine> {
        let lua = lua::new_state()?;
        lua::set_stop(&lua, stop)?;
        tracker::install(&lua, pack.clone())?;
        scripthost::install(&lua, pack.clone())?;
        archipelago::install(&lua, &pack)?;
        asyncscript::install(&lua, pack.clone())?;
        scripthost::load_script(&lua, &pack, "scripts/init.lua");
        Ok(PackEngine {
            lua,
            last_frame: Cell::new(Instant::now()),
        })
    }

    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Pack script errors so far (failed `LoadScript`, watch callbacks, rule functions).
    /// The first [`lua::MAX_ERRORS`] distinct ones.
    pub fn errors(&self) -> Vec<String> {
        lua::script_errors(&self.lua)
    }

    /// How many pack script errors were reported, repeats included.
    pub fn error_count(&self) -> usize {
        lua::error_count(&self.lua)
    }

    pub fn api_usage(&self) -> ApiUsage {
        lua::api_usage(&self.lua)
    }

    /// The connected session, as the `Archipelago` API reads it (PopTracker's
    /// "not connected" values before). Call it before dispatching that connection's
    /// `Clear`, like apclientpp does.
    pub fn set_session(&self, session: SessionInfo) {
        archipelago::set_session(&self.lua, session)
    }

    /// Runs the pack's Archipelago handlers for `event` (errors land in [`Self::errors`]).
    pub fn dispatch(&self, event: &HandlerEvent) {
        archipelago::dispatch(&self.lua, event)
    }

    /// Packets the pack queued with `Archipelago:Get`/`SetNotify`, for the caller to send.
    pub fn take_outgoing(&self) -> Vec<ClientMessage> {
        archipelago::take_outgoing(&self.lua)
    }

    /// Runs every `ScriptHost:AddOnFrameHandler` handler with `elapsed` seconds since
    /// the previous run (errors land in [`Self::errors`]).
    pub fn run_frames(&self, elapsed: f64) {
        tracker::run_frames(&self.lua, elapsed)
    }

    /// Brings logic up to date: each pass runs the queued `RunScriptAsync` callbacks, then
    /// the frame handlers (elapsed seconds since the previous settle, 0 on later passes),
    /// then evaluates if anything changed, until an evaluation queues no script. Stops
    /// after [`SETTLE_PASSES`] passes with a logged error.
    pub fn settle(&self) {
        let now = Instant::now();
        let mut elapsed = now
            .duration_since(self.last_frame.replace(now))
            .as_secs_f64();
        for _ in 0..SETTLE_PASSES {
            asyncscript::run_callbacks(&self.lua);
            tracker::run_frames(&self.lua, elapsed);
            elapsed = 0.0;
            tracker::fresh_levels(&self.lua);
            if !asyncscript::pending(&self.lua) {
                return;
            }
        }
        lua::report_error(
            &self.lua,
            format!("settle: RunScriptAsync callbacks still queued after {SETTLE_PASSES} passes"),
        );
    }

    /// `Tracker.BulkUpdate` (reading it here is not pack API usage).
    pub fn bulk_update(&self) -> bool {
        tracker::bulk_update(&self.lua)
    }

    /// The pack's `LOCATION_MAPPING` global: AP location id → its `@` codes (values are code
    /// lists, one code string as in Celeste, or lists of `{code, ...}` tables as in the newer AP
    /// template; other values are skipped). `None` if the
    /// global is not a table. Keys that are not integers are skipped.
    pub fn location_mapping(&self) -> Result<Option<BTreeMap<i64, Vec<String>>>> {
        self.lua
            .load(
                r#"if type(LOCATION_MAPPING) ~= "table" then return nil end
                local out = {}
                for k, v in pairs(LOCATION_MAPPING) do
                    local id = math.type(k) == "integer" and k or nil
                    if id then
                        local codes = {}
                        local function add(code)
                            if type(code) == "table" then code = code[1] end
                            if type(code) == "string" and code:sub(1, 1) == "@" then
                                codes[#codes + 1] = code
                            end
                        end
                        if type(v) == "table" then
                            for _, code in ipairs(v) do add(code) end
                        else
                            add(v)
                        end
                        out[id] = codes
                    end
                end
                return out"#,
            )
            .eval()
    }

    pub fn watch_count(&self) -> usize {
        tracker::watch_count(&self.lua)
    }

    /// All sections and locations with current levels.
    pub fn snapshot(&self) -> Snapshot {
        tracker::snapshot(&self.lua)
    }

    /// The section a `@` code (e.g. a `LOCATION_MAPPING` entry, possibly a partial
    /// path) finds via `Tracker:FindObjectForCode`; `None` if it finds no section.
    pub fn section_for_code(&self, code: &str) -> Option<SectionState> {
        tracker::section_for_code(&self.lua, code)
    }

    /// Whether section `idx` (an index into the loaded locations' sections) is shown.
    pub fn section_visible(&self, idx: usize) -> bool {
        tracker::section_visible(&self.lua, idx)
    }

    /// PopTracker's pin state of map location `ml` of location `loc`: bits 1 reachable,
    /// 2 unreachable, 4 sequence break, 8 inspect; 0 all done; -1 hidden.
    pub fn pin_state(&self, loc: usize, ml: usize) -> i8 {
        tracker::pin_state(&self.lua, loc, ml)
    }

    /// The highest `Highlight` of the open sections pin `ml` of `loc` shows.
    pub fn location_highlight(&self, loc: usize, ml: usize) -> i64 {
        tracker::location_highlight(&self.lua, loc, ml)
    }

    /// A manual click on the item `code` finds; the JSON item's new state if it changed.
    pub fn click_item(&self, code: &str, action: Action) -> Option<(String, ItemPin)> {
        tracker::click_item(&self.lua, code, action)
    }

    /// Whether pins on codes `a` and `b` would fight (see [`tracker::pins_overlap`]).
    pub fn pins_overlap(&self, a: &str, b: &str) -> bool {
        tracker::pins_overlap(&self.lua, a, b)
    }

    /// A manual click on section `index` of location ID `loc`: `clear` clears a chest, else
    /// un-clears one.
    pub fn click_section(&self, loc: &str, index: usize, clear: bool) -> SectionClick {
        tracker::click_section(&self.lua, loc, index, clear)
    }

    /// Re-applies the item pin of `code`; `None` if no JSON item has it, else whether it changed.
    pub fn apply_item_pin(&self, code: &str, pin: ItemPin) -> Option<bool> {
        tracker::apply_item_pin(&self.lua, code, pin)
    }

    /// Re-applies the cleared count of section `full_id`; `None` if there is no such section.
    pub fn apply_section_pin(&self, full_id: &str, cleared: i64) -> Option<bool> {
        tracker::apply_section_pin(&self.lua, full_id, cleared)
    }
}

/// A pack in a fresh temp dir whose only script is `scripts/init.lua` = `init` (one `ap`
/// variant).
#[cfg(test)]
pub(crate) fn temp_pack(name: &str, init: &str) -> Pack {
    let dir =
        std::env::temp_dir().join(format!("amethyst-temp-pack-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        format!(r#"{{"name": "Temp", "package_uid": "temp-{name}", "variants": {{"v": {{"display_name": "V", "flags": ["ap"]}}}}}}"#),
    )
    .unwrap();
    std::fs::write(dir.join("scripts/init.lua"), init).unwrap();
    Pack::open(&dir).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn minipack() -> Pack {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        Pack::open(&dir).unwrap()
    }

    fn global<T: mlua::FromLuaMulti>(e: &PackEngine, expr: &str) -> T {
        e.lua().load(format!("return {expr}")).eval().unwrap()
    }

    #[test]
    fn load_runs_variant_init_with_its_module_name() {
        let e = PackEngine::load(minipack()).unwrap();
        assert_eq!(global::<String>(&e, "INIT_MODULE"), "init");
        assert_eq!(e.watch_count(), 1);
        assert!(global::<bool>(
            &e,
            "Tracker:ProviderCountForCode('shield') == 1"
        ));
    }

    // PopTracker v0.35.4 src/core/scripthost.cpp:517-534: every handler gets the elapsed
    // seconds; an error is logged and the next handler still runs.
    #[test]
    fn run_frames_calls_every_handler_with_elapsed_seconds() {
        let e = PackEngine::load(minipack()).unwrap();
        let name: String = e
            .lua()
            .load(
                r#"FRAMES = {}
                ScriptHost:AddOnFrameHandler("bad", function() error("frame boom") end)
                ScriptHost:AddOnFrameHandler("a", function() table.insert(FRAMES, "old") end)
                return ScriptHost:AddOnFrameHandler("a", function(dt) table.insert(FRAMES, dt) end)"#,
            )
            .eval()
            .unwrap();
        assert_eq!(name, "a");
        let before = e.error_count();
        e.run_frames(0.25);
        e.run_frames(1.5);
        assert_eq!(
            global::<String>(&e, "table.concat(FRAMES, ',')"),
            "0.25,1.5"
        );
        // The same message twice: counted twice, kept once.
        assert_eq!(e.error_count(), before + 2);
        let errors = e.errors();
        assert_eq!(errors.len(), before + 1, "{errors:?}");
        assert!(errors[before].contains("frame boom"), "{errors:?}");
    }

    // The Celeste pattern (scripts/logic/logic.lua): rule function → RunScriptAsync →
    // callback toggles an item → logic re-evaluates with the script's result.
    #[test]
    fn settle_reaches_final_levels_of_async_rule_functions() {
        let e = PackEngine::load(minipack()).unwrap();
        assert!(
            e.lua()
                .load(r#"return ScriptHost:LoadScript("scripts/async/logic.lua")"#)
                .eval::<bool>()
                .unwrap()
        );
        let level = |code| e.section_for_code(code).unwrap().level;
        e.settle();
        assert_eq!(level("@Async/Open"), AccessibilityLevel::Normal);
        assert_eq!(level("@Async/Gated"), AccessibilityLevel::None);
        assert_eq!(
            global::<(i64, i64)>(&e, "GENERATE_CALLS, CALLBACKS"),
            (1, 1)
        );

        e.lua()
            .load(r#"Tracker:FindObjectForCode("sword").Active = true"#)
            .exec()
            .unwrap();
        e.settle();
        assert_eq!(level("@Async/Gated"), AccessibilityLevel::Normal);
        assert_eq!(
            global::<(i64, i64)>(&e, "GENERATE_CALLS, CALLBACKS"),
            (2, 2)
        );
        assert!(!global::<bool>(&e, "CALLBACK_DURING_EVAL"));
        assert_eq!(e.errors().len(), 2, "only init.lua's: {:?}", e.errors());
    }

    #[test]
    fn load_script_returns_false_for_missing_and_failing_files() {
        let e = PackEngine::load(minipack()).unwrap();
        let loaded: (bool, bool, bool, bool) = e
            .lua()
            .load("return LOADED.logic, LOADED.missing, LOADED.broken, BROKEN_RAN")
            .eval()
            .unwrap();
        assert_eq!(loaded, (true, false, false, true));
        let errors = e.errors();
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].contains("scripts/missing.lua"));
        assert!(errors[1].contains("broken on purpose"));
    }

    #[test]
    fn variant_without_own_init_runs_root_init() {
        let pack = minipack().with_variant("items_only").unwrap();
        // The root init only returns a value: nothing loaded, nothing failed.
        let e = PackEngine::load(pack).unwrap();
        assert!(e.errors().is_empty());
        assert_eq!(e.watch_count(), 0);
    }

    #[test]
    fn tracker_flags_are_plain_properties() {
        let e = PackEngine::load(minipack()).unwrap();
        let out: (bool, bool, bool, bool, bool, bool) = e
            .lua()
            .load(
                r#"
                local a = Tracker.AllowDeferredLogicUpdate
                local b = Tracker.BulkUpdate
                Tracker.BulkUpdate = 1
                local c = Tracker.BulkUpdate
                Tracker.BulkUpdate = 0
                local d = Tracker.BulkUpdate
                Tracker.BulkUpdate = "x"
                local f = Tracker.BulkUpdate
                Tracker.AllowDeferredLogicUpdate = nil
                return a, b, c, d, f, Tracker.AllowDeferredLogicUpdate
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, (true, false, true, false, true, false));
    }

    #[test]
    fn deferred_logic_update_defaults_on_for_ap_variants_only() {
        let off = PackEngine::load(minipack().with_variant("items_only").unwrap()).unwrap();
        assert!(!global::<bool>(&off, "Tracker.AllowDeferredLogicUpdate"));
    }

    #[test]
    fn other_tracker_keys_still_store_and_guard() {
        let e = PackEngine::load(minipack()).unwrap();
        let v: i64 = e
            .lua()
            .load("Tracker.Custom = 3; Tracker:AddClasses('x'); return Tracker.Custom")
            .eval()
            .unwrap();
        assert_eq!(v, 3);
        assert!(e.api_usage().unimplemented.contains("Tracker:AddClasses"));
    }

    #[test]
    fn loaded_pack_gets_require_but_stays_sandboxed() {
        let e = PackEngine::load(minipack()).unwrap();
        assert!(global::<bool>(&e, "type(require) == 'function'"));
        for name in ["io", "os", "debug", "package", "dofile", "loadfile", "load"] {
            assert!(global::<bool>(&e, &format!("{name} == nil")), "{name}");
        }
    }

    #[test]
    fn api_usage_records_implemented_calls_and_props() {
        let e = PackEngine::load(minipack()).unwrap();
        e.lua()
            .load(r#"local _ = Tracker:FindObjectForCode("sword").Active"#)
            .exec()
            .unwrap();
        let used = e.api_usage().used;
        for name in [
            "ScriptHost:LoadScript",
            "ScriptHost:AddWatchForCode",
            "Tracker:AddItems",
            "Tracker:AddLocations",
            "Tracker:AddMaps",
            "Tracker:AddLayouts",
            "Tracker:FindObjectForCode",
            "Tracker.AllowDeferredLogicUpdate",
            "JsonItem.Active",
        ] {
            assert!(used.contains(name), "{name} in {used:?}");
        }
        assert!(!used.contains("Tracker.BulkUpdate"));
    }

    #[test]
    fn snapshot_matches_lua_reads_and_codes_resolve_like_find_object() {
        let e = PackEngine::load(minipack()).unwrap();
        e.lua()
            .load(
                r#"Tracker:FindObjectForCode("sword").Active = true
                Tracker:FindObjectForCode("@Forms/Str/S").AvailableChestCount = 0"#,
            )
            .exec()
            .unwrap();
        let snap = e.snapshot();
        let lua_view: (i64, i64) = e
            .lua()
            .load(
                r#"local s = Tracker:FindObjectForCode("@Cave/Chest")
                return s.AccessibilityLevel, s.AvailableChestCount"#,
            )
            .eval()
            .unwrap();
        let chest = snap.sections["Overworld/Cave/Chest"];
        assert_eq!((chest.level as i64, chest.available), lua_view);
        assert_eq!(e.section_for_code("@Cave/Chest"), Some(chest));
        assert_eq!(
            snap.sections["Forms/Str/S"],
            SectionState {
                level: AccessibilityLevel::Cleared,
                reach: AccessibilityLevel::Normal,
                available: 0
            }
        );
        assert_eq!(snap.locations["Forms/Str"], AccessibilityLevel::Normal);
        assert_eq!(e.section_for_code("@Forms/Str"), None, "a location");
        assert_eq!(e.section_for_code("Forms/Str/S"), None, "no @");
    }

    #[test]
    fn snapshot_reads_are_not_pack_usage() {
        let e = PackEngine::load(minipack()).unwrap();
        assert!(!e.snapshot().sections.is_empty());
        e.section_for_code("@Cave/Chest").unwrap();
        let used = e.api_usage().used;
        assert!(!used.iter().any(|n| n.starts_with("Location")), "{used:?}");
    }

    // The pack's own onLocation reads it (pmd_eos 0.2.5 scripts/autotracking/archipelago.lua:417-424):
    // each entry is a code string, a list of codes (Emerald) or a list of `{code, item_type}`
    // tables whose first element is the code (newer AP template).
    #[test]
    fn location_mapping_reads_flat_and_nested_entries() {
        let e = PackEngine::load(minipack()).unwrap();
        e.lua()
            .load(
                r#"LOCATION_MAPPING = {
                    [1] = "@A/B/C",
                    [2] = { "@A/B/D", "sword" },
                    [3] = { { "@A/B/E" }, { "sword", "toggle" }, { "@A/B/F", "x" } },
                    ["x"] = { "@A/B/G" },
                }"#,
            )
            .exec()
            .unwrap();
        let m = e.location_mapping().unwrap().unwrap();
        let s = |v: &[&str]| v.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(
            m,
            BTreeMap::from([
                (1, s(&["@A/B/C"])),
                (2, s(&["@A/B/D"])),
                (3, s(&["@A/B/E", "@A/B/F"])),
            ])
        );
    }

    #[test]
    fn an_unbounded_allocation_at_init_fails_its_load_with_a_logged_error() {
        let e = PackEngine::load(temp_pack(
            "oom",
            r#"local t, s = {}, string.rep("x", 1 << 20)
            for i = 1, math.huge do t[i] = s .. i end"#,
        ))
        .unwrap();
        let errors = e.errors();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("memory"), "{errors:?}");
        assert_eq!(global::<i64>(&e, "1 + 1"), 2, "the state still runs");
    }

    // A `__gc` finalizer runs inside whatever allocation triggers a GC step; one calling the API
    // must not find a state borrowed by the Rust code that allocated (it used to panic with
    // "already borrowed").
    #[test]
    fn finalizers_calling_the_api_while_properties_are_read_do_not_panic() {
        let e = PackEngine::load(minipack()).unwrap();
        e.lua()
            .load(
                r#"local mt = {__gc = function()
                    Archipelago:Get({"x"})
                    Tracker:FindObjectForCode("sword")
                    ScriptHost:CreateLuaItem()
                end}
                local item = Tracker:FindObjectForCode("sword")
                local section = Tracker:FindObjectForCode("@Overworld/Cave/Chest")
                local lua_item = ScriptHost:CreateLuaItem()
                lua_item.Name = "n"
                for round = 1, 20 do
                    for i = 1, 1000 do setmetatable({}, mt) end
                    for i = 1, 200 do
                        local _ = Archipelago.CheckedLocations, Archipelago.ClientStatus,
                            Tracker.ActiveVariantUID, item.Type, section.FullID, lua_item.Name
                    end
                end"#,
            )
            .exec()
            .unwrap();
        e.lua().gc_collect().unwrap();
        assert!(e.errors().len() <= 2, "only init.lua's: {:?}", e.errors());
    }
}
