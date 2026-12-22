//! `trayward`: the tray icon, its menu and notifications (`app.rs`). `trayward --demo` shows
//! made-up data and reads nothing of the user's; `trayward trayward-hook` is the hook mode
//! Claude Code runs for each event (`hooks.rs`).
//!
//! It builds only on Linux; elsewhere this is an empty program, so the workspace builds.

fn main() {
    #[cfg(target_os = "linux")]
    {
        use trayward_linux::{app, hooks};
        // Claude Code's hook: hand the event over and end, before anything else.
        if std::env::args().nth(1).is_some_and(|a| a == trayward_core::hook::ARG) {
            std::process::exit(trayward_core::hook::run(hooks::send));
        }
        std::process::exit(app::main());
    }
}
