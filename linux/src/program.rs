//! The tray's program, which Claude Code's hooks and the autostart entry run: `trayward` as
//! installed (`trayward-linux` as built). The settings window (`trayward-gtk`) changes both too,
//! and must name the tray, not itself: it has no hook mode, and at login it isn't what starts.

use crate::i18n::t;
use std::path::{Path, PathBuf};

/// The settings window's program, by its file name.
const WINDOWS: &str = "trayward-gtk";
/// The tray's program next to it: as installed, as built.
const TRAYS: [&str; 2] = ["trayward", "trayward-linux"];

/// The tray's program as a path.
pub fn tray() -> Result<String, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    tray_of(&me, Path::is_file).map(|p| p.display().to_string())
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
}
