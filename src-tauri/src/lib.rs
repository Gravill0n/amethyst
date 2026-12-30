pub mod ap;
pub mod app;
pub mod archipelago;
pub mod dump;
pub mod engine;
pub mod helper;
pub mod last_seen;
pub mod logic;
pub mod lua;
pub mod notify;
pub mod pack;
pub mod packui;
pub mod room;
pub mod rooms;
pub mod secrets;
pub mod settings;
pub mod slots;
pub mod webtracker;

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `contents` to a unique temp file next to `path`, then renames it over `path`, so readers
/// see the old file or the new one, never a truncated one.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    // Unique per writer, so two writers of the same path never share a temp file.
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let n = WRITES.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{n}.tmp", std::process::id()));
    let written = (|| {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut f = fs::File::create(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}
