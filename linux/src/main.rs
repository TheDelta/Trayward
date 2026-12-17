//! Trayward on Linux: the AI coding agents' usage limits and sessions in the tray, as a
//! StatusNotifierItem (KDE Plasma, Cinnamon, Xfce, Budgie, Waybar, Ubuntu's GNOME, and
//! GNOME with the AppIndicator extension) with a menu and notifications, over the
//! session's D-Bus. The logic is the core's (`trayward_core`); what's still to come is in
//! ROADMAP.md. `trayward --demo` shows made-up data and reads nothing of the user's.
//!
//! `trayward trayward-hook` is the hook mode Claude Code runs for each event (`hooks.rs`).
//!
//! It builds only on Linux; elsewhere this is an empty program, so the workspace builds.

#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod autostart;
#[cfg(target_os = "linux")]
mod hooks;
#[cfg(target_os = "linux")]
mod i18n;
#[cfg(target_os = "linux")]
mod icon;
#[cfg(target_os = "linux")]
mod notify;
#[cfg(target_os = "linux")]
mod signals;
#[cfg(target_os = "linux")]
mod switch;
#[cfg(target_os = "linux")]
mod tray;
#[cfg(target_os = "linux")]
mod view;
#[cfg(target_os = "linux")]
mod x11;

fn main() {
    #[cfg(target_os = "linux")]
    {
        // Claude Code's hook: hand the event over and end, before anything else.
        if std::env::args().nth(1).is_some_and(|a| a == trayward_core::hook::ARG) {
            std::process::exit(trayward_core::hook::run(hooks::send));
        }
        std::process::exit(app::main());
    }
}
