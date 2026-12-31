//! The user's installed Archipelago: where it is, Amethyst's helper file for it, and the command that
//! starts it. Only [`install`] writes, and nothing here starts it to learn something.

use std::cmp::Reverse;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

/// The helper's name in the launcher, as registered in `helper/__init__.py`.
const COMPONENT: &str = "Amethyst Helper";
/// Archipelago imports `<name>/` from `<name>.apworld`.
pub const HELPER_FILE: &str = "amethyst_helper.apworld";

/// The file that starts an installed Archipelago.
#[cfg(not(windows))]
const LAUNCHER: &str = "ArchipelagoLauncher";
#[cfg(windows)]
const LAUNCHER: &str = "ArchipelagoLauncher.exe";
/// The normal Windows launcher has no console, so no stdout either. This one is beside it.
#[cfg(windows)]
const CONSOLE_LAUNCHER: &str = "ArchipelagoLauncherDebug.exe";

/// The folders of this computer that matter here.
#[derive(Clone)]
pub struct Places {
    home: PathBuf,
    /// Holds Archipelago's user data folder (`$XDG_DATA_HOME`).
    data: PathBuf,
    /// Where an Archipelago is looked for, not in their subfolders.
    search: Vec<PathBuf>,
}

impl Places {
    /// `downloads`: the user's own downloads folder, whose name depends on their language.
    pub fn new(home: PathBuf, data: PathBuf, downloads: Option<PathBuf>) -> Places {
        let mut search: Vec<_> = downloads.into_iter().collect();
        if cfg!(windows) {
            // The installer's default.
            let program_data = std::env::var_os("ProgramData").map(PathBuf::from);
            search.extend(program_data.map(|dir| dir.join("Archipelago")));
        } else {
            let in_home = ["Applications", "Downloads", ".local/bin", "Archipelago"];
            search.extend(in_home.map(|dir| home.join(dir)));
            search.extend([home.clone(), "/opt/Archipelago".into()]);
        }
        Places { home, data, search }
    }
}

/// An Archipelago and what it still needs for logic, as the page shows it.
#[derive(Debug, PartialEq, Serialize)]
pub struct Setup {
    pub path: PathBuf,
    /// As in `0.6.8`; `None` if neither the file's name nor its folder says.
    pub version: Option<String>,
    /// The user chose it or set it up. Else it was only found, and must not be started.
    pub chosen: bool,
    /// Its folder for added apworlds, where [`install`] writes. It may not exist yet.
    pub worlds: PathBuf,
    pub helper: HelperState,
    /// Universal Tracker is installed.
    pub tracker: bool,
    /// How many apworlds are in `worlds`, without our helper. `None`: no such folder, it can't be
    /// read, or not [`counted`](Setup::counted).
    pub apworlds: Option<usize>,
    /// Its folder for the players' YAMLs, where the helper looks for a slot's. It may not exist yet.
    pub players: PathBuf,
    /// How many YAMLs are in `players`; `None` as for `apworlds`.
    pub yamls: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum HelperState {
    Missing,
    /// Another version of Amethyst's, or unreadable.
    Outdated,
    Ready,
}

/// Serialised as `{"kind": "NotArchipelago"}` or `{"kind": "WriteFailed", "detail": "…"}`.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum SetupError {
    /// The file is neither Archipelago's AppImage nor its installed launcher.
    NotArchipelago,
    /// It is Archipelago, but the user may not run it.
    NotExecutable,
    /// The Archipelago to set up is no longer the one the page showed.
    Changed,
    /// The helper file couldn't be written; the system's reason.
    WriteFailed(String),
    /// `settings.json` couldn't be written; the system's reason.
    SaveFailed(String),
}

/// The `saved` Archipelago, else the newest one found in `places`, with what it needs. `None` when
/// there is none. Writes nothing.
pub fn setup(saved: Option<&Path>, places: &Places) -> Option<Setup> {
    let saved = saved.filter(|path| check(path).is_ok());
    let path = saved.map(Path::to_owned).or_else(|| find(places))?;
    let worlds = worlds_folder(&path, places);
    let helper = match fs::read(worlds.join(HELPER_FILE)) {
        Ok(bytes) if bytes == helper_file() => HelperState::Ready,
        Err(e) if e.kind() == io::ErrorKind::NotFound => HelperState::Missing,
        _ => HelperState::Outdated,
    };
    let version =
        version(&path).map(|v| v.iter().map(u32::to_string).collect::<Vec<_>>().join("."));
    // As a file or a folder, in the added worlds or in Archipelago's own: it loads them all.
    let own = path.with_file_name("lib").join("worlds");
    let is_world = |file| [&worlds, &own].iter().any(|dir| dir.join(file).is_file());
    let tracker = [
        "tracker.apworld",
        "tracker/__init__.py",
        "tracker/__init__.pyc",
    ];
    Some(Setup {
        version,
        chosen: saved.is_some(),
        helper,
        tracker: tracker.into_iter().any(is_world),
        apworlds: None,
        yamls: None,
        path,
        players: worlds.with_file_name("Players"),
        worlds,
    })
}

impl Setup {
    /// With its files counted, for the page. Not for starting the helper: a slow folder would hold
    /// the room's connection back.
    pub fn counted(mut self) -> Self {
        // What Archipelago loads: `worlds/__init__.py`, 0.6.8.
        self.apworlds = count(&self.worlds, |name| {
            name.ends_with(".apworld") && !name.starts_with(['_', '.']) && name != HELPER_FILE
        });
        // The helper reads every file there but the hidden ones, whatever its extension.
        self.yamls = count(&self.players, |name| {
            let lower = name.to_ascii_lowercase();
            (lower.ends_with(".yaml") || lower.ends_with(".yml")) && !name.starts_with('.')
        });
        self
    }
}

/// How many files of `dir` have a name that `counts`. It opens none of them, and doesn't look in
/// subfolders, as Archipelago and the helper don't. `None`: there is no such folder, or it can't be
/// read.
fn count(dir: &Path, counts: impl Fn(&str) -> bool) -> Option<usize> {
    let files = (fs::read_dir(dir).ok()?.flatten())
        .filter(|entry| counts(&entry.file_name().to_string_lossy()) && entry.path().is_file());
    Some(files.count())
}

/// The newest Archipelago in the searched folders.
fn find(places: &Places) -> Option<PathBuf> {
    (places.search.iter())
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| check(path).is_ok())
        .max_by_key(|path| (version(path), Reverse(path.clone())))
}

/// Whether `path` is an Archipelago that can be started, judged from its name and its first bytes.
pub fn check(path: &Path) -> Result<(), SetupError> {
    let is_archipelago = path.is_absolute()
        // `settings.json` and the page can't hold another path.
        && path.to_str().is_some()
        && path.is_file()
        && if is_appimage(path) {
            starts_as_appimage(path)
        } else {
            is_launcher(path)
        };
    if !is_archipelago {
        return Err(SetupError::NotArchipelago);
    }
    #[cfg(unix)]
    if !may(path, rustix::fs::Access::EXEC_OK) {
        return Err(SetupError::NotExecutable);
    }
    Ok(())
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
}

/// Whether `path` is named like Archipelago's AppImage.
fn is_appimage(path: &Path) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    cfg!(not(windows)) && name.starts_with("archipelago") && name.ends_with(".appimage")
}

/// An AppImage is an ELF file with `AI\x02` at byte 8:
/// <https://github.com/AppImage/AppImageSpec/blob/master/draft.md#type-2-image-format>.
fn starts_as_appimage(path: &Path) -> bool {
    let mut start = [0; 11];
    let read = fs::File::open(path).and_then(|mut f| f.read_exact(&mut start));
    read.is_ok() && start.starts_with(b"\x7fELF") && start.ends_with(b"AI\x02")
}

/// The launcher of an unpacked or installed Archipelago, with its libraries beside it: a copy or a
/// link elsewhere doesn't start.
fn is_launcher(path: &Path) -> bool {
    #[cfg(windows)]
    if !path.with_file_name(CONSOLE_LAUNCHER).is_file() {
        return false;
    }
    file_name(path) == LAUNCHER && path.with_file_name("lib").join("worlds").is_dir()
}

/// The version in an AppImage's name, or in the manifest beside a launcher. Numbers, so that 0.6.10
/// is newer than 0.6.8.
fn version(path: &Path) -> Option<Vec<u32>> {
    #[derive(Deserialize)]
    struct Manifest {
        version: Vec<u32>,
    }
    if !is_appimage(path) {
        let manifest = fs::read(path.with_file_name("manifest.json")).ok()?;
        return Some(serde_json::from_slice::<Manifest>(&manifest).ok()?.version);
    }
    // The dot is required, or the `86` of `x86_64` would be one.
    (file_name(path).split(|c: char| !c.is_ascii_digit() && c != '.'))
        .map(|part| part.trim_matches('.'))
        .filter(|part| part.contains('.'))
        .find_map(|part| part.split('.').map(|n| n.parse().ok()).collect())
}

/// Archipelago's folder for added apworlds, by its own rule (`user_path` and `home_path` in its
/// `Utils.py`, `user_folder` in its `worlds/__init__.py`, 0.6.8).
fn worlds_folder(launcher: &Path, places: &Places) -> PathBuf {
    // An AppImage runs from its own read-only mount.
    if !is_appimage(launcher) && launcher.parent().is_some_and(writable) {
        return launcher.with_file_name("custom_worlds");
    }
    let data = places.data.join("Archipelago");
    // Archipelago moves this older folder to `data` when it starts, unless `data` exists.
    let older = places.home.join("Archipelago");
    let data = if cfg!(target_os = "linux") && !data.is_dir() && older.is_dir() {
        older
    } else {
        data
    };
    data.join("worlds")
}

/// `os.access(dir, os.W_OK)`, as Archipelago asks. On Windows that is true for every folder.
#[cfg(unix)]
fn writable(dir: &Path) -> bool {
    may(dir, rustix::fs::Access::WRITE_OK)
}

#[cfg(windows)]
fn writable(_: &Path) -> bool {
    true
}

#[cfg(unix)]
fn may(path: &Path, access: rustix::fs::Access) -> bool {
    rustix::fs::access(path, access).is_ok()
}

/// The bytes of [`HELPER_FILE`], always the same for one version of Amethyst.
pub fn helper_file() -> Vec<u8> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(DateTime::DEFAULT);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        (
            "amethyst_helper/__init__.py",
            include_str!("../helper/__init__.py"),
        ),
        (
            "amethyst_helper/archipelago.json",
            include_str!("../helper/archipelago.json"),
        ),
    ] {
        zip.start_file(name, options).expect("zip in memory");
        zip.write_all(text.as_bytes()).expect("zip in memory");
    }
    zip.finish().expect("zip in memory").into_inner()
}

/// Writes the helper file in `worlds`, Archipelago's folder for added apworlds, over any older one.
pub fn install(worlds: &Path) -> io::Result<()> {
    // Archipelago keeps its data folder private when it creates it, so do the same.
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        (fs::DirBuilder::new().recursive(true).mode(0o700)).create(worlds)?;
    }
    crate::write_atomic(&worlds.join(HELPER_FILE), &helper_file())
}

/// The command that starts the helper through `launcher`, with pipes on its stdin and stdout. `vars`
/// is our own environment, of which it gets only the safe part.
pub fn command(launcher: &Path, vars: impl IntoIterator<Item = (OsString, OsString)>) -> Command {
    #[cfg(windows)]
    let launcher = &launcher.with_file_name(CONSOLE_LAUNCHER);
    let mut command = Command::new(launcher);
    command
        .arg(COMPONENT)
        .env_clear()
        .envs(vars.into_iter().filter(|(name, _)| {
            // A name that isn't UTF-8 is none of those we know.
            name.to_str().is_some_and(passes)
        }))
        // Else AppImageLauncher, where installed, may show its own window before the AppImage.
        .env("APPIMAGELAUNCHER_DISABLE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    // With no display either, a launcher that doesn't find our helper ends at once. Else its window
    // would run unseen.
    #[cfg(not(windows))]
    command.env("SDL_VIDEODRIVER", "x11");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Whether the launcher gets the variable `name`. An AppImage build of Amethyst has more variables of
/// its own than a list of bad names can follow, so this one lists the good names. No display: the
/// launcher must never show a window.
#[cfg(not(windows))]
fn passes(name: &str) -> bool {
    const KEPT: [&str; 6] = ["HOME", "PATH", "USER", "LANG", "TMPDIR", "XDG_RUNTIME_DIR"];
    KEPT.contains(&name)
        || name.starts_with("LC_")
        || (name.starts_with("XDG_") && name.ends_with("_HOME"))
}

/// Windows programs need many variables, and nothing there sets ours but Python's.
#[cfg(windows)]
fn passes(name: &str) -> bool {
    !name.to_ascii_uppercase().starts_with("PYTHON")
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    /// A computer with no Archipelago.
    pub(crate) fn nowhere() -> Places {
        Places {
            home: PathBuf::new(),
            data: PathBuf::new(),
            search: vec![],
        }
    }

    /// A computer in a scratch folder, removed at the end: `home`, its data folder and `opt`.
    pub(crate) struct Computer(pub PathBuf);

    impl Computer {
        pub(crate) fn new() -> Computer {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let name = format!("amethyst-archipelago-{}-{n}", std::process::id());
            let root = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("home")).unwrap();
            Computer(root)
        }

        pub(crate) fn places(&self) -> Places {
            let home = self.0.join("home");
            let mut places = Places::new(home.clone(), home.join(".local/share"), None);
            // Never the real one.
            places.search.retain(|dir| dir.starts_with(&self.0));
            places.search.push(self.0.join("opt"));
            places
        }

        pub(crate) fn file(&self, path: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        pub(crate) fn executable(&self, path: &str, bytes: &[u8]) -> PathBuf {
            let path = self.file(path, bytes);
            #[cfg(unix)]
            mode(&path, 0o755);
            path
        }

        pub(crate) fn appimage(&self, path: &str) -> PathBuf {
            self.executable(path, b"\x7fELF\x02\x01\x01\0AI\x02\0\0\0\0\0")
        }

        fn launcher(&self, dir: &str, version: &str) -> PathBuf {
            fs::create_dir_all(self.0.join(dir).join("lib/worlds")).unwrap();
            let manifest = format!(r#"{{"hashes": {{}}, "version": {version}}}"#);
            self.file(&format!("{dir}/manifest.json"), manifest.as_bytes());
            #[cfg(windows)]
            self.file(&format!("{dir}/{CONSOLE_LAUNCHER}"), b"");
            self.executable(&format!("{dir}/{LAUNCHER}"), b"")
        }

        /// Every file and folder with its time and bytes.
        pub(crate) fn snapshot(&self) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
            let mut all = vec![];
            let mut dirs = vec![self.0.clone()];
            while let Some(dir) = dirs.pop() {
                for entry in fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    let time = fs::metadata(&path).unwrap().modified().unwrap();
                    all.push((path.clone(), time, fs::read(&path).unwrap_or_default()));
                    if path.is_dir() {
                        dirs.push(path);
                    }
                }
            }
            all.sort();
            all
        }
    }

    impl Drop for Computer {
        fn drop(&mut self) {
            #[cfg(unix)]
            if self.0.join("opt").is_dir() {
                mode(&self.0.join("opt"), 0o755);
            }
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_newest_archipelago_is_found_and_only_proposed() {
        let pc = Computer::new();
        assert_eq!(setup(None, &pc.places()), None);
        pc.appimage("home/Downloads/Archipelago_linux-x86_64.AppImage");
        pc.launcher("opt", "[0, 6, 7]");
        let old = pc.appimage("home/Applications/Archipelago_0.6.8_linux-x86_64.AppImage");
        assert_eq!(setup(None, &pc.places()).unwrap().path, old);
        let new = pc.appimage("home/Downloads/Archipelago_0.6.10_linux-x86_64.AppImage");
        // Not candidates: no AppImage, not executable, another program, a folder.
        pc.executable("home/Archipelago_0.7.0.AppImage", b"<html>not found</html>");
        let unusable = pc.appimage("home/Archipelago_0.7.1.AppImage");
        mode(&unusable, 0o644);
        pc.appimage("home/Applications/Tracker-0.35.4-x86_64.AppImage");
        fs::create_dir(pc.0.join("home/Archipelago_0.7.2.AppImage")).unwrap();
        let before = pc.snapshot();

        let found = setup(None, &pc.places()).unwrap();
        assert_eq!(pc.snapshot(), before, "reading writes nothing");
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            json!({"path": new, "version": "0.6.10", "chosen": false, "helper": "Missing",
                "worlds": pc.0.join("home/.local/share/Archipelago/worlds"), "tracker": false,
                "apworlds": null, "yamls": null,
                "players": pc.0.join("home/.local/share/Archipelago/Players")})
        );
        // A saved one stays, until it is gone.
        let saved = setup(Some(&old), &pc.places()).unwrap();
        assert_eq!((saved.path, saved.chosen), (old.clone(), true));
        fs::remove_file(&old).unwrap();
        assert_eq!(setup(Some(&old), &pc.places()), Some(found));
    }

    #[test]
    fn the_version_comes_from_the_name_or_the_manifest() {
        for (name, want) in [
            (
                "Archipelago_0.6.8_linux-x86_64.AppImage",
                Some(vec![0, 6, 8]),
            ),
            ("archipelago-1.0.appimage", Some(vec![1, 0])),
            ("Archipelago_linux-x86_64.AppImage", None),
            ("Archipelago_0.99999999999_x86_64.AppImage", None),
            ("Archipelago.AppImage", None),
        ] {
            if cfg!(not(windows)) {
                assert_eq!(version(&Path::new("/a").join(name)), want, "{name}");
            }
        }
        let pc = Computer::new();
        let launcher = pc.launcher("opt", "[0, 6, 8]");
        assert_eq!(version(&launcher), Some(vec![0, 6, 8]));
        pc.launcher("opt", "\"0.6.8\"");
        assert_eq!(version(&launcher), None);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn each_archipelago_has_its_worlds_folder() {
        let pc = Computer::new();
        let worlds = |path: &Path| setup(Some(path), &pc.places()).unwrap().worlds;
        let in_data = pc.0.join("home/.local/share/Archipelago/worlds");
        let appimage = pc.appimage("opt/Archipelago_0.6.8.AppImage");
        let launcher = pc.launcher("opt", "[0, 6, 8]");
        assert_eq!(worlds(&appimage), in_data, "even in a writable folder");
        assert_eq!(worlds(&launcher), pc.0.join("opt/custom_worlds"));
        mode(&pc.0.join("opt"), 0o555);
        assert_eq!(worlds(&launcher), in_data);

        // Archipelago's older data folder, which it moves itself.
        fs::create_dir(pc.0.join("home/Archipelago")).unwrap();
        assert_eq!(worlds(&appimage), pc.0.join("home/Archipelago/worlds"));
        fs::create_dir_all(in_data.parent().unwrap()).unwrap();
        assert_eq!(worlds(&appimage), in_data);
    }

    #[test]
    fn the_helper_and_the_tracker_are_told_apart() {
        let pc = Computer::new();
        let launcher = pc.launcher("opt", "[0, 6, 8]");
        let state = || {
            let setup = setup(Some(&launcher), &pc.places()).unwrap();
            (setup.helper, setup.tracker)
        };
        assert_eq!(state(), (HelperState::Missing, false));
        for tracker in [
            "opt/custom_worlds/tracker.apworld",
            "opt/custom_worlds/tracker/__init__.py",
            "opt/lib/worlds/tracker.apworld",
        ] {
            let tracker = pc.file(tracker, b"");
            assert_eq!(state(), (HelperState::Missing, true), "{tracker:?}");
            fs::remove_file(tracker).unwrap();
        }
        pc.file("opt/custom_worlds/amethyst_helper.apworld", b"older");
        assert_eq!(state(), (HelperState::Outdated, false));
        install(&pc.0.join("opt/custom_worlds")).unwrap();
        assert_eq!(state(), (HelperState::Ready, false));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_files_that_are_read_are_counted_and_none_is_opened() {
        let pc = Computer::new();
        let launcher = pc.launcher("opt", "[0, 6, 8]");
        let counts = || {
            let setup = setup(Some(&launcher), &pc.places()).unwrap().counted();
            assert_eq!(setup.players, pc.0.join("opt/Players"));
            (setup.apworlds, setup.yamls)
        };
        assert_eq!(counts(), (None, None), "no folder");
        let (worlds, players) = (pc.0.join("opt/custom_worlds"), pc.0.join("opt/Players"));
        fs::create_dir(&worlds).unwrap();
        fs::create_dir(&players).unwrap();
        assert_eq!(counts(), (Some(0), Some(0)));

        // Counted. No one may read them.
        for name in [
            "custom_worlds/a.apworld",
            "custom_worlds/tracker.apworld",
            "Players/One.yaml",
            "Players/Two.YML",
        ] {
            mode(&pc.file(&format!("opt/{name}"), b""), 0o000);
        }
        std::os::unix::fs::symlink(pc.file("three", b""), players.join("three.yaml")).unwrap();
        // Not counted: ours, another case, skipped by its name, deeper, a folder, a dead link, others.
        for name in [
            "custom_worlds/amethyst_helper.apworld",
            "custom_worlds/b.APWORLD",
            "custom_worlds/_c.apworld",
            "custom_worlds/.d.apworld",
            "custom_worlds/deeper/e.apworld",
            "custom_worlds/folder.apworld/__init__.py",
            "custom_worlds/f.txt",
            "Players/.hidden.yaml",
            "Players/Templates/Game.yaml",
            "Players/folder.yaml/a.txt",
            "Players/yaml",
            "Players/notes.yaml.txt",
        ] {
            pc.file(&format!("opt/{name}"), b"");
        }
        std::os::unix::fs::symlink("nowhere", players.join("dead.yaml")).unwrap();
        // Opening it would wait for ever.
        let pipe = Command::new("mkfifo")
            .arg(players.join("pipe.yaml"))
            .status();
        assert!(pipe.unwrap().success());
        assert_eq!(counts(), (Some(2), Some(3)));

        mode(&players, 0o000);
        assert_eq!(counts(), (Some(2), None), "a folder that can't be read");
        mode(&players, 0o755);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_file_that_is_not_an_executable_archipelago_is_refused() {
        let pc = Computer::new();
        let appimage = pc.appimage("Archipelago_0.6.8.AppImage");
        let launcher = pc.launcher("opt", "[0, 6, 8]");
        assert_eq!((check(&appimage), check(&launcher)), (Ok(()), Ok(())));
        let link = pc.0.join("ArchipelagoLauncher");
        std::os::unix::fs::symlink(&launcher, &link).unwrap();
        for path in [
            link,
            pc.0.join("opt"),
            pc.0.join("Archipelago_gone.AppImage"),
            pc.0.join("opt/../nowhere/ArchipelagoLauncher"),
            "ArchipelagoLauncher".into(),
            pc.appimage("Tracker.AppImage"),
            pc.executable("Archipelago_short.AppImage", b"\x7fELF"),
            pc.executable("opt/Launcher.py", b""),
            pc.0.join(
                <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(
                    b"Archipelago\xff.AppImage",
                ),
            ),
        ] {
            assert_eq!(check(&path), Err(SetupError::NotArchipelago), "{path:?}");
        }
        for path in [appimage, launcher] {
            mode(&path, 0o644);
            assert_eq!(check(&path), Err(SetupError::NotExecutable), "{path:?}");
        }
    }

    fn vars(names: &[&str]) -> Vec<(OsString, OsString)> {
        names.iter().map(|n| (n.into(), "x".into())).collect()
    }

    fn env_names(command: &Command) -> Vec<String> {
        let mut names: Vec<_> = (command.get_envs())
            .filter(|(_, value)| value.is_some())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_launcher_gets_a_clean_environment() {
        let kept = [
            "HOME",
            "LANG",
            "LC_TIME",
            "PATH",
            "TMPDIR",
            "USER",
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_RUNTIME_DIR",
        ];
        let dropped = [
            "APPDIR",
            "APPIMAGE",
            "APPIMAGE_EXTRACT_AND_RUN",
            "ARGV0",
            "DISPLAY",
            "GDK_BACKEND",
            "LD_LIBRARY_PATH",
            "LD_PRELOAD",
            "PYTHONHOME",
            "PYTHONPATH",
            "WAYLAND_DISPLAY",
            "XDG_DATA_DIRS",
        ];
        let command = command(Path::new("/a/b"), vars(&[&kept[..], &dropped].concat()));
        let mut expected = kept.to_vec();
        expected.extend(["APPIMAGELAUNCHER_DISABLE", "SDL_VIDEODRIVER"]);
        expected.sort();
        assert_eq!(env_names(&command), expected);
        assert_eq!(command.get_program(), "/a/b");
        assert_eq!(command.get_args().collect::<Vec<_>>(), [COMPONENT]);
    }

    #[test]
    fn the_helper_file_is_the_same_on_every_build() {
        let bytes = helper_file();
        assert_eq!(bytes, helper_file());
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut source = String::new();
        (zip.by_name("amethyst_helper/__init__.py").unwrap())
            .read_to_string(&mut source)
            .unwrap();
        // The launcher finds the helper by this name.
        assert!(source.contains(&format!("Component(\"{COMPONENT}\"")));
        let mut python = Command::new("python3")
            .args(["-c", "import ast, sys; ast.parse(sys.stdin.buffer.read())"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = python.stdin.take().unwrap();
        stdin.write_all(source.as_bytes()).unwrap();
        drop(stdin);
        assert!(python.wait().unwrap().success(), "not Python");
        let manifest = zip.by_name("amethyst_helper/archipelago.json").unwrap();
        assert!(serde_json::from_reader::<_, serde_json::Value>(manifest).is_ok());
    }

    #[test]
    fn installing_replaces_an_older_helper() {
        let dir = std::env::temp_dir().join(format!("amethyst-helper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(HELPER_FILE), "older").unwrap();
        install(&dir).unwrap();
        let files: Vec<_> = (std::fs::read_dir(&dir).unwrap())
            .map(|f| f.unwrap().file_name())
            .collect();
        let installed = std::fs::read(dir.join(HELPER_FILE)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(installed, helper_file());
        assert_eq!(files, [HELPER_FILE]);
    }
}
