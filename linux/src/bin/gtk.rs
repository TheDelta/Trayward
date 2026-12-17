//! `trayward-gtk`: Trayward's settings and statistics windows on Linux (GTK4, libadwaita).
//! The tray's menu starts it: `trayward-gtk settings`, `trayward-gtk statistics` (and
//! `--demo` with the demo); a second start shows the window in the one that runs.
//!
//! It builds only on Linux; elsewhere this is an empty program.

fn main() {
    #[cfg(target_os = "linux")]
    std::process::exit(trayward_linux::windows::main());
}
