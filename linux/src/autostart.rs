//! "Start at login": a `.desktop` file in the user's autostart folder (XDG Autostart),
//! which every desktop reads when the user logs in, with systemd or without.

use std::path::{Path, PathBuf};

/// `~/.config/autostart/trayward.desktop`.
fn path() -> Option<PathBuf> {
    Some(trayward_core::os::config_home()?.join("autostart").join("trayward.desktop"))
}

/// Whether Trayward starts at login.
pub fn enabled() -> bool {
    path().is_some_and(|p| enabled_at(&p))
}

/// Whether the entry at `path` is there and on: a desktop's settings may switch it off in the file
/// instead of removing it.
fn enabled_at(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    !text.lines().filter_map(|l| l.split_once('=')).any(|(key, value)| {
        let value = value.trim();
        match key.trim() {
            "Hidden" => value.eq_ignore_ascii_case("true"),
            "X-GNOME-Autostart-enabled" => value.eq_ignore_ascii_case("false"),
            _ => false,
        }
    })
}

/// Starts Trayward at login from now on (`on`), or no longer.
pub fn set(on: bool) -> Result<(), String> {
    let path = path().ok_or_else(|| crate::i18n::t("There's no folder for settings (HOME isn't set)").to_string())?;
    // The tray's program, also when the settings window asks.
    set_at(&path, on, || crate::program::tray().map(PathBuf::from))
}

/// [`set`] with the entry at `path`, starting the program `exe` says.
fn set_at(path: &Path, on: bool, exe: impl FnOnce() -> Result<PathBuf, String>) -> Result<(), String> {
    if !on {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = exe()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, entry(&exe)).map_err(|e| e.to_string())
}

/// Points the entry, if there is one, at the tray's program as it is now: it moved (a package
/// installed after a build), or the entry is from an older install. `Ok(true)` when it was
/// changed. Only its `Exec` and `TryExec` lines: what the user changed in it by hand stays.
pub fn renew() -> Result<bool, String> {
    let Some(path) = path() else { return Ok(false) };
    renew_at(&path, &PathBuf::from(crate::program::tray()?))
}

/// [`renew`] with the entry at `path`, to start `exe`.
fn renew_at(path: &Path, exe: &Path) -> Result<bool, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(false) };
    let exec = format!("Exec={}", quoted(&exe.to_string_lossy()));
    let try_exec = try_exec(exe);
    let mut changed = false;
    let lines: Vec<&str> = text
        .lines()
        .map(|line| {
            if line.starts_with("Exec=") && line != exec {
                changed = true;
                exec.as_str()
            } else if line.starts_with("TryExec=") && line != try_exec {
                changed = true;
                try_exec.as_str()
            } else {
                line
            }
        })
        .collect();
    if changed {
        std::fs::write(path, lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    }
    Ok(changed)
}

/// The autostart entry that starts `exe`.
fn entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Trayward\n\
         Comment=Your AI coding agents' usage limits and sessions\n\
         Exec={}\n{}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        quoted(&exe.to_string_lossy()),
        try_exec(exe)
    )
}

/// The line that has the desktop pass the entry over once the program is gone (its package removed).
fn try_exec(exe: &Path) -> String {
    format!("TryExec={}", exe.to_string_lossy().replace('\\', "\\\\"))
}

/// An `Exec` argument as the Desktop Entry specification wants it: in double quotes,
/// with `"`, `` ` ``, `$` and `\` escaped, and `%` doubled (else it'd be a field code).
fn quoted(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    // The file's escapes come first: a backslash is written twice once more.
    out.replace('\\', "\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_an_entry_that_starts_the_program() {
        let e = entry(Path::new("/home/u/.local/bin/trayward"));
        assert!(e.starts_with("[Desktop Entry]\nType=Application\nName=Trayward\n"));
        assert!(e.contains("\nExec=\"/home/u/.local/bin/trayward\"\n"), "{e}");
    }

    #[test]
    fn quotes_what_the_specification_says() {
        assert_eq!(quoted("/opt/my apps/trayward"), "\"/opt/my apps/trayward\"");
        assert_eq!(quoted("/a$b/50%"), "\"/a\\\\$b/50%%\"");
        assert_eq!(quoted("/x\"y"), "\"/x\\\\\"y\"");
    }

    #[test]
    fn switched_on_and_off_in_its_folder() {
        let folder = crate::test_bus::Dir::new("autostart");
        let dir = folder.path().to_path_buf();
        let path = dir.join("autostart").join("trayward.desktop");
        let exe = || Ok(PathBuf::from("/usr/bin/trayward"));
        set_at(&path, true, exe).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\nExec=\"/usr/bin/trayward\"\nTryExec=/usr/bin/trayward\n"), "{text}");
        set_at(&path, false, exe).unwrap();
        assert!(!path.exists());
        // Off twice is still off; no program found: nothing written, and why.
        set_at(&path, false, exe).unwrap();
        assert_eq!(set_at(&path, true, || Err("gone".into())), Err("gone".into()));
        assert!(!path.exists());
        // A folder where the file should be: it says why.
        std::fs::create_dir_all(&path).unwrap();
        assert!(set_at(&path, false, exe).is_err());
        assert!(set_at(&path, true, exe).is_err());
        let _ = enabled();
    }

    /// An entry that starts an older place is pointed at the program now; the rest of it stays.
    #[test]
    fn an_entry_for_a_program_that_moved_is_renewed() {
        let folder = crate::test_bus::Dir::new("renew");
        let dir = folder.path().to_path_buf();
        let path = dir.join("trayward.desktop");
        assert_eq!(renew_at(&path, Path::new("/usr/bin/trayward")), Ok(false), "no entry: nothing to do");
        set_at(&path, true, || Ok(PathBuf::from("/home/u/.local/bin/trayward"))).unwrap();
        // Changed by hand: switched off at login in GNOME.
        let hand = std::fs::read_to_string(&path).unwrap().replace("enabled=true", "enabled=false");
        std::fs::write(&path, hand).unwrap();
        assert_eq!(renew_at(&path, Path::new("/usr/bin/trayward")), Ok(true));
        let now = std::fs::read_to_string(&path).unwrap();
        assert!(now.contains("\nExec=\"/usr/bin/trayward\"\n") && now.contains("enabled=false"), "{now}");
        // Switched off in the file, it's off; switched on here, it's written anew.
        assert!(!enabled_at(&path));
        set_at(&path, true, || Ok(PathBuf::from("/usr/bin/trayward"))).unwrap();
        assert!(enabled_at(&path));
        std::fs::write(&path, "[Desktop Entry]\nHidden = true\n").unwrap();
        assert!(!enabled_at(&path) && !enabled_at(&dir.join("missing.desktop")));
        set_at(&path, true, || Ok(PathBuf::from("/usr/bin/trayward"))).unwrap();
        assert_eq!(renew_at(&path, Path::new("/usr/bin/trayward")), Ok(false), "already right");
    }
}
