//! PopTracker pack loading: manifest, variants, file resolution.

pub mod catalog;
pub mod items;
pub mod locations;
pub mod rules;
mod source;

use std::fs;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use source::{MAX_ENTRY_BYTES, Source, ZipPack, zip_key};

/// One entry of the manifest's `variants` object. Serialised (`list_packs`) as `{uid, display_name}`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Variant {
    /// Key in `variants`; also the variant's directory name.
    #[serde(skip_deserializing)]
    pub uid: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default, skip_serializing)]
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
    /// `package_version`, empty when absent.
    pub version: String,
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
    package_version: String,
    #[serde(default)]
    variants: serde_json::Map<String, serde_json::Value>, // ordered (preserve_order)
}

/// Image scaling flags from `settings.json` (see [`Pack::smooth`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Smooth {
    pub items: bool,
    pub maps: bool,
}

/// A pack (extracted directory or `.zip`) with a selected variant.
#[derive(Debug, Clone)]
pub struct Pack {
    source: Source,
    pub manifest: Manifest,
    /// Selected variant uid.
    pub variant: String,
}

impl Pack {
    /// Opens `path`: a directory (holding `manifest.json`, or a single subdir that does) or a
    /// `.zip` file (see [`ZipPack::open`]), and selects the first `ap`-flagged variant. Variants
    /// whose uid is not a single plain directory name are dropped (the uid is joined onto
    /// paths; trust boundary).
    pub fn open(path: &Path) -> Result<Pack> {
        let (source, text) = if path.is_file() {
            let zip = ZipPack::open(path)?;
            let text = text_of(zip.read("manifest.json", MAX_ENTRY_BYTES)?)?;
            (Source::Zip(Arc::new(zip)), text)
        } else {
            let root = find_root(path)?.canonicalize()?;
            let text = text_of(read_capped(&root.join("manifest.json"))?)?;
            (Source::Dir(root), text)
        };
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
            source,
            manifest: Manifest {
                name: raw.name,
                game_name: raw.game_name,
                package_uid: raw.package_uid,
                version: raw.package_version,
                variants,
            },
            variant,
        })
    }

    /// Whether the selected variant has the `ap` flag.
    pub fn is_ap(&self) -> bool {
        self.manifest
            .variants
            .iter()
            .any(|v| v.uid == self.variant && v.is_ap())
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
    fn resolve(&self, root: &Path, rel: &str) -> Result<PathBuf> {
        let rel = Path::new(rel);
        let escapes = || invalid(&format!("path escapes pack: {}", rel.display()));
        if !rel
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(escapes());
        }
        let shadow = root.join(&self.variant).join(rel);
        let path = if shadow.is_file() {
            shadow
        } else {
            root.join(rel)
        }
        .canonicalize()?;
        if !path.starts_with(root) {
            return Err(escapes());
        }
        Ok(path)
    }

    /// Reads a pack file, from the variant dir first (PopTracker `Pack::ReadFile`,
    /// `pack.cpp:220-250`), capped at [`MAX_ENTRY_BYTES`]. One leading `/` is dropped, as
    /// PopTracker's `sanitizePath` does (packs write `/images/x.png`). Zip lookups ignore ASCII
    /// case like PopTracker's; directory lookups follow the filesystem.
    pub fn read_bytes(&self, rel: &str) -> Result<Vec<u8>> {
        let rel = rel.strip_prefix('/').unwrap_or(rel);
        match &self.source {
            Source::Dir(root) => read_capped(&self.resolve(root, rel)?),
            Source::Zip(zip) => {
                let key = zip_key(rel)?;
                let shadow = format!("{}/{key}", self.variant);
                let key = if zip.has(&shadow) { shadow } else { key };
                zip.read(&key, MAX_ENTRY_BYTES)
            }
        }
    }

    /// Reads a pack text file (JSON, Lua, ...) with the UTF-8 BOM stripped (see [`Self::read_bytes`]).
    pub fn read_text(&self, rel: &str) -> Result<String> {
        text_of(self.read_bytes(rel)?)
    }

    /// Reads a pack JSON file: BOM stripped, JSONC accepted (see [`parse_jsonc`]).
    pub fn read_json(&self, rel: &str) -> Result<serde_json::Value> {
        parse_jsonc(&self.read_text(rel)?)
    }

    /// `settings.json` `smooth_scaling` / `smooth_map_scaling`, with PopTracker 0.35.4's
    /// defaults (`trackerview.cpp:287-296`, `trackerview.h:77-78`): items pixelated, maps smooth.
    pub fn smooth(&self) -> Smooth {
        let settings = self.read_json("settings.json").unwrap_or_default();
        let flag = |key: &str, dflt| settings.get(key).and_then(|v| v.as_bool()).unwrap_or(dflt);
        Smooth {
            items: flag("smooth_scaling", false),
            maps: flag("smooth_map_scaling", true),
        }
    }

    /// `settings.json` `disabled_image_filter`, what `@disabled` in image mods means: a
    /// comma-separated filter list, `grey` when absent or not a string (`pack.cpp:333-334`).
    pub fn disabled_filter(&self) -> String {
        let settings = self.read_json("settings.json").unwrap_or_default();
        (settings
            .get("disabled_image_filter")
            .and_then(|v| v.as_str()))
        .unwrap_or("grey")
        .to_owned()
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

/// Reads `path`, refusing files over [`MAX_ENTRY_BYTES`].
fn read_capped(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return Err(invalid(&format!("{}: too big", path.display())));
    }
    Ok(bytes)
}

/// UTF-8 text with the BOM stripped.
fn text_of(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes)
        .map(strip_bom)
        .map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

fn strip_bom(text: String) -> String {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    }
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
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    fn minipack() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minipack")
    }

    #[test]
    fn smooth_reads_settings_with_poptracker_defaults() {
        let pack = Pack::open(&minipack()).unwrap();
        assert_eq!(
            pack.smooth(),
            Smooth {
                items: true,
                maps: true
            }
        );
        let bare = crate::engine::temp_pack("smooth", "");
        assert_eq!(
            bare.smooth(),
            Smooth {
                items: false,
                maps: true
            }
        );
    }

    #[test]
    fn disabled_filter_reads_settings_with_poptracker_default() {
        let bare = crate::engine::temp_pack("disabled-filter", "");
        assert_eq!(bare.disabled_filter(), "grey");
        let dir = std::env::temp_dir().join(format!(
            "amethyst-temp-pack-disabled-filter-{}",
            std::process::id()
        ));
        std::fs::write(
            dir.join("settings.json"),
            r#"{ "disabled_image_filter": "greyscale, dim" }"#,
        )
        .unwrap();
        assert_eq!(bare.disabled_filter(), "greyscale, dim");
        std::fs::write(
            dir.join("settings.json"),
            r#"{ "disabled_image_filter": 1 }"#,
        )
        .unwrap();
        assert_eq!(bare.disabled_filter(), "grey");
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

    /// Zips `files` (name, contents) with deflate into a temp `.zip`; removed by the caller.
    pub(crate) fn temp_zip(name: &str, files: &[(String, Vec<u8>)]) -> PathBuf {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        let path =
            std::env::temp_dir().join(format!("amethyst-pack-{name}-{}.zip", std::process::id()));
        let mut w = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in files {
            w.start_file(name.as_str(), opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
        path
    }

    /// Every minipack file as (`<top>/<relative path>`, contents), plus the top dir entry.
    pub(crate) fn minipack_entries(top: &str) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = format!("{rel}/{}", path.file_name().unwrap().to_str().unwrap());
                if path.is_dir() {
                    walk(&path, &name, out);
                } else {
                    out.push((name, fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&minipack(), top, &mut out);
        out
    }

    #[test]
    fn zip_pack_reads_like_the_dir() {
        let zip = temp_zip("minipack", &minipack_entries("Minipack-v1"));
        let pack = Pack::open(&zip);
        fs::remove_file(&zip).unwrap();
        let (pack, dir) = (pack.unwrap(), Pack::open(&minipack()).unwrap());
        assert_eq!(pack.manifest.package_uid, "minipack");
        assert_eq!(pack.variant, "standard");
        for rel in [
            "scripts/init.lua",
            "scripts/logic.lua",
            "./items/items.json",
        ] {
            assert_eq!(
                pack.read_text(rel).unwrap(),
                dir.read_text(rel).unwrap(),
                "{rel}"
            );
        }
        let alt = pack.clone().with_variant("alt").unwrap();
        assert_eq!(
            alt.read_text("scripts/init.lua").unwrap(),
            "return \"root\"\n"
        );
        assert!(
            pack.read_text("scripts").is_err(),
            "directories are not files"
        );
        assert!(pack.read_text("scripts/nope.lua").is_err());

        let (from_zip, from_dir) = (
            crate::engine::PackEngine::load(pack).unwrap(),
            crate::engine::PackEngine::load(dir).unwrap(),
        );
        let init: String = from_zip.lua().load("return INIT_MODULE").eval().unwrap();
        assert_eq!(init, "init");
        assert_eq!(from_zip.watch_count(), from_dir.watch_count());
    }

    #[test]
    fn zip_pack_without_top_dir_opens() {
        let zip = temp_zip(
            "flat",
            &minipack_entries("x")
                .into_iter()
                .map(|(n, d)| (n[2..].to_owned(), d))
                .collect::<Vec<_>>(),
        );
        let pack = Pack::open(&zip);
        fs::remove_file(&zip).unwrap();
        assert_eq!(
            pack.unwrap().read_text("scripts/logic.lua").unwrap(),
            Pack::open(&minipack())
                .unwrap()
                .read_text("scripts/logic.lua")
                .unwrap()
        );
    }

    // PopTracker v0.35.4 src/core/zip.cpp `Zip::readFile`: `mz_zip_reader_locate_file_v2(..,
    // flags 0)` compares names ASCII-case-insensitively, and `\` is read as `/` in
    // single-style archives. So `require` finding `x.LUA` before `x.lua` hits the same entry.
    #[test]
    fn zip_lookup_ignores_case_and_backslashes() {
        let zip = temp_zip(
            "case",
            &[
                (
                    "P/manifest.json".into(),
                    br#"{"package_uid":"p","variants":{"V":{"flags":["ap"]}}}"#.to_vec(),
                ),
                ("P\\Scripts\\Init.lua".into(), b"root".to_vec()),
                ("P/v/scripts/INIT.LUA".into(), b"variant".to_vec()),
            ],
        );
        let pack = Pack::open(&zip);
        fs::remove_file(&zip).unwrap();
        let pack = pack.unwrap();
        assert_eq!(pack.read_text("scripts/init.LUA").unwrap(), "variant");
        assert_eq!(pack.read_text("SCRIPTS\\init.lua").unwrap(), "variant");
        let pack = Pack {
            variant: "other".into(),
            ..pack
        };
        assert_eq!(pack.read_text("scripts/init.lua").unwrap(), "root");
    }

    #[test]
    fn zip_pack_refuses_paths_escaping_the_pack() {
        let zip = temp_zip(
            "escape",
            &[
                (
                    "manifest.json".into(),
                    br#"{"package_uid":"p","variants":{"v":{"flags":["ap"]}}}"#.to_vec(),
                ),
                ("../evil.lua".into(), b"evil".to_vec()),
                ("/abs.lua".into(), b"evil".to_vec()),
            ],
        );
        let pack = Pack::open(&zip);
        fs::remove_file(&zip).unwrap();
        let pack = pack.unwrap();
        for rel in [
            "../evil.lua",
            "..\\evil.lua",
            "/abs.lua",
            "v/../../evil.lua",
            "",
            ".",
        ] {
            assert!(pack.read_text(rel).is_err(), "{rel:?}");
        }
    }

    #[test]
    fn read_bytes_drops_one_leading_slash_in_dirs_and_zips() {
        let png = vec![0x89, b'P', b'N', b'G', 0, 0xff];
        let dir = temp_pack("bytes", r#"{"v":{"flags":["ap"]}}"#);
        fs::create_dir_all(dir.join("images")).unwrap();
        fs::write(dir.join("images/x.png"), &png).unwrap();
        let zip = temp_zip(
            "bytes",
            &[
                (
                    "manifest.json".into(),
                    br#"{"package_uid":"p","variants":{"v":{"flags":["ap"]}}}"#.to_vec(),
                ),
                ("images/x.png".into(), png.clone()),
            ],
        );
        let reads = |path: &Path| {
            let pack = Pack::open(path).unwrap();
            let bad = ["//images/x.png", "/../images/x.png", "/", "\\x.png"];
            (
                pack.read_bytes("images/x.png").unwrap(),
                pack.read_bytes("/images/x.png").unwrap(),
                bad.map(|rel| pack.read_bytes(rel).is_err()),
            )
        };
        let (from_dir, from_zip) = (reads(&dir), reads(&zip));
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_file(&zip).unwrap();
        for reads in [from_dir, from_zip] {
            assert_eq!(reads, (png.clone(), png.clone(), [true; 4]));
        }
    }

    #[test]
    fn dir_files_over_the_size_limit_are_refused() {
        let dir = temp_pack("dir-cap", r#"{"v":{"flags":["ap"]}}"#);
        let big = fs::File::create(dir.join("big.png")).unwrap();
        big.set_len(MAX_ENTRY_BYTES + 1).unwrap(); // sparse
        drop(big);
        let read = Pack::open(&dir).unwrap().read_bytes("big.png");
        fs::remove_dir_all(&dir).unwrap();
        assert!(read.is_err());
    }

    #[test]
    fn zip_entries_over_the_size_limit_are_refused() {
        let zip = temp_zip("bomb", &[("big.txt".into(), vec![b'a'; 4096])]);
        let pack = source::ZipPack::open(&zip);
        fs::remove_file(&zip).unwrap();
        let pack = pack.unwrap();
        assert_eq!(pack.read("big.txt", 4096).unwrap().len(), 4096);
        assert!(pack.read("big.txt", 4095).is_err());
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
