//! The tray's program, which Claude Code's hooks and the autostart entry run: `trayward` as
//! installed (`trayward-linux` as built). The settings window (`trayward-gtk`) changes both too,
//! and must name the tray, not itself: it has no hook mode, and at login it isn't what starts.

use crate::i18n::t;
use std::path::{Path, PathBuf};

/// The settings window's program, by its file name.
const WINDOWS: &str = "trayward-gtk";
/// The tray's program next to it: as installed, as built.
const TRAYS: [&str; 2] = ["trayward", "trayward-linux"];

/// The tray's program as a path: where it is on disk, also after an update replaced the file
/// while it runs (the link then reads `/usr/bin/trayward (deleted)`).
pub fn tray() -> Result<String, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    tray_of(&on_disk(&me), Path::is_file).map(|p| p.display().to_string())
}

/// `exe` as it's named on disk: without the ` (deleted)` the kernel adds to a running program
/// whose file was replaced (what `os::process_image` strips too).
fn on_disk(exe: &Path) -> PathBuf {
    exe.to_str().and_then(|e| e.strip_suffix(" (deleted)")).map_or_else(|| exe.to_path_buf(), PathBuf::from)
}

/// The settings window's program: next to the tray's, as installed or built. The tray starts
/// only this one, and answers the windows' calls only from it.
pub fn windows() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    Some(on_disk(&me).with_file_name(WINDOWS))
}

/// The tray's program for this program `me`: itself, unless it's the settings window, whose
/// tray is next to it (`exists` says which file is there).
fn tray_of(me: &Path, exists: impl Fn(&Path) -> bool) -> Result<PathBuf, String> {
    if me.file_name().is_none_or(|n| n != WINDOWS) {
        return Ok(me.to_path_buf());
    }
    TRAYS
        .iter()
        .map(|name| me.with_file_name(name))
        .find(|p| exists(p))
        .ok_or_else(|| t("Trayward's tray program isn't next to the settings window").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_window_names_its_tray() {
        let tray = Path::new("/usr/bin/trayward");
        assert_eq!(tray_of(tray, |_| false).unwrap(), tray);
        let windows = Path::new("/usr/bin/trayward-gtk");
        assert_eq!(tray_of(windows, |p| p == tray).unwrap(), tray);
        // As built: the tray's binary has its crate's name.
        let built = Path::new("/home/u/target/release/trayward-gtk");
        let built_tray = Path::new("/home/u/target/release/trayward-linux");
        assert_eq!(tray_of(built, |p| p == built_tray).unwrap(), built_tray);
        assert!(tray_of(windows, |_| false).is_err());
    }

    /// A package update replaces the file while the tray runs: the hooks and the autostart entry
    /// still name the file on disk.
    #[test]
    fn a_replaced_program_is_named_as_on_disk() {
        assert_eq!(on_disk(Path::new("/usr/bin/trayward (deleted)")), Path::new("/usr/bin/trayward"));
        assert_eq!(on_disk(Path::new("/usr/bin/trayward")), Path::new("/usr/bin/trayward"));
        assert_eq!(
            on_disk(Path::new("/home/u/my (deleted) app/trayward")),
            Path::new("/home/u/my (deleted) app/trayward")
        );
        let windows = on_disk(Path::new("/usr/bin/trayward-gtk (deleted)"));
        assert_eq!(tray_of(&windows, |p| p == Path::new("/usr/bin/trayward")).unwrap(), Path::new("/usr/bin/trayward"));
    }
}
