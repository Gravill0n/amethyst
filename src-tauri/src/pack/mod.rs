//! PopTracker pack loading: manifest, variants, file resolution.

pub mod items;
pub mod locations;
pub mod rules;

use std::fs;
use std::io::{Error, ErrorKind, Result};
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// One entry of the manifest's `variants` object.
#[derive(Debug, Clone, Deserialize)]
pub struct Variant {
    /// Key in `variants`; also the variant's directory name.
    #[serde(skip)]
    pub uid: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub flags: Vec<String>,
}

impl Variant {
    pub fn is_ap(&self) -> bool {
        self.flags.iter().any(|f| f == "ap")
    }
}

/// The parts of `manifest.json` we use. `variants` keeps manifest order.
#[derive(Debug, Clone)]
pub struct Manifest {
    pub name: String,
    pub game_name: String,
    pub package_uid: String,
    pub variants: Vec<Variant>,
}

#[derive(Deserialize)]
struct RawManifest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    game_name: String,
    package_uid: String,
    #[serde(default)]
    variants: serde_json::Map<String, serde_json::Value>, // ordered (preserve_order)
}

/// An extracted pack directory with a selected variant.
#[derive(Debug, Clone)]
pub struct Pack {
    /// Canonical pack directory; every resolved file must stay under it.
    pub root: PathBuf,
    pub manifest: Manifest,
    /// Selected variant uid.
    pub variant: String,
}

impl Pack {
    /// Opens `dir` (holding `manifest.json`, or a single subdir that does) and
    /// selects the first `ap`-flagged variant. Variants whose uid is not a single plain
    /// directory name are dropped (the uid is joined onto paths; trust boundary).
    pub fn open(dir: &Path) -> Result<Pack> {
        let root = find_root(dir)?.canonicalize()?;
        let text = read_bom_stripped(&root.join("manifest.json"))?;
        let raw: RawManifest = serde_json::from_value(parse_jsonc(&text)?)?;
        let mut variants = Vec::new();
        for (uid, v) in raw.variants {
            let mut parts = Path::new(&uid).components();
            if !matches!(
                (parts.next(), parts.next()),
                (Some(Component::Normal(_)), None)
            ) {
                eprintln!("ignoring pack variant {uid:?}: not a plain directory name");
                continue;
            }
            let mut v: Variant = serde_json::from_value(v)?;
            v.uid = uid;
            variants.push(v);
        }
        let variant = variants
            .iter()
            .find(|v| v.is_ap())
            .map(|v| v.uid.clone())
            .ok_or_else(|| invalid("pack has no ap-flagged variant"))?;
        Ok(Pack {
            root,
            manifest: Manifest {
                name: raw.name,
                game_name: raw.game_name,
                package_uid: raw.package_uid,
                variants,
            },
            variant,
        })
    }

    /// Selects the variant `uid` instead of the default.
    pub fn with_variant(mut self, uid: &str) -> Result<Pack> {
        if !self.manifest.variants.iter().any(|v| v.uid == uid) {
            return Err(invalid(&format!("unknown variant {uid}")));
        }
        self.variant = uid.to_owned();
        Ok(self)
    }

    /// Resolves a pack-relative path: `<root>/<variant>/<rel>` first, then `<root>/<rel>`.
    /// Rejects absolute paths, `..` and files (via symlinks) outside the pack (trust boundary).
    pub fn resolve(&self, rel: &str) -> Result<PathBuf> {
        let rel = Path::new(rel);
        let escapes = || invalid(&format!("path escapes pack: {}", rel.display()));
        if !rel
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(escapes());
        }
        let shadow = self.root.join(&self.variant).join(rel);
        let path = if shadow.is_file() {
            shadow
        } else {
            self.root.join(rel)
        }
        .canonicalize()?;
        if !path.starts_with(&self.root) {
            return Err(escapes());
        }
        Ok(path)
    }

    /// Reads a pack text file (JSON, Lua, ...) with the UTF-8 BOM stripped.
    pub fn read_text(&self, rel: &str) -> Result<String> {
        read_bom_stripped(&self.resolve(rel)?)
    }

    /// Reads a pack JSON file: BOM stripped, JSONC accepted (see [`parse_jsonc`]).
    pub fn read_json(&self, rel: &str) -> Result<serde_json::Value> {
        parse_jsonc(&self.read_text(rel)?)
    }

    /// Whether the AP slot `game` is this pack's `game_name` (accent/case-insensitive).
    pub fn matches_game(&self, ap_game: &str) -> bool {
        normalize_game_name(ap_game) == normalize_game_name(&self.manifest.game_name)
    }
}

/// NFD, drop combining marks, lowercase: `Pokémon Emerald` → `pokemon emerald`.
pub fn normalize_game_name(name: &str) -> String {
    name.nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
}

fn find_root(dir: &Path) -> Result<PathBuf> {
    if dir.join("manifest.json").is_file() {
        return Ok(dir.to_path_buf());
    }
    let mut subdirs = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            subdirs.push(path);
        }
    }
    match subdirs.as_slice() {
        [only] if only.join("manifest.json").is_file() => Ok(only.clone()),
        _ => Err(Error::new(
            ErrorKind::NotFound,
            format!("no manifest.json in {}", dir.display()),
        )),
    }
}

fn read_bom_stripped(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path)?;
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// Parses JSON the way PopTracker reads pack files: `//` and `/* */` comments outside
/// strings, and trailing commas before `]`/`}`, are accepted.
pub fn parse_jsonc(text: &str) -> Result<serde_json::Value> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => while chars.next_if(|&c| c != '\n').is_some() {},
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                loop {
                    match chars.next() {
                        Some('/') if prev == '*' => break,
                        Some(c) => prev = c,
                        None => return Err(invalid("unterminated /* comment")),
                    }
                }
                out.push(' ');
            }
            ']' | '}' => {
                let kept = out.trim_end();
                if kept.ends_with(',') {
                    out.truncate(kept.len() - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    Ok(serde_json::from_str(&out)?)
}

fn invalid(msg: &str) -> Error {
    Error::new(ErrorKind::InvalidData, msg.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn minipack() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack")
    }

    #[test]
    fn opens_manifest_with_bom() {
        let pack = Pack::open(&minipack()).unwrap();
        assert_eq!(pack.manifest.package_uid, "minipack");
        assert_eq!(pack.manifest.game_name, "Pokémon Minipack");
    }

    #[test]
    fn variants_keep_manifest_order() {
        let pack = Pack::open(&minipack()).unwrap();
        let uids: Vec<_> = pack
            .manifest
            .variants
            .iter()
            .map(|v| v.uid.as_str())
            .collect();
        assert_eq!(uids, ["items_only", "standard", "alt"]);
        assert_eq!(pack.manifest.variants[1].display_name, "Map Tracker");
    }

    #[test]
    fn default_variant_is_first_ap_flagged() {
        let pack = Pack::open(&minipack()).unwrap();
        assert_eq!(pack.variant, "standard");
    }

    #[test]
    fn variant_can_be_overridden_by_uid() {
        let pack = Pack::open(&minipack())
            .unwrap()
            .with_variant("alt")
            .unwrap();
        assert_eq!(pack.variant, "alt");
        assert!(
            Pack::open(&minipack())
                .unwrap()
                .with_variant("nope")
                .is_err()
        );
    }

    #[test]
    fn variant_dir_shadows_root_and_bom_is_stripped() {
        let pack = Pack::open(&minipack()).unwrap();
        let init = pack.read_text("scripts/init.lua").unwrap();
        assert!(init.starts_with("-- Minipack init"), "BOM stripped");
        assert!(init.ends_with("return \"variant\"\n"));
        assert!(
            pack.read_text("scripts/logic.lua")
                .unwrap()
                .starts_with("-- root only")
        );
    }

    #[test]
    fn other_variant_falls_back_to_root() {
        let pack = Pack::open(&minipack())
            .unwrap()
            .with_variant("alt")
            .unwrap();
        assert_eq!(
            pack.read_text("scripts/init.lua").unwrap(),
            "return \"root\"\n"
        );
    }

    #[test]
    fn rejects_paths_escaping_the_pack() {
        let pack = Pack::open(&minipack()).unwrap();
        assert!(pack.read_text("../minipack/manifest.json").is_err());
        assert!(pack.read_text("scripts/../../x").is_err());
        assert!(pack.read_text("/etc/passwd").is_err());
    }

    #[test]
    fn opens_dir_with_single_subdir() {
        let outer = std::env::temp_dir().join(format!("amethyst-pack-{}", std::process::id()));
        let inner = outer.join("Some-Pack-v1");
        fs::create_dir_all(&inner).unwrap();
        fs::copy(
            minipack().join("manifest.json"),
            inner.join("manifest.json"),
        )
        .unwrap();
        let pack = Pack::open(&outer);
        fs::remove_dir_all(&outer).unwrap();
        assert_eq!(pack.unwrap().manifest.package_uid, "minipack");
    }

    /// A temp pack with the given manifest `variants` JSON; removed by the caller.
    fn temp_pack(name: &str, variants: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amethyst-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("manifest.json"),
            format!(r#"{{"package_uid":"p","variants":{variants}}}"#),
        )
        .unwrap();
        dir
    }

    #[test]
    fn variant_uids_that_are_not_one_plain_dir_name_are_dropped() {
        let dir = temp_pack(
            "badvariants",
            r#"{"/etc":{"flags":["ap"]},"../x":{"flags":["ap"]},"a/b":{"flags":["ap"]},
                ".":{"flags":["ap"]},"":{"flags":["ap"]},"ok":{"flags":["ap"]}}"#,
        );
        let pack = Pack::open(&dir);
        fs::remove_dir_all(&dir).unwrap();
        let pack = pack.unwrap();
        let uids: Vec<_> = pack
            .manifest
            .variants
            .iter()
            .map(|v| v.uid.as_str())
            .collect();
        assert_eq!(uids, ["ok"]);
        assert_eq!(pack.variant, "ok");
        for bad in ["/etc", "../x", "a/b"] {
            assert!(pack.clone().with_variant(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn pack_with_only_bad_ap_variants_has_no_default() {
        let dir = temp_pack("onlybad", r#"{"/etc":{"flags":["ap"]}}"#);
        let pack = Pack::open(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert!(pack.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_pointing_outside_the_pack_are_not_readable() {
        let dir = temp_pack("symlink", r#"{"v":{"flags":["ap"]}}"#);
        let outside = dir.with_extension("outside");
        fs::write(&outside, "secret").unwrap();
        fs::create_dir_all(dir.join("v")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("leak.lua")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("v/shadow.lua")).unwrap();
        std::os::unix::fs::symlink("/etc", dir.join("etc")).unwrap();
        fs::write(dir.join("inside.lua"), "ok").unwrap();
        std::os::unix::fs::symlink(dir.join("inside.lua"), dir.join("alias.lua")).unwrap();
        let pack = Pack::open(&dir).unwrap();
        let results = [
            pack.read_text("leak.lua"),
            pack.read_text("shadow.lua"),
            pack.read_text("etc/passwd"),
            pack.read_text("alias.lua"),
        ];
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_file(&outside).unwrap();
        let [leak, shadow, etc, alias] = results;
        assert!(leak.is_err());
        assert!(shadow.is_err());
        assert!(etc.is_err());
        assert_eq!(alias.unwrap(), "ok", "in-pack symlinks still work");
    }

    #[test]
    fn read_json_strips_bom_comments_and_trailing_commas() {
        let pack = Pack::open(&minipack()).unwrap();
        let json = pack.read_json("locations/commented.jsonc").unwrap();
        let crate_ = &json[0]["sections"][0];
        assert_eq!(json[0]["name"], "Docks");
        assert_eq!(crate_["chest_unopened_img"], "images//crate.png /* kept */");
        assert_eq!(crate_["item_count"], 2);
    }

    #[test]
    fn manifest_may_have_comments() {
        let dir = temp_pack("jsonc", "/* c */ {\"v\": {\"flags\": [\"ap\"], // x\n}}");
        let pack = Pack::open(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(pack.unwrap().variant, "v");
    }

    // PopTracker 0.35.4 reads pack JSON with `parse_jsonc`: nlohmann `json::parse(s, nullptr,
    // true, true)` (ignore_comments), retried after blanking the last ',' before each
    // "unexpected token" error, so trailing commas load. Unrecoverable errors fail the load.
    // https://github.com/black-sliver/PopTracker/blob/v0.35.4/src/core/jsonutil.h#L34-L61
    #[test]
    fn jsonc_keeps_strings_and_accepts_trailing_commas() {
        let v = parse_jsonc(r#"{"a\"//": "/*x*/", "b": [1, 2, /* c */ ], "c": ",]", }"#).unwrap();
        assert_eq!(v["a\"//"], "/*x*/");
        assert_eq!(v["b"], serde_json::json!([1, 2]));
        assert_eq!(v["c"], ",]");
    }

    #[test]
    fn jsonc_rejects_unterminated_block_comment_and_bad_json() {
        assert!(parse_jsonc("[1] /* open").is_err());
        assert!(parse_jsonc("[1, 2").is_err());
        assert!(parse_jsonc("[1] / 2").is_err());
    }

    #[test]
    fn normalizes_game_names() {
        assert_eq!(normalize_game_name("Pokémon Emerald"), "pokemon emerald");
    }

    #[test]
    fn matches_game_ignoring_accents_and_case() {
        let pack = Pack::open(&minipack()).unwrap();
        assert!(pack.matches_game("Pokemon Minipack"));
        assert!(pack.matches_game("POKÉMON MINIPACK"));
        assert!(!pack.matches_game("Pokemon Emerald"));
    }
}
