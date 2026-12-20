//! Sandboxed Lua 5.3 states for PopTracker packs.

pub mod tracker;

use std::collections::BTreeSet;

use mlua::{Function, Lua, LuaOptions, MultiValue, Result, StdLib, Table, Value};

/// PopTracker API usage recorded per Lua state (stored as app data).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApiUsage {
    /// Unimplemented API names that were called, e.g. `Tracker:Foo`.
    pub unimplemented: BTreeSet<String>,
}

/// Globals that get an unimplemented-stub guard.
const GUARDED: [&str; 3] = ["Tracker", "ScriptHost", "Archipelago"];

/// Builds one sandboxed state: base (minus file/chunk loading) + string + table + math.
/// `collectgarbage` is kept: harmless and some packs call it.
pub fn new_state() -> Result<Lua> {
    let lua = Lua::new_with(
        StdLib::STRING | StdLib::TABLE | StdLib::MATH,
        LuaOptions::default(),
    )?;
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
    Ok(lua)
}

/// Makes every missing key of `table` resolve to a no-op that logs
/// `UNIMPLEMENTED <api_name>:<key>` once and records it in [`ApiUsage`].
/// Works for both `T:Foo()` and `T.Foo()` since the stub ignores its arguments.
pub fn guard_table(lua: &Lua, table: &Table, api_name: &'static str) -> Result<()> {
    if lua.app_data_ref::<ApiUsage>().is_none() {
        lua.set_app_data(ApiUsage::default());
    }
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
        .app_data_mut::<ApiUsage>()
        .is_some_and(|mut u| u.unimplemented.insert(full.to_owned()));
    if first {
        eprintln!("UNIMPLEMENTED {full}");
    }
}

/// Snapshot of the API usage recorded in `lua`.
pub fn api_usage(lua: &Lua) -> ApiUsage {
    lua.app_data_ref::<ApiUsage>()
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
    fn states_do_not_share_globals() {
        let a = new_state().unwrap();
        let b = new_state().unwrap();
        a.load("shared = 1; Tracker:OnlyInA()").exec().unwrap();
        let v: Value = b.globals().get("shared").unwrap();
        assert!(v.is_nil());
        assert!(api_usage(&b).unimplemented.is_empty());
    }
}
