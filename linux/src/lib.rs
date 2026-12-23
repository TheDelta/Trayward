//! Trayward on Linux: the AI coding agents' usage limits and sessions in the tray, as a
//! StatusNotifierItem (KDE Plasma, Cinnamon, Xfce, Budgie, Waybar, Ubuntu's GNOME, and
//! GNOME with the AppIndicator extension or Trayward's own) with a menu and notifications,
//! over the session's D-Bus. The logic is the core's (`trayward_core`); what's still to come
//! is in ROADMAP.md.
//!
//! Two programs share it: `trayward` (`main.rs`, the tray) and `trayward-gtk`
//! (`bin/gtk.rs`, with the feature `gtk`: the settings and statistics windows, GTK4 and
//! libadwaita), so the tray runs where GTK isn't installed.
//!
//! It builds only on Linux; elsewhere it's empty, so the workspace builds.

#[cfg(target_os = "linux")]
pub mod app;
#[cfg(target_os = "linux")]
pub mod autostart;
#[cfg(target_os = "linux")]
pub mod flyout;
#[cfg(target_os = "linux")]
pub mod hooks;
#[cfg(target_os = "linux")]
pub mod i18n;
#[cfg(target_os = "linux")]
pub mod icon;
#[cfg(target_os = "linux")]
pub mod idle;
#[cfg(target_os = "linux")]
pub mod live;
#[cfg(target_os = "linux")]
pub mod notify;
#[cfg(target_os = "linux")]
pub mod prefs;
#[cfg(target_os = "linux")]
pub mod program;
#[cfg(target_os = "linux")]
pub mod send;
#[cfg(target_os = "linux")]
pub mod signals;
#[cfg(target_os = "linux")]
pub mod sounds;
#[cfg(target_os = "linux")]
pub mod state;
#[cfg(target_os = "linux")]
pub mod switch;
#[cfg(target_os = "linux")]
pub mod sysmon;
/// A D-Bus of the tests' own, with stand-ins for the desktop's services.
#[cfg(all(test, target_os = "linux"))]
mod test_bus;
#[cfg(target_os = "linux")]
pub mod tray;
#[cfg(target_os = "linux")]
pub mod view;
#[cfg(target_os = "linux")]
pub mod web;
#[cfg(all(target_os = "linux", feature = "gtk"))]
pub mod windows;
#[cfg(target_os = "linux")]
pub mod x11;
