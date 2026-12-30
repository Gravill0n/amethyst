//! The user's installed Archipelago: Amethyst's helper file for it, and the command that starts it.

use std::ffi::OsString;
use std::io::{self, Cursor, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

/// The helper's name in the launcher, as registered in `helper/__init__.py`.
const COMPONENT: &str = "Amethyst Helper";
/// Archipelago imports `<name>/` from `<name>.apworld`.
pub const HELPER_FILE: &str = "amethyst_helper.apworld";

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
    crate::write_atomic(&worlds.join(HELPER_FILE), &helper_file())
}

/// The command that starts the helper through `launcher`, with pipes on its stdin and stdout. `vars`
/// is our own environment, of which it gets only the safe part.
pub fn command(launcher: &Path, vars: impl IntoIterator<Item = (OsString, OsString)>) -> Command {
    // The normal Windows launcher has no console, so no stdout either.
    #[cfg(windows)]
    let launcher = &launcher.with_file_name("ArchipelagoLauncherDebug.exe");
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
mod tests {
    use std::io::Read;

    use super::*;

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
