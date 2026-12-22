//! Pack catalog: every pack (dir or `.zip`) at the top level of the packs folders.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::{Pack, Variant, normalize_game_name};

/// One installed pack, as listed to the user (`list_packs`, without `path`) and used for
/// auto-matching.
#[derive(Debug, Clone, Serialize)]
pub struct PackInfo {
    pub uid: String,
    pub name: String,
    pub game_name: String,
    pub version: String,
    /// `ap`-flagged variants only, in manifest order.
    pub variants: Vec<Variant>,
    #[serde(skip)]
    pub path: PathBuf,
}

/// Lists the packs directly inside each of `dirs` (dirs and `.zip` files; no recursion).
/// Unreadable packs are logged and skipped. One pack per uid: the highest `package_version`
/// (numeric dotted compare), ties to the smallest path. PopTracker v0.35.4 `Pack::Find`
/// (src/core/pack.cpp:491-525) likewise falls back to the latest version of a uid. Sorted by
/// name (case-insensitive, like `Pack::ListAvailable`, pack.cpp:479-486), then uid.
pub fn scan(dirs: &[PathBuf]) -> Vec<PackInfo> {
    let mut packs = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            eprintln!("could not read packs folder {}", dir.display());
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && !is_zip(&path) {
                continue;
            }
            match Pack::open(&path) {
                Ok(pack) => packs.push(info(pack, path)),
                Err(e) => eprintln!("skipping pack {}: {e}", path.display()),
            }
        }
    }
    packs.sort_by(|a, b| {
        a.uid
            .cmp(&b.uid)
            .then_with(|| compare_versions(&b.version, &a.version))
            .then_with(|| a.path.cmp(&b.path))
    });
    packs.dedup_by(|later, kept| later.uid == kept.uid);
    packs.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.uid.cmp(&b.uid))
    });
    packs
}

/// The first pack (in [`scan`] order) whose `game_name` is the AP game, ignoring accents/case.
pub fn for_game<'a>(packs: &'a [PackInfo], ap_game: &str) -> Option<&'a PackInfo> {
    let game = normalize_game_name(ap_game);
    packs
        .iter()
        .find(|p| normalize_game_name(&p.game_name) == game)
}

fn info(pack: Pack, path: PathBuf) -> PackInfo {
    let m = pack.manifest;
    PackInfo {
        uid: m.package_uid,
        name: m.name,
        game_name: m.game_name,
        version: m.version,
        variants: m.variants.into_iter().filter(Variant::is_ap).collect(),
        path,
    }
}

fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Compares dot-separated versions by the leading digits of each part (missing = 0), so
/// `1.10` > `1.4` and `2.0.0 Beta 7` == `2.0.0`.
fn compare_versions(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| -> Vec<u64> {
        let mut p: Vec<u64> = v
            .trim()
            .trim_start_matches(['v', 'V'])
            .split('.')
            .map(|s| {
                let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
                digits.parse().unwrap_or(0)
            })
            .collect();
        while p.last() == Some(&0) {
            p.pop();
        }
        p
    };
    parts(a).cmp(&parts(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("amethyst-catalog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest(uid: &str, version: &str, name: &str, game: &str) -> String {
        format!(
            r#"{{"package_uid":"{uid}","package_version":"{version}","name":"{name}",
                "game_name":"{game}","variants":{{"map":{{"flags":[]}},"ap":{{"flags":["ap"]}}}}}}"#
        )
    }

    fn write_zip(path: &Path, manifest: &str) {
        let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
        w.start_file("manifest.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(manifest.as_bytes()).unwrap();
        w.finish().unwrap();
    }

    #[test]
    fn same_uid_keeps_the_highest_version() {
        let dir = temp_dir("dups");
        write_zip(&dir.join("a.zip"), &manifest("ds", "1.4", "DS", "Dark"));
        write_zip(&dir.join("b.zip"), &manifest("ds", "1.10", "DS", "Dark"));
        write_zip(&dir.join("c.zip"), &manifest("ds", "1.0", "DS", "Dark"));
        let packs = scan(std::slice::from_ref(&dir));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].version, "1.10");
        assert_eq!(packs[0].path, dir.join("b.zip"));
    }

    #[test]
    fn equal_versions_keep_the_smallest_path() {
        let dir = temp_dir("tie");
        write_zip(&dir.join("p.zip"), &manifest("p", "2.2.1", "P", "G"));
        fs::create_dir(dir.join("p")).unwrap();
        fs::write(
            dir.join("p/manifest.json"),
            manifest("p", "2.2.1", "P", "G"),
        )
        .unwrap();
        let packs = scan(std::slice::from_ref(&dir));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].path, dir.join("p"));
    }

    #[test]
    fn broken_packs_and_other_files_are_skipped() {
        let dir = temp_dir("broken");
        fs::create_dir(dir.join("broken")).unwrap();
        fs::write(dir.join("broken/manifest.json"), "{ not json").unwrap();
        fs::write(dir.join("notes.txt"), "hello").unwrap();
        write_zip(&dir.join("ok.zip"), &manifest("ok", "1", "Ok", "G"));
        let packs = scan(&[dir.clone(), dir.join("missing")]);
        fs::remove_dir_all(&dir).unwrap();
        let uids: Vec<_> = packs.iter().map(|p| p.uid.as_str()).collect();
        assert_eq!(uids, ["ok"]);
        let variants: Vec<_> = packs[0].variants.iter().map(|v| v.uid.as_str()).collect();
        assert_eq!(variants, ["ap"]);
    }

    #[test]
    fn order_is_by_name_then_uid() {
        let (a, b) = (temp_dir("order-a"), temp_dir("order-b"));
        write_zip(&a.join("1.zip"), &manifest("z", "1", "beta", "G"));
        write_zip(&a.join("2.zip"), &manifest("y", "1", "Beta", "G"));
        write_zip(&b.join("3.zip"), &manifest("x", "1", "Alpha", "G"));
        let packs = scan(&[a.clone(), b.clone()]);
        fs::remove_dir_all(&a).unwrap();
        fs::remove_dir_all(&b).unwrap();
        let uids: Vec<_> = packs.iter().map(|p| p.uid.as_str()).collect();
        assert_eq!(uids, ["x", "y", "z"]);
    }

    #[test]
    fn for_game_ignores_accents_and_case() {
        let dir = temp_dir("game");
        write_zip(
            &dir.join("e.zip"),
            &manifest("ap_emerald", "2.1.1", "Em", "Pokémon Emerald"),
        );
        let packs = scan(std::slice::from_ref(&dir));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            for_game(&packs, "Pokemon Emerald").map(|p| p.uid.as_str()),
            Some("ap_emerald")
        );
        assert!(for_game(&packs, "Pokemon Ruby").is_none());
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(compare_versions("1.10", "1.4"), Ordering::Greater);
        assert_eq!(compare_versions("1.0", "1"), Ordering::Equal);
        assert_eq!(compare_versions("v2.1.1", "2.1.0"), Ordering::Greater);
        assert_eq!(compare_versions("2.0.0 Beta 7", "2.2.1"), Ordering::Less);
        assert_eq!(compare_versions("", "0.0.1"), Ordering::Less);
    }

    /// Manual check against a real packs folder: `AMETHYST_PACKS_DIR=... cargo test --lib
    /// pack::catalog::tests::print_real_catalog -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn print_real_catalog() {
        let dir = PathBuf::from(std::env::var("AMETHYST_PACKS_DIR").unwrap());
        for p in scan(&[dir]) {
            let variants: Vec<_> = p.variants.iter().map(|v| v.uid.as_str()).collect();
            println!(
                "{} | {} | {} | {} | {:?} | {}",
                p.uid,
                p.version,
                p.game_name,
                p.name,
                variants,
                p.path.display()
            );
        }
    }
}
