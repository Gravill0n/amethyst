//! `ScriptHost:LoadScript`, following PopTracker 0.35.4 (`src/core/scripthost.cpp`):
//! the file is read from the pack (variant dir first, BOM stripped), loaded as text with
//! the path as chunk name and run with its module name (`scripts/a/b.lua` → `a.b`) as
//! the only argument. Returns `true` on success; a missing file, syntax or runtime
//! error is logged and gives `false`, never a Lua error, so the caller keeps running.

use mlua::chunk::ChunkMode;
use mlua::{Lua, Result, Table, Value};

use super::{bind, report_error};
use crate::pack::Pack;

/// Binds `ScriptHost:LoadScript` onto the (guarded) `ScriptHost` global, reading from `pack`.
pub fn install(lua: &Lua, pack: Pack) -> Result<()> {
    let host: Table = lua.globals().get("ScriptHost")?;
    let load = lua.create_function(move |lua, (_, file): (Value, String)| {
        Ok(load_script(lua, &pack, &file))
    })?;
    bind(lua, &host, "ScriptHost", "LoadScript", load)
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
    let run = lua
        .load(text)
        .set_name(file)
        .set_mode(ChunkMode::Text)
        .call::<()>(module_name(file));
    match run {
        Ok(()) => true,
        Err(e) => {
            report_error(lua, format!("Error running \"{file}\": {e}"));
            false
        }
    }
}

/// `scripts/` prefix and `.lua` suffix dropped (ASCII case-insensitive), `/` → `.`.
fn module_name(file: &str) -> String {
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
