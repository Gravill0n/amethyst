//! `ScriptHost:RunScriptAsync(file, arg, callback, progress)`.
//!
//! PopTracker 0.35.4 (`src/core/scripthost.cpp`) runs `file` on a thread in a fresh Lua
//! state (:602-730) and calls `callback(result)` from a later frame (:470-512). We run it
//! synchronously at the call, in a fresh state with the same sandbox, and queue the
//! callback for [`run_callbacks`], which `PackEngine::settle` calls after an evaluation
//! (ROADMAP § Open questions, `RunScriptAsync`). So a callback never runs inside a rule.
//!
//! As in PopTracker, the child state gets `arg` (a copy), the pack-bound `require` and a
//! `ScriptHost` with only `AsyncProgress`; it has no `Tracker`, `Archipelago`,
//! `ImageReference` or `PopVersion` (:612-660, :793-805). Unlike PopTracker it gets no
//! reduced `os` or pack `io`: packs never see io/os here.
//! A missing file raises `Could not load script!` (:438-441); a failing script is logged
//! and its callback is not called (:495-497); a failing callback is logged (:500-504).

use mlua::chunk::ChunkMode;
use mlua::{Lua, Result, Table, Value};
use std::cell::RefCell;
use std::rc::Rc;

use super::{bind, new_state, report_error, scripthost};
use crate::pack::Pack;

/// A finished script whose callbacks wait for [`run_callbacks`].
struct Task {
    /// The script's result, or its error message.
    outcome: std::result::Result<Value, String>,
    /// `ScriptHost:AsyncProgress` values, in call order.
    progress: Vec<Value>,
    callback: Value,
    on_progress: Value,
}

/// Queued tasks of one Lua state (stored as app data).
#[derive(Default)]
struct Pending(Vec<Task>);

/// Deeper tables (or a cycle) fail the copy, like lua_json.h `maxDepth`.
// ponytail: PopTracker allows 1000; that overflows a 2 MB Rust stack in debug builds.
const MAX_DEPTH: usize = 100;

/// Binds `ScriptHost:RunScriptAsync` onto the (guarded) `ScriptHost` global, reading from `pack`.
pub fn install(lua: &Lua, pack: Pack) -> Result<()> {
    lua.set_app_data(Pending::default());
    let host: Table = lua.globals().get("ScriptHost")?;
    let run = lua.create_function(
        move |lua, (_, file, arg, callback, on_progress): (Value, String, Value, Value, Value)| {
            run_script_async(lua, &pack, &file, arg, callback, on_progress)
        },
    )?;
    bind(lua, &host, "ScriptHost", "RunScriptAsync", run)
}

fn run_script_async(
    lua: &Lua,
    pack: &Pack,
    file: &str,
    arg: Value,
    callback: Value,
    on_progress: Value,
) -> Result<Table> {
    // `Pack::read_text` rejects absolute and `..` paths, so a script can't leave the pack.
    let text = pack
        .read_text(file)
        .map_err(|_| mlua::Error::runtime("Could not load script!"))?;
    let child = new_state()?;
    let progress = Rc::new(RefCell::new(Vec::new()));
    sandbox(&child, lua, pack, progress.clone())?;
    let child_arg = copy(&arg, &child, MAX_DEPTH).unwrap_or_else(|e| {
        eprintln!("Error converting arg: {e}");
        Value::Nil
    });
    child.globals().raw_set("arg", child_arg)?;
    let outcome = child
        .load(text)
        .set_name(file)
        .set_mode(ChunkMode::Text)
        .call::<Value>(scripthost::module_name(file))
        .map(|v| {
            copy(&v, lua, MAX_DEPTH).unwrap_or_else(|e| {
                eprintln!("Error converting result to json: {e}");
                Value::Nil
            })
        })
        .map_err(|e| format!("Error running script async: {e}"));
    let progress = progress.take();
    if let Ok(Some(mut p)) = lua.try_app_data_mut::<Pending>() {
        p.0.push(Task {
            outcome,
            progress,
            callback,
            on_progress,
        });
    }
    lua.create_table()
}

/// Turns a fresh [`new_state`] into PopTracker's async context (see the module docs).
/// `AsyncProgress` copies its value into `parent` at the call, like PopTracker's JSON.
fn sandbox(
    child: &Lua,
    parent: &Lua,
    pack: &Pack,
    progress: Rc<RefCell<Vec<Value>>>,
) -> Result<()> {
    let g = child.globals();
    for name in ["Tracker", "Archipelago", "ImageReference", "PopVersion"] {
        g.raw_set(name, Value::Nil)?;
    }
    let parent = parent.clone();
    let host = child.create_table()?;
    host.raw_set(
        "AsyncProgress",
        child.create_function(move |_, (_, v): (Value, Value)| {
            progress.borrow_mut().push(copy(&v, &parent, MAX_DEPTH)?);
            Ok(())
        })?,
    )?;
    g.raw_set("ScriptHost", host)?;
    let pack = pack.clone();
    let require =
        child.create_function(move |lua, name: String| scripthost::require(lua, &pack, &name))?;
    g.raw_set("require", require)
}

/// Runs the callbacks of every task queued so far: progress values first, then the
/// result. Tasks the callbacks queue wait for the next call. Errors are logged.
pub fn run_callbacks(lua: &Lua) {
    let tasks = lua
        .try_app_data_mut::<Pending>()
        .ok()
        .flatten()
        .map(|mut p| std::mem::take(&mut p.0))
        .unwrap_or_default();
    for task in tasks {
        if !task.on_progress.is_nil() {
            for v in task.progress {
                call(lua, &task.on_progress, v);
            }
        }
        match task.outcome {
            Ok(result) => call(lua, &task.callback, result),
            Err(msg) => report_error(lua, format!("Async error: {msg}")),
        }
    }
}

/// Tasks are waiting for [`run_callbacks`].
pub fn pending(lua: &Lua) -> bool {
    lua.try_app_data_ref::<Pending>()
        .ok()
        .flatten()
        .is_some_and(|p| !p.0.is_empty())
}

fn call(lua: &Lua, f: &Value, arg: Value) {
    let res = match f {
        Value::Function(f) => f.call::<()>(arg),
        other => Err(mlua::Error::runtime(format!(
            "attempt to call a {} value",
            other.type_name()
        ))),
    };
    if let Err(e) = res {
        report_error(lua, format!("Error calling callback for async: {e}"));
    }
}

/// `v` copied into `to` as PopTracker's JSON round trip leaves it (lib/luaglue/lua_json.h
/// :78-180): functions and userdata become nil; a table with only integer keys keeps the
/// positive ones, any string or float key turns its integer keys into strings; other
/// keys are dropped. A table `depth` levels deep (or a cycle) is an error.
// ponytail: PopTracker drops keys <= 0 seen before the first string key; we stringify them all.
fn copy(v: &Value, to: &Lua, depth: usize) -> Result<Value> {
    Ok(match v {
        Value::Boolean(b) => Value::Boolean(*b),
        Value::Integer(i) => Value::Integer(*i),
        Value::Number(n) => Value::Number(*n),
        Value::String(s) => Value::String(to.create_string(&*s.as_bytes())?),
        Value::Table(t) => {
            if depth <= 1 {
                return Err(mlua::Error::runtime("Max depth reached"));
            }
            let pairs = t.pairs::<Value, Value>().collect::<Result<Vec<_>>>()?;
            let object = pairs
                .iter()
                .any(|(k, _)| matches!(k, Value::String(_) | Value::Number(_)));
            let out = to.create_table()?;
            for (k, v) in &pairs {
                let key = match k {
                    Value::Integer(i) if object => Value::String(to.create_string(i.to_string())?),
                    Value::Integer(i) if *i > 0 => Value::Integer(*i),
                    Value::Integer(i) => {
                        eprintln!("Warning: Invalid array index: {i}");
                        continue;
                    }
                    Value::String(_) => copy(k, to, depth)?,
                    Value::Number(_) => Value::String(to.create_string(k.to_string()?)?),
                    other => {
                        eprintln!("Warning: unhandled table key type {}", other.type_name());
                        continue;
                    }
                };
                out.raw_set(key, copy(v, to, depth - 1)?)?;
            }
            Value::Table(out)
        }
        _ => Value::Nil,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::engine::PackEngine;
    use std::path::PathBuf;

    fn engine() -> PackEngine {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        PackEngine::load(Pack::open(&dir).unwrap()).unwrap()
    }

    /// Errors since the load (the minipack's init.lua logs two).
    fn new_errors(e: &PackEngine) -> Vec<String> {
        e.errors().split_off(2)
    }

    fn run(e: &PackEngine, code: &str) {
        e.lua().load(code).exec().unwrap();
    }

    fn eval<T: mlua::FromLuaMulti>(e: &PackEngine, expr: &str) -> T {
        e.lua().load(format!("return {expr}")).eval().unwrap()
    }

    // PopTracker v0.35.4 src/core/scripthost.cpp:612-660 (child libs and globals),
    // :697-707 (module name argument), :793-805 (AsyncProgress), :475-490 (progress first).
    #[test]
    fn script_runs_now_in_a_sandboxed_child_and_callbacks_wait_for_settle() {
        let e = engine();
        run(
            &e,
            r#"ARG = { list = { "a", "b" }, f = print, mixed = { "x", k = "y" } }
            PROGRESS = {}
            RET = ScriptHost:RunScriptAsync("scripts/async/sandbox.lua", ARG,
                function(r) R = r; PROGRESS_AT_RESULT = #PROGRESS end,
                function(p) PROGRESS[#PROGRESS + 1] = p end)"#,
        );
        assert!(eval::<bool>(&e, "R == nil and #PROGRESS == 0"), "deferred");
        assert!(eval::<bool>(
            &e,
            "type(RET) == 'table' and next(RET) == nil"
        ));
        e.settle();
        let (module, required): (String, i64) = eval(&e, "R.module, R.required");
        assert_eq!(module, "async.sandbox");
        assert_eq!(required, 6);
        for name in [
            "io",
            "os",
            "debug",
            "load",
            "Tracker",
            "Archipelago",
            "LoadScript",
        ] {
            assert!(!eval::<bool>(&e, &format!("R.{name}")), "{name} visible");
        }
        let copied: (String, String, bool, String, String, Value) = eval(
            &e,
            r#"ARG.list[1], R.arg.list[2], R.arg.f == nil, R.arg.mixed["1"], R.arg.mixed.k, R.arg.mixed[1]"#,
        );
        assert_eq!(copied.0, "a", "the child changed only its copy");
        assert_eq!(copied.1, "b");
        assert!(copied.2, "functions don't cross");
        assert_eq!((copied.3.as_str(), copied.4.as_str()), ("x", "y"));
        assert!(copied.5.is_nil(), "mixed tables get string keys");
        let progress: (String, i64, i64) =
            eval(&e, "PROGRESS[1], PROGRESS[2].n, PROGRESS_AT_RESULT");
        assert_eq!(progress, ("first".into(), 2, 2));
        assert!(new_errors(&e).is_empty(), "{:?}", e.errors());
        assert!(e.api_usage().used.contains("ScriptHost:RunScriptAsync"));
    }

    // PopTracker v0.35.4 src/core/scripthost.cpp:690-693: the async thread's count hook only
    // checks for pack unload, so the child has no instruction limit; its callback goes through
    // runLuaFunction without an exec limit (scripthost.cpp:495-504, scripthost.h:147).
    #[test]
    fn async_scripts_and_their_callbacks_are_not_capped() {
        let e = engine();
        run(
            &e,
            r#"ScriptHost:RunScriptAsync("scripts/async/spin.lua", nil, function(n) N = n end)
            ScriptHost:RunScriptAsync("scripts/async/levels.lua", nil, function()
                for i = 1, 1000000 do end
                CB_DONE = true
            end)"#,
        );
        e.settle();
        assert_eq!(eval::<(i64, bool)>(&e, "N, CB_DONE"), (1_000_000, true));
        assert!(new_errors(&e).is_empty(), "{:?}", e.errors());
    }

    // PopTracker v0.35.4 src/core/scripthost.cpp:438-441, :495-504.
    #[test]
    fn errors_are_raised_for_missing_files_and_logged_for_scripts_and_callbacks() {
        let e = engine();
        let missing: String = eval(
            &e,
            r#"tostring(select(2, pcall(ScriptHost.RunScriptAsync, ScriptHost, "../outside.lua", nil, print)))"#,
        );
        assert!(missing.contains("Could not load script!"), "{missing}");
        run(
            &e,
            r#"ScriptHost:RunScriptAsync("scripts/broken.lua", nil, function() BROKEN_CB = true end)
            ScriptHost:RunScriptAsync("scripts/async/levels.lua", nil, function() error("cb boom") end)
            ScriptHost:RunScriptAsync("scripts/async/levels.lua", nil)"#,
        );
        e.settle();
        assert!(eval::<Value>(&e, "BROKEN_CB").is_nil());
        let errors = new_errors(&e);
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[0].starts_with("Async error: Error running script async:"));
        assert!(errors[0].contains("broken on purpose"), "{errors:?}");
        assert!(errors[1].starts_with("Error calling callback for async:"));
        assert!(errors[1].contains("cb boom"), "{errors:?}");
        assert!(
            errors[2].contains("attempt to call a nil value"),
            "{errors:?}"
        );
    }

    #[test]
    fn settle_stops_at_its_cap_when_callbacks_keep_queueing() {
        let e = engine();
        run(
            &e,
            r#"RUNS = 0
            function again() RUNS = RUNS + 1; ScriptHost:RunScriptAsync("scripts/async/levels.lua", nil, again) end
            again()"#,
        );
        e.settle();
        let runs: i64 = eval(&e, "RUNS");
        assert!((2..=1000).contains(&runs), "{runs}");
        let errors = new_errors(&e);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("settle"), "{errors:?}");
    }

    #[test]
    fn copy_follows_poptracker_json_round_trip() {
        let from = Lua::new();
        let to = Lua::new();
        let v: Value = from
            .load(r#"return { [1] = "a", [3] = "c", [0] = "zero", [-1] = "neg", [true] = 1, nested = { 1.5, { x = 2 } } }"#)
            .eval()
            .unwrap();
        // A string key makes it an object: integer keys become strings.
        to.globals()
            .set("T", copy(&v, &to, MAX_DEPTH).unwrap())
            .unwrap();
        let got: (String, String, String, String, Value, f64, i64) = to
            .load(r#"return T["1"], T["3"], T["0"], T["-1"], T[true], T.nested[1], T.nested[2].x"#)
            .eval()
            .unwrap();
        assert_eq!(
            (got.0, got.1, got.2, got.3),
            ("a".into(), "c".into(), "zero".into(), "neg".into())
        );
        assert!(got.4.is_nil());
        assert_eq!((got.5, got.6), (1.5, 2));

        let arr: Value = from
            .load(r#"return { "a", nil, "c", [0] = "zero" }"#)
            .eval()
            .unwrap();
        to.globals()
            .set("A", copy(&arr, &to, MAX_DEPTH).unwrap())
            .unwrap();
        let got: (String, Value, String, Value) =
            to.load("return A[1], A[2], A[3], A[0]").eval().unwrap();
        assert_eq!((got.0.as_str(), got.2.as_str()), ("a", "c"));
        assert!(got.1.is_nil() && got.3.is_nil());

        let cycle: Value = from.load("local t = {}; t.t = t; return t").eval().unwrap();
        assert!(copy(&cycle, &to, MAX_DEPTH).is_err());
    }
}
