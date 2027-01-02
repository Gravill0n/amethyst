//! Data package cache: one file per game and checksum, `<dir>/<game>-<checksum>.json`, holding that
//! game's package as the server sent it (a 0.6.8 server sends exactly `item_name_to_id`,
//! `location_name_to_id` and `checksum`: MultiServer `reduced_games_package`).
//!
//! Name lookup mirrors apclientpp `get_item_name`/`get_location_name`: the given game, then
//! "Archipelago", else "Unknown".

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use super::protocol::GameData;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Names {
    items: HashMap<i64, String>,
    locations: HashMap<i64, String>,
}

/// One game's names with the "Archipelago" fallback, cheap to clone and send across threads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameNames {
    game: Option<Arc<Names>>,
    archipelago: Option<Arc<Names>>,
}

impl GameNames {
    pub fn item_name(&self, id: i64) -> String {
        self.lookup(|n| n.items.get(&id))
    }

    pub fn location_name(&self, id: i64) -> String {
        self.lookup(|n| n.locations.get(&id))
    }

    /// The game's own item names (no "Archipelago" fallback), sorted and deduped.
    pub fn item_names(&self) -> Vec<String> {
        self.own(|n| &n.items)
    }

    /// The game's own location names (no "Archipelago" fallback), sorted and deduped.
    pub fn location_names(&self) -> Vec<String> {
        self.own(|n| &n.locations)
    }

    fn own(&self, f: impl Fn(&Names) -> &HashMap<i64, String>) -> Vec<String> {
        let mut v: Vec<String> = self
            .game
            .as_deref()
            .map(|n| f(n).values().cloned().collect())
            .unwrap_or_default();
        v.sort();
        v.dedup();
        v
    }

    fn lookup<'a>(&'a self, f: impl Fn(&'a Names) -> Option<&'a String>) -> String {
        [&self.game, &self.archipelago]
            .into_iter()
            .find_map(|n| n.as_deref().and_then(&f))
            .cloned()
            .unwrap_or_else(|| "Unknown".into())
    }
}

/// The names in use, by cache file: every slot of a room needs those of all its games, so they share
/// them.
static SHARED: LazyLock<Mutex<HashMap<PathBuf, Weak<Names>>>> = LazyLock::new(Mutex::default);

#[derive(Debug)]
pub struct DataPackageCache {
    dir: PathBuf,
    /// Each game's checksum and names.
    games: HashMap<String, (String, Arc<Names>)>,
}

impl DataPackageCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        DataPackageCache {
            dir: dir.into(),
            games: HashMap::new(),
        }
    }

    /// Loads `game` from the cache file for `checksum`. True when the file exists, parses, and its
    /// own checksum matches (apclientpp compares the stored checksum too), or when `game` is
    /// already in memory under `checksum`.
    pub fn load(&mut self, game: &str, checksum: &str) -> bool {
        if self.games.get(game).is_some_and(|(sum, _)| sum == checksum) {
            return true;
        }
        let Some(path) = cache_path(&self.dir, game, checksum) else {
            return false;
        };
        // Held while the file is read: the room's slots connect together, and only one has to.
        let mut shared = SHARED.lock().unwrap();
        if let Some(names) = shared.get(&path).and_then(Weak::upgrade) {
            self.games.insert(game.into(), (checksum.into(), names));
            return true;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            return false;
        };
        match serde_json::from_str::<GameData>(&text) {
            Ok(data) if data.checksum == checksum => {
                let names = self.insert(game, &data);
                shared.retain(|_, n| n.strong_count() > 0);
                shared.insert(path, Arc::downgrade(&names));
                true
            }
            Ok(_) => false,
            Err(e) => {
                eprintln!("ignoring bad data package cache {}: {e}", path.display());
                false
            }
        }
    }

    /// Uses `data` for `game` and writes it to the cache through a temp file and a rename, so a
    /// concurrent reader never sees half a file. A write failure is logged: the cache only saves a
    /// download next time.
    pub fn store(&mut self, game: &str, data: &GameData) {
        let names = self.insert(game, data);
        let Some(path) = cache_path(&self.dir, game, &data.checksum) else {
            eprintln!("not caching data package for {game:?}: unusable checksum");
            return;
        };
        let mut shared = SHARED.lock().unwrap();
        match shared.get(&path).and_then(Weak::upgrade) {
            // Another slot downloaded it too.
            Some(same) if same == names => {
                self.games
                    .insert(game.into(), (data.checksum.clone(), same));
            }
            _ => {
                shared.insert(path.clone(), Arc::downgrade(&names));
            }
        }
        drop(shared);
        let text = serde_json::to_string(data).expect("GameData always serialises");
        if let Err(e) = crate::write_atomic(&path, text.as_bytes()) {
            eprintln!("could not cache data package {}: {e}", path.display());
        }
    }

    /// The package in use for `game`, made again from its names.
    pub fn get(&self, game: &str) -> Option<GameData> {
        let (checksum, names) = self.games.get(game)?;
        let flip = |m: &HashMap<i64, String>| m.iter().map(|(id, n)| (n.clone(), *id)).collect();
        Some(GameData {
            item_name_to_id: flip(&names.items),
            location_name_to_id: flip(&names.locations),
            checksum: checksum.clone(),
        })
    }

    pub fn item_name(&self, game: &str, id: i64) -> String {
        self.names(game).item_name(id)
    }

    pub fn location_name(&self, game: &str, id: i64) -> String {
        self.names(game).location_name(id)
    }

    /// `game`'s names as known now (a later `store` doesn't change them).
    pub fn names(&self, game: &str) -> GameNames {
        let names = |game: &str| self.games.get(game).map(|(_, names)| names.clone());
        GameNames {
            game: names(game),
            archipelago: names("Archipelago"),
        }
    }

    /// Uses `data` for `game` without touching the cache directory.
    pub fn insert(&mut self, game: &str, data: &GameData) -> Arc<Names> {
        let flip = |m: &std::collections::BTreeMap<String, i64>| {
            m.iter().map(|(name, id)| (*id, name.clone())).collect()
        };
        let names = Arc::new(Names {
            items: flip(&data.item_name_to_id),
            locations: flip(&data.location_name_to_id),
        });
        (self.games).insert(game.to_owned(), (data.checksum.clone(), names.clone()));
        names
    }
}

/// `None` when the server-supplied checksum is not plain hex. The game name may hold any
/// character, so everything outside `[A-Za-z0-9 _-]` becomes `_`.
fn cache_path(dir: &Path, game: &str, checksum: &str) -> Option<PathBuf> {
    let hex = !checksum.is_empty()
        && checksum.len() <= 128
        && checksum.bytes().all(|b| b.is_ascii_hexdigit());
    if !hex {
        return None;
    }
    let game: String = game
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " _-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(dir.join(format!("{game}-{checksum}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amethyst-dp-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn game(checksum: &str) -> GameData {
        GameData {
            item_name_to_id: BTreeMap::from([("Potion".into(), 13)]),
            location_name_to_id: BTreeMap::from([("Route 101 - Item".into(), 3860000)]),
            checksum: checksum.into(),
        }
    }

    #[test]
    fn store_then_load_in_fresh_cache() {
        let dir = temp_dir("roundtrip");
        DataPackageCache::new(&dir).store("Pokemon Emerald", &game("abc123"));
        assert!(dir.join("Pokemon Emerald-abc123.json").is_file());

        let mut cache = DataPackageCache::new(&dir);
        assert!(!cache.load("Pokemon Emerald", "def456"));
        assert!(cache.load("Pokemon Emerald", "abc123"));
        assert_eq!(cache.item_name("Pokemon Emerald", 13), "Potion");
        assert_eq!(
            cache.location_name("Pokemon Emerald", 3860000),
            "Route 101 - Item"
        );
    }

    #[test]
    fn caches_of_one_folder_share_the_names_while_in_use() {
        let dir = temp_dir("shared");
        let [mut a, mut b, mut c] = [(); 3].map(|()| DataPackageCache::new(&dir));
        let names = |cache: &DataPackageCache| Arc::as_ptr(&cache.games["G"].1);
        a.store("G", &game("abc123"));
        b.store("G", &game("abc123"));
        assert!(c.load("G", "abc123"));
        assert_eq!((names(&a), names(&a)), (names(&b), names(&c)));
        drop((a, b, c));
        let path = dir.join("G-abc123.json");
        assert!(SHARED.lock().unwrap()[&path].upgrade().is_none());
    }

    #[test]
    fn store_overwrites_and_leaves_no_temp_file() {
        let dir = temp_dir("atomic");
        let mut cache = DataPackageCache::new(&dir);
        cache.store("G", &game("abc123"));
        let mut newer = game("abc123");
        newer.item_name_to_id.insert("Badge".into(), 20);
        cache.store("G", &newer);

        let files: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(files, vec!["G-abc123.json"]);
        let mut fresh = DataPackageCache::new(&dir);
        assert!(fresh.load("G", "abc123"));
        assert_eq!(fresh.item_name("G", 20), "Badge");
    }

    #[test]
    fn lookup_falls_back_to_archipelago_then_unknown() {
        let mut cache = DataPackageCache::new(temp_dir("fallback"));
        cache.store(
            "Archipelago",
            &GameData {
                item_name_to_id: BTreeMap::from([("Nothing".into(), -1)]),
                location_name_to_id: BTreeMap::from([("Cheat Console".into(), -1)]),
                checksum: "aa".into(),
            },
        );
        assert_eq!(cache.item_name("Pokemon Emerald", -1), "Nothing");
        assert_eq!(cache.location_name("Other", -1), "Cheat Console");
        assert_eq!(cache.item_name("Pokemon Emerald", 99), "Unknown");
    }

    #[test]
    fn own_names_are_sorted_without_the_archipelago_fallback() {
        let mut cache = DataPackageCache::new(temp_dir("own"));
        cache.insert(
            "Archipelago",
            &GameData {
                item_name_to_id: BTreeMap::from([("Nothing".into(), -1)]),
                location_name_to_id: BTreeMap::from([("Cheat Console".into(), -1)]),
                checksum: "aa".into(),
            },
        );
        let mut g = game("ab");
        g.item_name_to_id.insert("Badge".into(), 20);
        g.location_name_to_id.insert("Cave".into(), 4);
        cache.insert("G", &g);
        let names = cache.names("G");
        assert_eq!(names.item_names(), ["Badge", "Potion"]);
        assert_eq!(names.location_names(), ["Cave", "Route 101 - Item"]);
        assert!(cache.names("Unloaded").item_names().is_empty());
    }

    #[test]
    fn file_with_other_checksum_inside_is_a_miss() {
        let dir = temp_dir("mismatch");
        fs::create_dir_all(&dir).unwrap();
        let text = serde_json::to_string(&game("abc123")).unwrap();
        fs::write(dir.join("G-ffff.json"), text).unwrap();
        assert!(!DataPackageCache::new(&dir).load("G", "ffff"));
    }

    #[test]
    fn hostile_names_and_checksums_stay_inside_dir() {
        let dir = Path::new("/cache");
        assert_eq!(
            cache_path(dir, "../../etc/passwd", "ab12"),
            Some(dir.join("______etc_passwd-ab12.json"))
        );
        assert_eq!(
            cache_path(dir, "Pokémon\\x", "AB"),
            Some(dir.join("Pok_mon_x-AB.json"))
        );
        assert_eq!(cache_path(dir, "G", "../x"), None);
        assert_eq!(cache_path(dir, "G", ""), None);
        assert_eq!(cache_path(dir, "G", &"a".repeat(129)), None);
    }

    #[test]
    fn bad_checksum_still_usable_in_memory() {
        let dir = temp_dir("badsum");
        let mut cache = DataPackageCache::new(&dir);
        cache.store("G", &game("not/hex"));
        assert_eq!(cache.item_name("G", 13), "Potion");
        assert!(!dir.exists());
    }
}
