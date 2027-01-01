//! The last notifications of each room, with their read state: `history/<room id>.json` (in the app
//! config dir). Those that belong to no room are in the file of the empty id, which no room has.
//! The texts hold names that other players chose: they are plain text, not markup.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::ap::slot::now_ms;
use crate::notify::{Kind, Note};
use crate::room::next_id;
use crate::slots::component;

const VERSION: u32 = 1;

/// Notifications kept per room.
const MAX_ENTRIES: usize = 200;

/// A larger file is neither written nor read. Only a server with absurdly long slot names gets there.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// One notification, as the page gets it too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Unique across rooms and app restarts, and growing.
    pub id: u64,
    /// Unix time in ms.
    pub time: u64,
    pub kind: Kind,
    /// See [`Note::slot`].
    pub slot: Option<String>,
    pub title: String,
    pub body: String,
    pub read: bool,
}

impl From<Note> for Entry {
    fn from(note: Note) -> Entry {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Entry {
            id: next_id(&LAST),
            time: now_ms(),
            kind: note.kind,
            slot: note.slot,
            title: note.title,
            body: note.body,
            read: false,
        }
    }
}

/// `E`: the entries, oldest first, or a reference to them.
#[derive(Serialize, Deserialize)]
struct HistoryFile<E> {
    version: u32,
    entries: E,
}

/// Every change is a read-modify-write of a whole file under this lock, so none is lost, and none
/// brings a removed file back.
static WRITE: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    WRITE.lock().unwrap_or_else(|e| e.into_inner())
}

fn folder(config_dir: &Path) -> PathBuf {
    config_dir.join("history")
}

/// Always directly in `history`: `rooms.json` can be edited by hand, so the id is escaped.
fn path(config_dir: &Path, room_id: &str) -> PathBuf {
    folder(config_dir).join(format!("{}.json", component(room_id)))
}

fn keep_last(entries: &mut Vec<Entry>) {
    entries.drain(..entries.len().saturating_sub(MAX_ENTRIES));
}

/// The entries of the file at `path`. A missing file has none, nor has one that can't be used, which
/// is logged and replaced at the next [`add`]. Any other error is returned: the entries may still
/// be there, so nothing must be written over them.
fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let mut text = String::new();
    let read = fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text));
    let why = match read {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        // Not UTF-8.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => e.to_string(),
        Err(e) => return Err(e),
        Ok(_) if text.len() > MAX_BYTES => "too large".to_owned(),
        Ok(_) => match serde_json::from_str::<HistoryFile<Vec<Entry>>>(&text) {
            Ok(file) if file.version != VERSION => format!("unknown version {}", file.version),
            Ok(HistoryFile { mut entries, .. }) => {
                keep_last(&mut entries);
                return Ok(entries);
            }
            Err(e) => e.to_string(),
        },
    };
    eprintln!("ignoring {} ({why})", path.display());
    Ok(Vec::new())
}

fn write(path: &Path, entries: &[Entry]) -> io::Result<()> {
    let file = HistoryFile {
        version: VERSION,
        entries,
    };
    let text = serde_json::to_string(&file)?;
    if text.len() > MAX_BYTES {
        return Err(io::Error::other(format!(
            "too large ({} bytes)",
            text.len()
        )));
    }
    crate::write_atomic(path, text.as_bytes())
}

/// The entries of room `room_id`, oldest first.
pub fn load(config_dir: &Path, room_id: &str) -> io::Result<Vec<Entry>> {
    read(&path(config_dir, room_id))
}

/// Adds `entry` to those of room `room_id` (atomic). The oldest one goes beyond [`MAX_ENTRIES`].
pub fn add(config_dir: &Path, room_id: &str, entry: Entry) -> io::Result<()> {
    let _guard = lock();
    let path = path(config_dir, room_id);
    let mut entries = read(&path)?;
    entries.push(entry);
    keep_last(&mut entries);
    write(&path, &entries)
}

/// Marks the entries `ids` as read, whichever room they are of. Unknown ids are ignored, unless a
/// file that may have them can't be read.
pub fn mark_read(config_dir: &Path, ids: &HashSet<u64>) -> io::Result<()> {
    let _guard = lock();
    let files = match fs::read_dir(folder(config_dir)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        files => files?,
    };
    let mut found = HashSet::new();
    let mut failed = None;
    for file in files {
        let path = file?.path();
        // Not the temporary file of an interrupted write.
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let mut entries = match read(&path) {
            Ok(entries) => entries,
            Err(e) => {
                failed = Some(e);
                continue;
            }
        };
        let mut changed = false;
        for entry in entries.iter_mut().filter(|e| ids.contains(&e.id)) {
            found.insert(entry.id);
            changed |= !std::mem::replace(&mut entry.read, true);
        }
        if changed {
            write(&path, &entries)?;
        }
    }
    match failed {
        Some(e) if found.len() < ids.len() => Err(e),
        _ => Ok(()),
    }
}

/// Removes the entries of room `room_id`, if there are any.
pub fn remove(config_dir: &Path, room_id: &str) -> io::Result<()> {
    let _guard = lock();
    match fs::remove_file(path(config_dir, room_id)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::tests::cache_dir;
    use serde_json::{Value, json};

    fn entry(title: &str) -> Entry {
        Note {
            kind: Kind::Checks,
            slot: Some("P1".into()),
            title: title.into(),
            body: "<b>Surf</b> & more\nsecond line".into(),
        }
        .into()
    }

    fn titles(dir: &Path, room_id: &str) -> Vec<String> {
        let entries = load(dir, room_id).unwrap();
        entries.into_iter().map(|e| e.title).collect()
    }

    #[test]
    fn entries_are_read_back_from_a_versioned_file() {
        let dir = cache_dir("history-roundtrip");
        assert_eq!(load(&dir, "r1").unwrap(), [], "missing");
        let goal = Entry {
            kind: Kind::Goal,
            slot: None,
            ..entry("Goal reached")
        };
        let entries = [entry("P1"), goal];
        for e in &entries {
            add(&dir, "r1", e.clone()).unwrap();
        }
        assert_eq!(load(&dir, "r1").unwrap(), entries);

        let text = fs::read_to_string(dir.join("history/r1.json")).unwrap();
        let [a, b] = &entries;
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"version": 1, "entries": [
                {"id": a.id, "time": a.time, "kind": "checks", "slot": "P1", "title": "P1",
                    "body": "<b>Surf</b> & more\nsecond line", "read": false},
                {"id": b.id, "time": b.time, "kind": "goal", "slot": null, "title": "Goal reached",
                    "body": "<b>Surf</b> & more\nsecond line", "read": false},
            ]})
        );
    }

    #[test]
    fn ids_grow_and_start_from_the_clock() {
        let before = now_ms();
        let (a, b) = (entry("a"), entry("b"));
        assert!(before <= a.id && a.id < b.id);
        assert!(a.time >= before);
    }

    #[test]
    fn the_201st_entry_removes_the_oldest() {
        let dir = cache_dir("history-200");
        for i in 0..200 {
            add(&dir, "r1", entry(&i.to_string())).unwrap();
        }
        assert_eq!(titles(&dir, "r1")[0], "0");
        add(&dir, "r1", entry("200")).unwrap();
        let want: Vec<_> = (1..=200).map(|i| i.to_string()).collect();
        assert_eq!(titles(&dir, "r1"), want);
    }

    #[test]
    fn a_hand_made_file_gives_its_last_200_entries() {
        let dir = cache_dir("history-many");
        add(&dir, "r1", entry("x")).unwrap();
        let entries: Vec<_> = (0..1000).map(|i| entry(&i.to_string())).collect();
        let file = json!({"version": 1, "entries": entries}).to_string();
        fs::write(path(&dir, "r1"), file).unwrap();
        assert_eq!(load(&dir, "r1").unwrap(), entries[800..]);
    }

    #[test]
    fn marking_changes_only_the_given_ids_in_any_room() {
        let dir = cache_dir("history-mark");
        let rooms = ["r1", "r2", ""];
        let entries = rooms.map(|room| {
            let entries = [entry("a"), entry("b")];
            for e in &entries {
                add(&dir, room, e.clone()).unwrap();
            }
            entries
        });
        let untouched = fs::read(path(&dir, "r2")).unwrap();
        mark_read(&dir, &[entries[0][1].id, entries[2][0].id, 1].into()).unwrap();
        let read = |room| load(&dir, room).unwrap().into_iter().map(|e| e.read);
        assert!(read("r1").eq([false, true]));
        assert!(read("").eq([true, false]));
        assert_eq!(fs::read(path(&dir, "r2")).unwrap(), untouched);
        assert_eq!(titles(&dir, "r1"), ["a", "b"]);
    }

    #[test]
    fn marking_without_any_file_writes_nothing() {
        let dir = cache_dir("history-mark-none");
        mark_read(&dir, &[1].into()).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn a_file_that_cannot_be_used_is_empty_until_the_next_entry_replaces_it() {
        let dir = cache_dir("history-bad");
        add(&dir, "r1", entry("old")).unwrap();
        let path = path(&dir, "r1");
        let good = fs::read_to_string(&path).unwrap();
        let too_large = good.clone() + &" ".repeat(MAX_BYTES + 1 - good.len());
        for bad in [
            &b""[..],
            b"{",
            b"\xff",
            &good.as_bytes()[..good.len() / 2],
            good.replace("\"version\":1", "\"version\":2").as_bytes(),
            good.replace("\"version\":1,", "").as_bytes(),
            good.replace("checks", "other").as_bytes(),
            good.replace("\"id\":", "\"id\":-").as_bytes(),
            too_large.as_bytes(),
        ] {
            let what = String::from_utf8_lossy(&bad[..bad.len().min(200)]);
            fs::write(&path, bad).unwrap();
            assert_eq!(load(&dir, "r1").unwrap(), [], "{what}");
            mark_read(&dir, &[1].into()).unwrap();
            assert_eq!(fs::read(&path).unwrap(), bad, "left alone: {what}");
            add(&dir, "r1", entry("new")).unwrap();
            assert_eq!(titles(&dir, "r1"), ["new"], "{what}");
        }
        fs::write(&path, &too_large[..MAX_BYTES]).unwrap();
        assert_eq!(titles(&dir, "r1"), ["old"], "the largest one read");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// As the owner can always fix them, permissions stand for any passing error.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_now_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = cache_dir("history-unreadable");
        let old = entry("old");
        add(&dir, "r1", old.clone()).unwrap();
        let mode = |mode| {
            fs::set_permissions(path(&dir, "r1"), fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        if fs::File::open(path(&dir, "r1")).is_ok() {
            return; // root reads everything
        }
        load(&dir, "r1").unwrap_err();
        add(&dir, "r1", entry("new")).unwrap_err();
        mark_read(&dir, &[old.id].into()).unwrap_err();
        // What can be read is still marked.
        let other = entry("other");
        add(&dir, "r2", other.clone()).unwrap();
        mark_read(&dir, &[other.id].into()).unwrap();
        assert!(load(&dir, "r2").unwrap()[0].read);
        mode(0o600);
        assert_eq!(load(&dir, "r1").unwrap(), [old]);
    }

    #[test]
    fn an_entry_too_large_is_refused_and_the_others_stay() {
        let dir = cache_dir("history-large");
        add(&dir, "r1", entry("old")).unwrap();
        add(&dir, "r1", entry(&"x".repeat(MAX_BYTES))).unwrap_err();
        assert_eq!(titles(&dir, "r1"), ["old"]);
    }

    #[test]
    fn a_hand_edited_room_id_stays_in_the_folder() {
        let dir = cache_dir("history-escape");
        let ids = ["../../x", "..", "/etc/x", "a/b", "C:\\x", "%", ""];
        for id in ids {
            add(&dir, id, entry(id)).unwrap();
        }
        for id in ids {
            assert_eq!(titles(&dir, id), [id]);
        }
        let files = |dir: &Path| fs::read_dir(dir).unwrap().count();
        assert_eq!((files(&dir), files(&folder(&dir))), (1, ids.len()));
        for id in ids {
            remove(&dir, id).unwrap();
        }
        assert_eq!(files(&folder(&dir)), 0);
        remove(&dir, "r1").unwrap();
    }

    #[test]
    fn changes_at_the_same_time_are_all_kept() {
        let dir = cache_dir("history-threads");
        let entries: Vec<_> = (0..20).map(|i| entry(&i.to_string())).collect();
        std::thread::scope(|s| {
            for e in &entries {
                s.spawn(|| {
                    add(&dir, "r1", e.clone()).unwrap();
                    mark_read(&dir, &[e.id].into()).unwrap();
                });
            }
        });
        let loaded = load(&dir, "r1").unwrap();
        assert_eq!(loaded.len(), 20);
        assert!(loaded.iter().all(|e| e.read));
    }
}
