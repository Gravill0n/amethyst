//! Where a pack's files live: an extracted directory, or a `.zip` read in place.
//!
//! Zips are untrusted input. Entries are never extracted to disk, only looked up by a name
//! built from a validated pack-relative path, and each read is capped at [`MAX_ENTRY_BYTES`]
//! of decompressed data (zip-bomb guard).

use std::collections::HashMap;
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use zip::ZipArchive;

/// Largest decompressed pack file we read. The biggest file in the target packs is 17 MB
/// (Celeste `layouts/rule_list.json`).
// ponytail: one fixed cap, no total-size budget; revisit in the M6 pack-manager security audit.
pub(super) const MAX_ENTRY_BYTES: u64 = 64 << 20;

#[derive(Debug, Clone)]
pub(super) enum Source {
    /// Canonical pack directory; every resolved file must stay under it.
    Dir(PathBuf),
    Zip(Arc<ZipPack>),
}

#[derive(Debug)]
pub(super) struct ZipPack {
    archive: Mutex<ZipArchive<File>>,
    /// Pack-relative file name, ASCII-lowercased, `/`-separated → archive index.
    files: HashMap<String, usize>,
}

impl ZipPack {
    /// Indexes the archive. Like PopTracker (`pack.cpp:122-126`, `Zip::list` in `zip.cpp`),
    /// when every entry sits under one top-level directory, that directory is the pack root.
    /// `\` separators (zips made on Windows by bad tools) are read as `/`, as `Zip::hasFile`
    /// does for single-style archives.
    pub(super) fn open(path: &Path) -> Result<ZipPack> {
        let archive = ZipArchive::new(File::open(path)?).map_err(Error::other)?;
        let names: Vec<(usize, String)> = archive
            .file_names()
            .enumerate()
            .filter_map(|(i, name)| Some((i, name.ok()?.replace('\\', "/"))))
            .collect();
        let top = |name: &str| name.split_once('/').map(|(dir, _)| dir.to_owned());
        let prefix = names
            .first()
            .and_then(|(_, name)| top(name))
            .filter(|dir| names.iter().all(|(_, n)| top(n).as_ref() == Some(dir)))
            .map(|dir| format!("{dir}/"))
            .unwrap_or_default();
        let mut files = HashMap::new();
        for (i, name) in names {
            if let Some(rel) = name.strip_prefix(&prefix)
                && !rel.is_empty()
                && !rel.ends_with('/')
            {
                files.entry(rel.to_ascii_lowercase()).or_insert(i);
            }
        }
        Ok(ZipPack {
            archive: Mutex::new(archive),
            files,
        })
    }

    /// Whether `key` (a name from [`zip_key`]) is a file in the pack.
    pub(super) fn has(&self, key: &str) -> bool {
        self.files.contains_key(&key.to_ascii_lowercase())
    }

    /// Reads file `key` (a name from [`zip_key`]), looked up case-insensitively like miniz
    /// `mz_zip_reader_locate_file_v2` with flags 0 (PopTracker `zip.cpp` `Zip::readFile`).
    pub(super) fn read(&self, key: &str, limit: u64) -> Result<String> {
        let index = *self
            .files
            .get(&key.to_ascii_lowercase())
            .ok_or_else(|| Error::new(ErrorKind::NotFound, format!("no {key} in pack zip")))?;
        let too_big = || Error::new(ErrorKind::InvalidData, format!("{key}: over {limit} bytes"));
        let mut archive = self.archive.lock().unwrap_or_else(PoisonError::into_inner);
        let file = archive.by_index(index).map_err(Error::other)?;
        if file.size() > limit {
            return Err(too_big());
        }
        // The header's size can lie; `take` bounds what we actually inflate.
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(too_big());
        }
        String::from_utf8(bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))
    }
}

/// Turns a pack-relative path into a zip lookup name: `\` read as `/`, `.` dropped, and
/// absolute paths or `..` rejected (trust boundary, like PopTracker `sanitizePath`).
pub(super) fn zip_key(rel: &str) -> Result<String> {
    let rel = rel.replace('\\', "/");
    let mut parts = Vec::new();
    for c in Path::new(&rel).components() {
        match c {
            std::path::Component::Normal(p) => parts.push(p.to_string_lossy()),
            std::path::Component::CurDir => {}
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    format!("path escapes pack: {rel}"),
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(Error::new(ErrorKind::NotFound, "empty pack path"));
    }
    Ok(parts.join("/"))
}
