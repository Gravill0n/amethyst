//! Sandboxed Lua 5.3 states for PopTracker packs.

pub mod archipelago;
pub mod asyncscript;
pub mod luaitem;
pub mod scripthost;
pub mod tracker;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mlua::{Function, Lua, LuaOptions, MultiValue, Result, StdLib, Table, Value};

/// PopTracker API usage recorded per Lua state (stored as app data).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApiUsage {
    /// Implemented APIs the pack used, e.g. `Tracker:AddItems`, `JsonItem.Active`.
    pub used: BTreeSet<String>,
    /// Unimplemented API names that were called, e.g. `Tracker:Foo`.
    pub unimplemented: BTreeSet<String>,
}

/// The ROADMAP "PopTracker compat surface" M0 (Emerald) column, Lua API rows,
/// spelled the way [`ApiUsage`] records names.
pub const M0_MUST_HAVE: [&str; 21] = [
    "Tracker:AddItems",
    "Tracker:AddLocations",
    "Tracker:AddMaps",
    "Tracker:AddLayouts",
    "Tracker:FindObjectForCode",
    "Tracker:ProviderCountForCode",
    "Tracker.BulkUpdate",
    "Tracker.AllowDeferredLogicUpdate",
    "Tracker:UiHint",
    "ScriptHost:LoadScript",
    "ScriptHost:AddWatchForCode",
    "Archipelago:AddClearHandler",
    "Archipelago:AddItemHandler",
    "Archipelago:AddLocationHandler",
    "Archipelago:AddBouncedHandler",
    "Archipelago:AddRetrievedHandler",
    "Archipelago:AddSetReplyHandler",
    "Archipelago.PlayerNumber",
    "Archipelago.TeamNumber",
    "Archipelago:Get",
    "Archipelago:SetNotify",
];

/// How an API the pack touched relates to the M0 plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiClass {
    /// Implemented and on [`M0_MUST_HAVE`].
    MustHave,
    /// Implemented but not on [`M0_MUST_HAVE`].
    OffList,
    /// Called but not implemented (logged as `UNIMPLEMENTED`).
    Unimplemented,
}

impl ApiClass {
    pub fn label(self) -> &'static str {
        match self {
            ApiClass::MustHave => "must-have",
            ApiClass::OffList => "off-list",
            ApiClass::Unimplemented => "unimplemented",
        }
    }
}

impl ApiUsage {
    /// Every touched API with its class, sorted by name.
    pub fn classified(&self) -> Vec<(&str, ApiClass)> {
        let mut rows: Vec<_> = self
            .used
            .iter()
            .map(|n| {
                let class = if M0_MUST_HAVE.contains(&n.as_str()) {
                    ApiClass::MustHave
                } else {
                    ApiClass::OffList
                };
                (n.as_str(), class)
            })
            .chain(
                self.unimplemented
                    .iter()
                    .map(|n| (n.as_str(), ApiClass::Unimplemented)),
            )
            .collect();
        rows.sort_by_key(|(n, _)| *n);
        rows
    }
}

/// One `<class>  <api>` row per touched API, then the count per class.
impl fmt::Display for ApiUsage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rows = self.classified();
        for (name, class) in &rows {
            writeln!(f, "{:<14} {name}", class.label())?;
        }
        let n = |c| rows.iter().filter(|(_, k)| *k == c).count();
        write!(
            f,
            "{} must-have, {} off-list, {} unimplemented",
            n(ApiClass::MustHave),
            n(ApiClass::OffList),
            n(ApiClass::Unimplemented)
        )
    }
}

/// Distinct script errors a state keeps (later ones are only counted).
pub const MAX_ERRORS: usize = 100;

/// Pack script errors of one Lua state (stored as app data): the first [`MAX_ERRORS`]
/// distinct messages, and how many were reported in all.
#[derive(Default)]
struct ScriptErrors {
    first: Vec<String>,
    total: usize,
}

/// Bytes one Lua state may allocate; past that an allocation fails with a Lua memory error.
pub const MEMORY_LIMIT: usize = 512 << 20;

/// Globals that get an unimplemented-stub guard.
const GUARDED: [&str; 5] = [
    "Tracker",
    "ScriptHost",
    "Archipelago",
    "ImageReference",
    "AutoTracker",
];

/// `PopVersion`: the PopTracker version packs are checked against (Celeste gates its
/// autotracking on it).
pub const POP_VERSION: &str = "0.35.4";

/// Builds one sandboxed state: base (minus file/chunk loading) + string + table + math.
/// `collectgarbage` is kept: harmless and some packs call it.
pub fn new_state() -> Result<Lua> {
    let lua = Lua::new_with(
        StdLib::STRING | StdLib::TABLE | StdLib::MATH,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(MEMORY_LIMIT)?;
    lua.set_app_data(ScriptErrors::default());
    lua.set_app_data(ApiUsage::default());
    lua.set_app_data(InCap(Cell::new(false)));
    let g = lua.globals();
    for name in ["dofile", "loadfile", "load"] {
        g.raw_set(name, Value::Nil)?;
    }
    g.raw_set(
        "print",
        lua.create_function(|_, args: MultiValue| {
            let parts: Vec<String> = args
                .iter()
                .map(|v| v.to_string().unwrap_or_else(|_| v.type_name().into()))
                .collect();
            eprintln!("[lua] {}", parts.join("\t"));
            Ok(())
        })?,
    )?;
    for name in GUARDED {
        let t = lua.create_table()?;
        guard_table(&lua, &t, name)?;
        g.raw_set(name, t)?;
    }
    g.raw_set("PopVersion", POP_VERSION)?;
    // PopTracker v0.35.4 src/core/imagereference.cpp:10: the path itself stands for the image.
    let images: Table = g.get("ImageReference")?;
    let from_path = lua.create_function(|_, (_, path): (Value, String)| Ok(path))?;
    bind(
        &lua,
        &images,
        "ImageReference",
        "FromPackRelativePath",
        from_path,
    )?;
    Ok(lua)
}

/// Makes every missing key of `table` resolve to a no-op that logs
/// `UNIMPLEMENTED <api_name>:<key>` once and records it in [`ApiUsage`].
/// Works for both `T:Foo()` and `T.Foo()` since the stub ignores its arguments.
pub fn guard_table(lua: &Lua, table: &Table, api_name: &'static str) -> Result<()> {
    let index = lua.create_function(move |lua, (_t, key): (Value, Value)| {
        let Value::String(key) = key else {
            return Ok(Value::Nil);
        };
        let full = format!("{api_name}:{}", key.to_string_lossy());
        Ok(Value::Function(stub(lua, full)?))
    })?;
    let meta = lua.create_table()?;
    meta.raw_set("__index", index)?;
    table.set_metatable(Some(meta))
}

/// A no-op that records `full` as unimplemented and logs it on first use.
pub fn stub(lua: &Lua, full: String) -> Result<Function> {
    lua.create_function(move |lua, _: MultiValue| {
        record_unimplemented(lua, &full);
        Ok(())
    })
}

/// Records `full` in [`ApiUsage`], logging `UNIMPLEMENTED <full>` the first time.
pub fn record_unimplemented(lua: &Lua, full: &str) {
    let first = lua
        .try_app_data_mut::<ApiUsage>()
        .ok()
        .flatten()
        .is_some_and(|mut u| u.unimplemented.insert(full.to_owned()));
    if first {
        eprintln!("UNIMPLEMENTED {full}");
    }
}

/// Sets `table[key]` to `f`, recording `<api_name>:<key>` as used on every call.
pub fn bind(lua: &Lua, table: &Table, api_name: &str, key: &str, f: Function) -> Result<()> {
    let full = format!("{api_name}:{key}");
    let wrapped = lua.create_function(move |lua, args: MultiValue| {
        record_used(lua, &full);
        f.call::<MultiValue>(args)
    })?;
    table.raw_set(key, wrapped)
}

/// Records `full` as an implemented API the pack used.
pub fn record_used(lua: &Lua, full: &str) {
    if let Ok(Some(mut u)) = lua.try_app_data_mut::<ApiUsage>()
        && !u.used.contains(full)
    {
        u.used.insert(full.to_owned());
    }
}

/// Logs a pack script error, counts it, and keeps it for [`script_errors`] if it is one of
/// the first [`MAX_ERRORS`] distinct messages.
pub fn report_error(lua: &Lua, msg: String) {
    eprintln!("{msg}");
    if let Ok(Some(mut e)) = lua.try_app_data_mut::<ScriptErrors>() {
        e.total += 1;
        if e.first.len() < MAX_ERRORS && !e.first.contains(&msg) {
            e.first.push(msg);
        }
    }
}

/// Instructions one top-level call into pack Lua may run (PopTracker v0.35.4
/// src/core/tracker.h:29 `DEFAULT_EXEC_LIMIT`).
pub const EXEC_LIMIT: u32 = 600_000;

/// A [`capped`] call is in progress, so nested calls share its budget. Set up by
/// [`new_state`] and only flipped later: inserting or removing app data panics while any app
/// data is borrowed.
struct InCap(Cell<bool>);

/// Set when the state's owner stops it (see [`set_stop`]).
struct Stop(Arc<AtomicBool>);

/// Instructions between two checks of the [`set_stop`] flag outside capped calls.
const STOP_CHECK: u32 = 100_000;

/// Makes running Lua code error ("engine stopped") within [`STOP_CHECK`] instructions once
/// `stop` is set, so a pack looping uncapped (init, watches, handlers) can be ended.
// ponytail: like the cap, the error is catchable: `while true do pcall(loop) end` keeps running.
pub fn set_stop(lua: &Lua, stop: Arc<AtomicBool>) -> Result<()> {
    lua.set_app_data(Stop(stop));
    restore_hook(lua)
}

/// The hook outside capped calls: the stop check if [`set_stop`] was called, else none.
fn restore_hook(lua: &Lua) -> Result<()> {
    let stop = lua
        .try_app_data_ref::<Stop>()
        .ok()
        .flatten()
        .map(|s| s.0.clone());
    match stop {
        Some(stop) => lua.set_hook(
            mlua::HookTriggers::new().every_nth_instruction(STOP_CHECK),
            move |_, _| stopped(&stop),
        ),
        None => {
            lua.remove_hook();
            Ok(())
        }
    }
}

fn stopped(stop: &AtomicBool) -> Result<mlua::VmState> {
    if stop.load(Ordering::Relaxed) {
        Err(mlua::Error::runtime("engine stopped"))
    } else {
        Ok(mlua::VmState::Continue)
    }
}

fn in_cap(lua: &Lua, on: Option<bool>) -> bool {
    match lua.try_app_data_ref::<InCap>() {
        Ok(Some(c)) => on.map_or(c.0.get(), |on| c.0.replace(on)),
        _ => false,
    }
}

/// Runs `f`, a `$func` rule or frame handler call into pack Lua, with at most [`EXEC_LIMIT`]
/// instructions: past that the Lua code errors with "instruction limit reached". Nested calls
/// (`$func` from a frame handler) count against the outermost call, so the limit resets per
/// top-level call.
/// Like PopTracker, only those two are capped (tracker.cpp:126-130 and :153,
/// scripthost.cpp:525-528); scripts, watches, AP handlers and callbacks run uncapped, so a
/// pack looping there hangs its engine thread as it hangs PopTracker.
// ponytail: the error is catchable, so `while true do pcall(loop) end` still hangs; needs a non-catchable abort (mlua has none for Lua 5.3).
pub fn capped<R>(lua: &Lua, f: impl FnOnce() -> Result<R>) -> Result<R> {
    if in_cap(lua, None) {
        return f();
    }
    in_cap(lua, Some(true));
    let res = lua
        .set_hook(
            mlua::HookTriggers::new().every_nth_instruction(EXEC_LIMIT),
            |_, _| {
                Err(mlua::Error::runtime(format!(
                    "instruction limit reached ({EXEC_LIMIT})"
                )))
            },
        )
        .and_then(|()| f());
    let restored = restore_hook(lua);
    in_cap(lua, Some(false));
    res.and_then(|r| restored.map(|()| r))
}

/// The first [`MAX_ERRORS`] distinct pack script errors reported in `lua`, oldest first.
pub fn script_errors(lua: &Lua) -> Vec<String> {
    lua.try_app_data_ref::<ScriptErrors>()
        .ok()
        .flatten()
        .map(|e| e.first.clone())
        .unwrap_or_default()
}

/// How many pack script errors were reported in `lua`, repeats included.
pub fn error_count(lua: &Lua) -> usize {
    lua.try_app_data_ref::<ScriptErrors>()
        .ok()
        .flatten()
        .map_or(0, |e| e.total)
}

/// Snapshot of the API usage recorded in `lua`.
pub fn api_usage(lua: &Lua) -> ApiUsage {
    lua.try_app_data_ref::<ApiUsage>()
        .ok()
        .flatten()
        .map(|u| u.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Value;

    #[test]
    fn sandbox_drops_unsafe_globals() {
        let lua = new_state().unwrap();
        for name in [
            "io", "os", "debug", "require", "package", "dofile", "loadfile", "load",
        ] {
            let v: Value = lua.globals().get(name).unwrap();
            assert!(v.is_nil(), "{name} should be nil");
        }
    }

    #[test]
    fn sandbox_keeps_string_table_math() {
        let lua = new_state().unwrap();
        let out: String = lua
            .load(
                r#"
                local t = {}
                table.insert(t, string.format("%d", math.floor(3.7)))
                return t[1]
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(out, "3");
    }

    #[test]
    fn runs_lua_53() {
        let lua = new_state().unwrap();
        let v: String = lua.globals().get("_VERSION").unwrap();
        assert_eq!(v, "Lua 5.3");
    }

    #[test]
    fn pop_version_and_image_references_are_plain_values() {
        let lua = new_state().unwrap();
        let (newer, path): (bool, String) = lua
            .load(
                r#"return PopVersion >= "0.26.0", ImageReference:FromPackRelativePath("images/a.png")"#,
            )
            .eval()
            .unwrap();
        assert!(newer);
        assert_eq!(path, "images/a.png");
        let usage = api_usage(&lua);
        assert!(usage.used.contains("ImageReference:FromPackRelativePath"));
        assert!(usage.unimplemented.is_empty());
    }

    #[test]
    fn print_does_not_error() {
        let lua = new_state().unwrap();
        lua.load(r#"print("hello", 1, nil, {})"#).exec().unwrap();
    }

    #[test]
    fn unimplemented_method_call_returns_nil_and_is_recorded() {
        let lua = new_state().unwrap();
        let v: Value = lua.load("return Tracker:DoesNotExist(1)").eval().unwrap();
        assert!(v.is_nil());
        assert!(
            api_usage(&lua)
                .unimplemented
                .contains("Tracker:DoesNotExist")
        );
    }

    #[test]
    fn unimplemented_dot_call_is_recorded_once() {
        let lua = new_state().unwrap();
        lua.load("ScriptHost.Foo(1); ScriptHost:Foo(); Archipelago.Bar()")
            .exec()
            .unwrap();
        let names: Vec<_> = api_usage(&lua).unimplemented.into_iter().collect();
        assert_eq!(names, ["Archipelago:Bar", "ScriptHost:Foo"]);
    }

    #[test]
    fn bound_functions_record_usage_and_classify() {
        let lua = new_state().unwrap();
        let t: Table = lua.globals().get("Tracker").unwrap();
        let f = lua.create_function(|_, n: i64| Ok(n + 1)).unwrap();
        bind(&lua, &t, "Tracker", "AddItems", f.clone()).unwrap();
        bind(&lua, &t, "Tracker", "Extra", f).unwrap();
        let v: i64 = lua
            .load("Tracker.Missing(); Tracker.Extra(1); return Tracker.AddItems(1)")
            .eval()
            .unwrap();
        assert_eq!(v, 2);
        let usage = api_usage(&lua);
        assert_eq!(
            usage.classified(),
            [
                ("Tracker:AddItems", ApiClass::MustHave),
                ("Tracker:Extra", ApiClass::OffList),
                ("Tracker:Missing", ApiClass::Unimplemented),
            ]
        );
        assert!(
            usage
                .to_string()
                .ends_with("1 must-have, 1 off-list, 1 unimplemented")
        );
    }

    #[test]
    fn reported_errors_are_kept_per_state() {
        let a = new_state().unwrap();
        let b = new_state().unwrap();
        report_error(&a, "boom".into());
        assert_eq!(script_errors(&a), ["boom"]);
        assert!(script_errors(&b).is_empty());
    }

    #[test]
    fn script_errors_keep_the_first_distinct_messages_and_count_all() {
        let lua = new_state().unwrap();
        for n in 0..1000 {
            report_error(&lua, format!("e{}", n % 150));
        }
        let kept = script_errors(&lua);
        assert_eq!(kept.len(), MAX_ERRORS);
        assert_eq!(kept[0], "e0");
        assert_eq!(kept[99], "e99");
        assert_eq!(error_count(&lua), 1000);
    }

    #[test]
    fn a_set_stop_flag_ends_an_uncapped_loop() {
        let lua = new_state().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        set_stop(&lua, stop.clone()).unwrap();
        let spin = lua
            .load("return function() for i = 1, 2e5 do end return true end")
            .eval::<Function>()
            .unwrap();
        assert!(spin.call::<bool>(()).unwrap(), "runs while not stopped");
        // A capped call puts the stop check back afterwards.
        capped(&lua, || spin.call::<bool>(())).unwrap();
        stop.store(true, Ordering::Relaxed);
        let err = lua.load("while true do end").exec().unwrap_err();
        assert!(err.to_string().contains("engine stopped"), "{err}");
    }

    fn engine() -> crate::engine::PackEngine {
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        crate::engine::PackEngine::load(crate::pack::Pack::open(&dir).unwrap()).unwrap()
    }

    fn limit_errors(lua: &Lua) -> usize {
        script_errors(lua)
            .iter()
            .filter(|e| e.contains("instruction limit"))
            .count()
    }

    // PopTracker v0.35.4 sets the count hook only for `$func` rules (tracker.cpp:126-130,
    // :153 `_execLimit`) and frame handlers (scripthost.cpp:525-528 `getExecLimit()`); every
    // other runLuaFunction (scripthost.h:147, execLimit=0 by default) and script load is uncapped.
    #[test]
    fn only_rule_functions_and_frame_handlers_are_capped() {
        let e = engine();
        let lua = e.lua();
        let pack = crate::pack::Pack::open(
            &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack"),
        )
        .unwrap();
        assert!(scripthost::load_script(lua, &pack, "scripts/loop.lua"));
        lua.load(
            r#"ScriptHost:AddWatchForCode("spin", "sword", function()
                for i = 1, 1000000 do end
                WATCH_DONE = true
            end)
            Tracker:FindObjectForCode("sword").Active = true"#,
        )
        .exec()
        .unwrap();
        assert_eq!(limit_errors(lua), 0, "{:?}", script_errors(lua));
        let done: (i64, bool) = lua.load("return LOOP_COUNT, WATCH_DONE").eval().unwrap();
        assert_eq!(done, (1_000_000, true));
        assert_eq!(tracker::call_rule_func(lua, "endless", &[]), 0);
        assert_eq!(limit_errors(lua), 1, "rule function");
        lua.load(r#"ScriptHost:AddOnFrameHandler("loop", endless)"#)
            .exec()
            .unwrap();
        e.run_frames(0.0);
        assert_eq!(limit_errors(lua), 2, "frame handler");
        assert!(!e.snapshot().sections.is_empty(), "evaluation still runs");
    }

    #[test]
    fn the_limit_is_per_top_level_call_and_nested_calls_share_it() {
        let lua = new_state().unwrap();
        // One FORLOOP instruction per iteration: one spin fits, three in one call don't.
        let spin = lua
            .load("return function() for i = 1, 250000 do end end")
            .eval::<Function>()
            .unwrap();
        for _ in 0..3 {
            capped(&lua, || spin.call::<()>(())).unwrap();
        }
        let nested = capped(&lua, || {
            for _ in 0..3 {
                capped(&lua, || spin.call::<()>(()))?;
            }
            Ok(())
        });
        assert!(
            nested
                .unwrap_err()
                .to_string()
                .contains("instruction limit")
        );
        let after: i64 = lua
            .load("local n = 0 for i = 1, 1e6 do n = n + 1 end return n")
            .eval()
            .unwrap();
        assert_eq!(after, 1_000_000, "no hook left outside a capped call");
    }

    #[test]
    fn states_do_not_share_globals() {
        let a = new_state().unwrap();
        let b = new_state().unwrap();
        a.load("shared = 1; Tracker:OnlyInA()").exec().unwrap();
        let v: Value = b.globals().get("shared").unwrap();
        assert!(v.is_nil());
        assert!(api_usage(&b).unimplemented.is_empty());
    }
}
