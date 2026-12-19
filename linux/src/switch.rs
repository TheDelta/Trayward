//! Switching to a session: bringing the window it runs in (its terminal, or VS Code for one in
//! its terminal) to the front, where the desktop lets a program do that. The window is the one
//! of the nearest process above the session's Claude Code that has one.
//!
//! - KDE Plasma (Wayland and X11): a short KWin script, loaded and run over D-Bus.
//! - Other desktops on X11 (Cinnamon, Xfce, MATE, GNOME on Xorg): EWMH's request (`x11.rs`).
//! - GNOME on Wayland lets no program do it, but Trayward's GNOME Shell extension can: the app
//!   asks it (`Raise`) while it runs.
//!
//! It runs on a thread of its own, with its own connections: the app's loop doesn't wait.

use crate::tray::SHELL;
use crate::x11;
use dbus::blocking::Connection;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;
use trayward_core::os::{self, ProcEntry};

/// How a window is brought to the front here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    KWin,
    X11,
    /// Trayward's GNOME Shell extension.
    Shell,
}

/// This login's way, from its environment; `None` where there's none (GNOME on Wayland).
pub fn way() -> Option<Way> {
    let var = |name| std::env::var(name).unwrap_or_default();
    way_in(&var("XDG_CURRENT_DESKTOP"), &var("XDG_SESSION_TYPE"), &var("WAYLAND_DISPLAY"), &var("DISPLAY"))
}

fn way_in(desktop: &str, session: &str, wayland: &str, display: &str) -> Option<Way> {
    // A list such as `ubuntu:GNOME` or `KDE`.
    if desktop.split(':').any(|d| d.eq_ignore_ascii_case("KDE")) {
        return Some(Way::KWin);
    }
    let x11 = session.eq_ignore_ascii_case("x11") || (session.is_empty() && wayland.is_empty() && !display.is_empty());
    x11.then_some(Way::X11)
}

/// `pid` and the processes above it, nearest first, up to (not with) the system's first.
pub fn ancestors(table: &HashMap<u32, ProcEntry>, pid: u32) -> Vec<u32> {
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut at = pid;
    while at > 1 && chain.len() < 32 && seen.insert(at) {
        chain.push(at);
        let Some(entry) = table.get(&at) else { break };
        at = entry.parent;
    }
    chain
}

/// Brings the window of the session whose Claude Code is `pid` to the front, on a thread.
pub fn raise_soon(way: Way, pid: u32) {
    std::thread::spawn(move || {
        let pids = ancestors(&os::process_table(), pid);
        match way {
            Way::KWin => kwin(&pids),
            Way::X11 => x11::raise(&pids),
            Way::Shell => shell(&pids),
        }
    });
}

/// The KWin script that activates the window of the first of `pids` that has one. KWin 6
/// names it `windowList`/`activeWindow`, KWin 5 `clientList`/`activeClient`.
fn kwin_script(pids: &[u32]) -> String {
    let list = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
    format!(
        "const pids = [{list}];\n\
         const six = typeof workspace.windowList === \"function\";\n\
         const windows = six ? workspace.windowList() : workspace.clientList();\n\
         let found = null;\n\
         for (const pid of pids) {{\n\
         \x20   found = windows.find((w) => w.pid === pid && w.normalWindow);\n\
         \x20   if (found) break;\n\
         }}\n\
         if (found) {{\n\
         \x20   found.minimized = false;\n\
         \x20   if (six) workspace.activeWindow = found; else workspace.activeClient = found;\n\
         }}\n"
    )
}

/// Asks Trayward's GNOME Shell extension to bring the window to the front.
fn shell(pids: &[u32]) -> bool {
    Connection::new_session().is_ok_and(|conn| shell_on(&conn, pids))
}

/// [`shell`] on `conn`.
fn shell_on(conn: &Connection, pids: &[u32]) -> bool {
    let shell = conn.with_proxy(SHELL, "/io/github/thedelta/Trayward/Shell", Duration::from_secs(2));
    shell.method_call::<(bool,), _, _, _>(SHELL, "Raise", (pids.to_vec(),)).is_ok_and(|(raised,)| raised)
}

/// The name the script is loaded under in KWin.
const PLUGIN: &str = "trayward-switch";

/// One switch through KWin at a time: the script's name and file are the same for each.
static KWIN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Loads the script into KWin, runs it and unloads it; whether KWin took it.
fn kwin(pids: &[u32]) -> bool {
    let (Ok(conn), Some(dir)) = (Connection::new_session(), std::env::var_os("XDG_RUNTIME_DIR")) else { return false };
    kwin_on(&conn, Path::new(&dir), pids)
}

/// [`kwin`] on `conn`, the script written in the runtime folder `dir`.
fn kwin_on(conn: &Connection, dir: &Path, pids: &[u32]) -> bool {
    let _one = KWIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let file = dir.join("trayward").join("switch.js");
    if std::fs::create_dir_all(file.parent().unwrap_or(dir)).is_err()
        || std::fs::write(&file, kwin_script(pids)).is_err()
    {
        return false;
    }
    let wait = Duration::from_secs(2);
    let scripting = conn.with_proxy("org.kde.KWin", "/Scripting", wait);
    let unload = || {
        let _: Result<(bool,), _> = scripting.method_call("org.kde.kwin.Scripting", "unloadScript", (PLUGIN,));
    };
    // One left from before would keep the name.
    unload();
    let path = file.to_string_lossy().into_owned();
    let loaded: Result<(i32,), _> = scripting.method_call("org.kde.kwin.Scripting", "loadScript", (path, PLUGIN));
    let ran = loaded.is_ok_and(|(id,)| {
        // KWin 6 (and 5.27) put the script at /Scripting/Script<id>, older ones at /<id>. A
        // negative id is a failure (and no object path: dbus would panic on it).
        script_objects(id).iter().any(|object| {
            let script = conn.with_proxy("org.kde.KWin", object.clone(), wait);
            script.method_call::<(), _, _, _>("org.kde.kwin.Script", "run", ()).is_ok()
        })
    });
    unload();
    let _ = std::fs::remove_file(&file);
    ran
}

/// Where KWin puts the script it loaded as `id`: none for an id that isn't one (KWin says -1
/// when it didn't load it).
fn script_objects(id: i32) -> Vec<dbus::Path<'static>> {
    if id < 0 {
        return Vec::new();
    }
    [format!("/Scripting/Script{id}"), format!("/{id}")].into_iter().filter_map(|p| dbus::Path::new(p).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script id KWin didn't give (-1) names no object, rather than ending the tray.
    #[test]
    fn a_negative_script_id_names_no_object() {
        assert!(script_objects(-1).is_empty());
        let paths: Vec<String> = script_objects(3).iter().map(ToString::to_string).collect();
        assert_eq!(paths, ["/Scripting/Script3", "/3"]);
    }

    #[test]
    fn finds_the_way_from_the_login() {
        assert_eq!(way_in("KDE", "wayland", "wayland-0", ""), Some(Way::KWin));
        assert_eq!(way_in("KDE", "x11", "", ":0"), Some(Way::KWin));
        assert_eq!(way_in("X-Cinnamon", "x11", "", ":0"), Some(Way::X11));
        assert_eq!(way_in("XFCE", "", "", ":0.0"), Some(Way::X11));
        assert_eq!(way_in("ubuntu:GNOME", "x11", "", ":0"), Some(Way::X11));
        // GNOME on Wayland: XWayland's $DISPLAY doesn't reach Wayland's windows.
        assert_eq!(way_in("GNOME", "wayland", "wayland-0", ":0"), None);
        assert_eq!(way_in("", "", "wayland-1", ":0"), None);
        assert_eq!(way_in("", "", "", ""), None);
    }

    #[test]
    fn walks_up_from_the_session() {
        let table: HashMap<u32, ProcEntry> = [(900, 800), (800, 40), (40, 1), (1, 0)]
            .into_iter()
            .map(|(pid, parent)| (pid, ProcEntry { parent, name: String::new() }))
            .collect();
        assert_eq!(ancestors(&table, 900), [900, 800, 40]);
        // Gone meanwhile: only itself, which has no window then.
        assert_eq!(ancestors(&table, 5000), [5000]);
        // A loop (pids reused while read) ends.
        let looped: HashMap<u32, ProcEntry> = [(7, 8), (8, 7)]
            .into_iter()
            .map(|(pid, parent)| (pid, ProcEntry { parent, name: String::new() }))
            .collect();
        assert_eq!(ancestors(&looped, 7), [7, 8]);
    }

    #[test]
    fn the_kwin_script_names_the_processes_in_order() {
        let script = kwin_script(&[900, 40]);
        assert!(script.starts_with("const pids = [900, 40];\n"), "{script}");
        assert!(script.contains("workspace.activeWindow = found"));
        assert!(script.contains("workspace.activeClient = found"));
        assert!(script.contains("    found = windows.find("), "{script}");
    }

    #[test]
    fn asks_the_extension_to_raise_the_window() {
        use crate::test_bus::Bus;
        let Some(bus) = Bus::start() else { return };
        assert!(!shell_on(&bus.connection(), &[5, 1]), "no extension: nothing raised");
        let _shell = bus.serve(crate::tray::SHELL, |msg, _| {
            let pids: Vec<u32> = msg.read1().unwrap();
            Some(msg.method_return().append1(pids == [5, 1]))
        });
        assert!(shell_on(&bus.connection(), &[5, 1]));
        assert!(!shell_on(&bus.connection(), &[9]));
    }

    #[test]
    fn runs_its_script_in_kwin_and_takes_it_out_again() {
        use crate::test_bus::{Bus, Dir};
        use std::sync::{Arc, Mutex};
        let Some(bus) = Bus::start() else { return };
        let dir = Dir::new("kwin");
        assert!(!kwin_on(&bus.connection(), dir.path(), &[5]), "no KWin: not switched");
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = calls.clone();
        let _kwin = bus.serve("org.kde.KWin", move |msg, _| {
            let member = msg.member().unwrap().to_string();
            let path = msg.path().unwrap().to_string();
            if member == "loadScript" {
                let (file, _): (String, String) = msg.read2().unwrap();
                assert!(std::fs::read_to_string(file).unwrap().contains("const pids = [5];"));
            }
            kept.lock().unwrap().push(format!("{path} {member}"));
            Some(match member.as_str() {
                "loadScript" => msg.method_return().append1(3i32),
                "unloadScript" => msg.method_return().append1(true),
                // KWin 6's place for the script.
                "run" if path == "/Scripting/Script3" => msg.method_return(),
                _ => msg.error(&"org.freedesktop.DBus.Error.UnknownObject".into(), c"no such object"),
            })
        });
        assert!(kwin_on(&bus.connection(), dir.path(), &[5]));
        assert_eq!(
            *calls.lock().unwrap(),
            ["/Scripting unloadScript", "/Scripting loadScript", "/Scripting/Script3 run", "/Scripting unloadScript"]
        );
        assert!(!dir.path().join("trayward").join("switch.js").exists(), "the script's file is gone");
    }
}
