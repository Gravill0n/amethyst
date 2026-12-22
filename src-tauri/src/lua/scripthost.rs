//! `ScriptHost:LoadScript`, following PopTracker 0.35.4 (`src/core/scripthost.cpp`):
//! the file is read from the pack (variant dir first, BOM stripped), loaded as text with
//! the path as chunk name and run with its module name (`scripts/a/b.lua` → `a.b`) as
//! the only argument. Returns `true` on success; a missing file, syntax or runtime
//! error is logged and gives `false`, never a Lua error, so the caller keeps running.
//!
//! `require` follows PopTracker 0.35.4 `src/luasandbox/require.h`: cached by name in the
//! registry `_LOADED` table, `.` → `/`, then the first of `scripts/<n>.LUA`,
//! `scripts/<n>.lua`, `scripts/<n>/init.{LUA,lua}`, `<n>.{LUA,lua}`, `<n>/init.{LUA,lua}`
//! (each variant dir first) runs with the name as argument. A `nil` result is cached as
//! `true`. Missing files (`No such module: <n>`) and script errors are Lua errors, as in
//! PopTracker; the enclosing `LoadScript` logs them.

use mlua::chunk::ChunkMode;
use mlua::{Lua, Result, Table, Value};

use super::{bind, record_used, report_error};
use crate::pack::Pack;

/// Binds `ScriptHost:LoadScript` onto the (guarded) `ScriptHost` global, reading from `pack`.
pub fn install(lua: &Lua, pack: Pack) -> Result<()> {
    let host: Table = lua.globals().get("ScriptHost")?;
    let pack2 = pack.clone();
    let load = lua.create_function(move |lua, (_, file): (Value, String)| {
        Ok(load_script(lua, &pack2, &file))
    })?;
    bind(lua, &host, "ScriptHost", "LoadScript", load)?;
    let require = lua.create_function(move |lua, name: String| require(lua, &pack, &name))?;
    lua.globals().raw_set("require", require)
}

/// PopTracker's pack-bound `require` (see the module docs).
pub(super) fn require(lua: &Lua, pack: &Pack, name: &str) -> Result<Value> {
    record_used(lua, "require");
    let loaded: Table = lua.named_registry_value("_LOADED")?;
    let cached: Value = loaded.raw_get(name)?;
    if !cached.is_nil() {
        return Ok(cached);
    }
    let base = name.replace('.', "/");
    // `Pack::resolve` rejects absolute and `..` paths, so a name can't leave the pack.
    let found = ["scripts/", ""]
        .iter()
        .flat_map(|prefix| {
            [base.clone(), format!("{base}/init")]
                .map(|part| [".LUA", ".lua"].map(|suffix| format!("{prefix}{part}{suffix}")))
        })
        .flatten()
        .find_map(|file| pack.read_text(&file).ok().map(|text| (file, text)));
    let Some((file, text)) = found else {
        return Err(mlua::Error::runtime(format!("No such module: {name}")));
    };
    let value = lua
        .load(text)
        .set_name(file)
        .set_mode(ChunkMode::Text)
        .call::<Value>(name)?;
    let value = if value.is_nil() {
        Value::Boolean(true)
    } else {
        value
    };
    loaded.raw_set(name, &value)?;
    Ok(value)
}

/// Runs pack file `file` as `ScriptHost:LoadScript` does (see the module docs).
pub fn load_script(lua: &Lua, pack: &Pack, file: &str) -> bool {
    let text = match pack.read_text(file) {
        Ok(t) => t,
        Err(e) => {
            report_error(lua, format!("LoadScript(\"{file}\"): file not found: {e}"));
            return false;
        }
    };
    let run = super::capped(lua, || {
        lua.load(text)
            .set_name(file)
            .set_mode(ChunkMode::Text)
            .call::<()>(module_name(file))
    });
    match run {
        Ok(()) => true,
        Err(e) => {
            report_error(lua, format!("Error running \"{file}\": {e}"));
            false
        }
    }
}

/// `scripts/` prefix and `.lua` suffix dropped (ASCII case-insensitive), `/` → `.`.
pub(super) fn module_name(file: &str) -> String {
    let mut m = file;
    if m.get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("scripts/"))
    {
        m = &m[8..];
    }
    if m.len() > 4
        && m.get(m.len() - 4..)
            .is_some_and(|s| s.eq_ignore_ascii_case(".lua"))
    {
        m = &m[..m.len() - 4];
    }
    m.replace('/', ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::lua::{api_usage, new_state, script_errors};
    use std::path::PathBuf;

    fn minipack_state() -> Lua {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack");
        let lua = new_state().unwrap();
        install(&lua, Pack::open(&dir).unwrap()).unwrap();
        lua
    }

    // PopTracker v0.35.4 src/luasandbox/require.h:14-19 (cache), :69-77 (nil → true).
    #[test]
    fn require_runs_once_per_name_and_caches_the_value() {
        let lua = minipack_state();
        let (same, runs, name, dotted, runs2): (bool, i64, String, String, i64) = lua
            .load(
                r#"
                local a = require("scripts/req/counted")
                local b = require("scripts/req/counted")
                local runs = REQ_RUNS
                local c = require("req.counted")
                require("req.counted")
                return a == b, runs, a.name, c.name, REQ_RUNS
                "#,
            )
            .eval()
            .unwrap();
        assert!(same);
        assert_eq!(runs, 1);
        assert_eq!(name, "scripts/req/counted");
        // The cache key is the name as given, so another spelling runs the file again.
        assert_eq!(dotted, "req.counted");
        assert_eq!(runs2, 2);
        assert!(api_usage(&lua).used.contains("require"));
    }

    #[test]
    fn require_nil_module_gives_true() {
        let lua = minipack_state();
        let (v, again, ran): (Value, Value, bool) = lua
            .load(r#"return require("req.nothing"), require("req.nothing"), NOTHING_RAN"#)
            .eval()
            .unwrap();
        assert_eq!(v, Value::Boolean(true));
        assert_eq!(again, Value::Boolean(true));
        assert!(ran);
    }

    // PopTracker v0.35.4 src/luasandbox/require.h:38-52 (search order).
    #[test]
    fn require_searches_variant_then_scripts_then_pack_root() {
        let lua = minipack_state();
        let (shadow, top): (String, String) = lua
            .load(r#"return require("req.shadow"), require("lib/top")"#)
            .eval()
            .unwrap();
        assert_eq!(shadow, "variant");
        assert_eq!(top, "top init");
    }

    #[test]
    fn require_returns_preloaded_libraries() {
        let lua = minipack_state();
        let same: bool = lua
            .load(r#"return require("string") == string"#)
            .eval()
            .unwrap();
        assert!(same);
    }

    // PopTracker v0.35.4 src/luasandbox/require.h:53-57, :79-85 (errors are raised).
    #[test]
    fn require_errors_are_lua_errors_that_load_script_logs() {
        let lua = minipack_state();
        let (missing, escape, broken): (String, String, String) = lua
            .load(
                r#"
                local function err(n) local ok, e = pcall(require, n) assert(not ok) return tostring(e) end
                return err("nope"), err("/etc/hostname"), err("broken")
                "#,
            )
            .eval()
            .unwrap();
        assert!(missing.contains("No such module: nope"), "{missing}");
        assert!(escape.contains("No such module: /etc/hostname"), "{escape}");
        assert!(broken.contains("broken on purpose"), "{broken}");
        let again: bool = lua
            .load(r#"return pcall(require, "broken")"#)
            .eval()
            .unwrap();
        assert!(!again, "a failed require is not cached");

        let ok: bool = lua
            .load(r#"return ScriptHost:LoadScript("scripts/req/uses_missing.lua")"#)
            .eval()
            .unwrap();
        assert!(!ok);
        let errors = script_errors(&lua);
        assert!(errors[0].contains("No such module: nope"), "{errors:?}");
    }

    #[test]
    fn module_names_follow_poptracker() {
        assert_eq!(
            module_name("scripts/autotracking/archipelago.lua"),
            "autotracking.archipelago"
        );
        assert_eq!(module_name("Scripts/x.LUA"), "x");
        assert_eq!(module_name("other/.lua"), "other.");
        assert_eq!(module_name(".lua"), ".lua");
    }
}
