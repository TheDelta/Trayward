//! The widget's right-click menu: just the everyday actions; everything else
//! is in the settings window. Runs outside event handling because the menu
//! has its own message loop.

use crate::app::{self, Event};
use crate::i18n::t;
use crate::settings::Prefs;
use crate::snooze;
use crate::taskbars::Edge;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetWindowRect, MF_CHECKED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, PostMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTALIGN,
    TPM_RIGHTBUTTON, TPM_TOPALIGN, TPM_VERTICAL, TPMPARAMS, TRACK_POPUP_MENU_FLAGS, TrackPopupMenuEx, WM_NULL,
};
use windows::core::{HSTRING, PCWSTR};

const ID_REFRESH: usize = 1;
/// Display mode: normal or slim.
const ID_NORMAL: usize = 2;
const ID_SLIM: usize = 10;
const ID_SETTINGS: usize = 3;
const ID_EXIT: usize = 4;
const ID_MUTE: usize = 5;
const ID_BUBBLES: usize = 6;
const ID_RESUME: usize = 7;
const ID_UPDATE: usize = 8;
const ID_ABOUT: usize = 9;
/// The copy that starts with Windows, in this one's place.
const ID_SWITCH: usize = 11;
/// Snooze choices, from this id on (`snooze::CHOICES`).
const ID_SNOOZE: usize = 20;

/// Demo mode: the plans, from this id on (`demo::PLANS`).
const ID_DEMO_PLAN: usize = 100;

/// How the menu lines up with the point it opens at, and the taskbar the point is on (the
/// menu stays off it): above a taskbar at the bottom, below one at the top, beside one at
/// the left or right.
fn placement(pt: POINT) -> (TRACK_POPUP_MENU_FLAGS, Option<RECT>) {
    for t in crate::taskbars::list() {
        let mut r = RECT::default();
        // SAFETY: a valid out-pointer; a taskbar gone meanwhile just fails.
        if unsafe { GetWindowRect(t.hwnd, &mut r) }.is_err() {
            continue;
        }
        if (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y) {
            return (align(crate::taskbars::edge(t.hwnd, &r)), Some(r));
        }
    }
    (TPM_BOTTOMALIGN, None)
}

fn align(edge: Edge) -> TRACK_POPUP_MENU_FLAGS {
    match edge {
        Edge::Bottom => TPM_BOTTOMALIGN | TPM_VERTICAL,
        Edge::Top => TPM_TOPALIGN | TPM_VERTICAL,
        Edge::Left => TPM_LEFTALIGN,
        Edge::Right => TPM_RIGHTALIGN,
    }
}

/// Shows the menu at the mouse. `snoozed_until`: notifications are snoozed until then (unix
/// seconds). `update`: a newer release. `other`: another copy than this one starts with Windows.
pub fn show(
    owner: HWND,
    prefs: &Prefs,
    snoozed_until: Option<i64>,
    update: Option<&crate::update::Release>,
    other: bool,
) {
    let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
    // SAFETY: the menu is created and destroyed here; TrackPopupMenu runs modally.
    let cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH, &HSTRING::from(t("Refresh now")));
        if let Ok(modes) = CreatePopupMenu() {
            let _ = AppendMenuW(modes, check(!prefs.slim), ID_NORMAL, &HSTRING::from(t("Normal")));
            let _ = AppendMenuW(modes, check(prefs.slim), ID_SLIM, &HSTRING::from(t("Slim")));
            // The submenu is destroyed with the menu.
            let _ = AppendMenuW(menu, MF_POPUP, modes.0 as usize, &HSTRING::from(t("Display mode")));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, check(prefs.muted), ID_MUTE, &HSTRING::from(t("Mute sounds")));
        let _ = AppendMenuW(menu, check(prefs.bubbles), ID_BUBBLES, &HSTRING::from(t("Notifications")));
        match snoozed_until {
            Some(until) => {
                let text = snooze::resume_line(until);
                let _ = AppendMenuW(menu, MF_STRING | MF_CHECKED, ID_RESUME, &HSTRING::from(text));
            }
            None => {
                if let Ok(choices) = CreatePopupMenu() {
                    for (i, (label, _)) in snooze::CHOICES.iter().enumerate() {
                        let _ = AppendMenuW(choices, MF_STRING, ID_SNOOZE + i, &HSTRING::from(t(label)));
                    }
                    let _ = AppendMenuW(menu, MF_POPUP, choices.0 as usize, &HSTRING::from(snooze::title()));
                }
            }
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, &HSTRING::from(t("Settings…")));
        let _ = AppendMenuW(menu, MF_STRING, ID_ABOUT, &HSTRING::from(t("About Trayward")));
        if let Some(u) = update {
            let text = if crate::updater::offered() { u.update_line() } else { u.menu_line() };
            let _ = AppendMenuW(menu, MF_STRING, ID_UPDATE, &HSTRING::from(text));
        }
        if other {
            let _ = AppendMenuW(menu, MF_STRING, ID_SWITCH, &HSTRING::from(t("Switch to the installed Trayward…")));
        }
        // The demo can show every plan, to see how each looks.
        if crate::demo::active() {
            if let Ok(plans) = CreatePopupMenu() {
                for (i, name) in crate::demo::PLANS.iter().enumerate() {
                    let flags = check(*name == crate::demo::plan());
                    let _ = AppendMenuW(plans, flags, ID_DEMO_PLAN + i, &HSTRING::from(*name));
                }
                // The submenu is destroyed with the menu.
                let _ = AppendMenuW(menu, MF_POPUP, plans.0 as usize, &HSTRING::from(t("Demo plan")));
            }
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, &HSTRING::from(t("Exit")));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // The owner must be in front, or the menu doesn't close when clicking elsewhere.
        let _ = SetForegroundWindow(owner);
        // Away from the taskbar it was opened on, whichever edge that is: not over it.
        let (align, taskbar) = placement(pt);
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | align;
        let params = taskbar.map(|r| TPMPARAMS { cbSize: std::mem::size_of::<TPMPARAMS>() as u32, rcExclude: r });
        let cmd = TrackPopupMenuEx(menu, flags.0, pt.x, pt.y, owner, params.as_ref().map(|p| p as *const TPMPARAMS));
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    };
    match cmd {
        ID_REFRESH => app::dispatch(Event::Refresh),
        ID_NORMAL | ID_SLIM => {
            let slim = cmd == ID_SLIM;
            if slim != prefs.slim {
                app::dispatch(Event::SetPrefs(Box::new(Prefs { slim, ..prefs.clone() })));
            }
        }
        ID_SETTINGS => app::dispatch(Event::OpenSettings),
        ID_ABOUT => {
            app::dispatch(Event::OpenSettings);
            app::dispatch(Event::SettingsPage(crate::settings_window::page::ABOUT));
        }
        ID_UPDATE => {
            if crate::updater::offered() {
                // With the page that shows how it goes.
                app::dispatch(Event::OpenSettings);
                app::dispatch(Event::SettingsPage(crate::settings_window::page::ABOUT));
                app::dispatch(Event::UpdateNow);
            } else if let Some(u) = update {
                app::open_url(&u.url);
            }
        }
        ID_SWITCH => app::switch_to_installed(),
        ID_EXIT => app::dispatch(Event::Exit),
        ID_MUTE => app::dispatch(Event::SetPrefs(Box::new(Prefs { muted: !prefs.muted, ..prefs.clone() }))),
        ID_BUBBLES => app::dispatch(Event::SetPrefs(Box::new(Prefs { bubbles: !prefs.bubbles, ..prefs.clone() }))),
        ID_RESUME => app::dispatch(Event::Snooze(None)),
        id if (ID_SNOOZE..ID_SNOOZE + snooze::CHOICES.len()).contains(&id) => {
            let now = crate::win::now_ms() / 1000;
            let minutes = snooze::CHOICES.get(id - ID_SNOOZE).map_or(30, |(_, m)| *m);
            app::dispatch(Event::Snooze(Some(snooze::until(minutes, now))));
        }
        id if (ID_DEMO_PLAN..ID_DEMO_PLAN + crate::demo::PLANS.len()).contains(&id) => {
            app::dispatch(Event::DemoPlan(id - ID_DEMO_PLAN));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The menu opens away from the taskbar, whichever edge that is on.
    #[test]
    fn opens_away_from_the_taskbar() {
        assert_eq!(align(Edge::Bottom), TPM_BOTTOMALIGN | TPM_VERTICAL);
        assert_eq!(align(Edge::Top), TPM_TOPALIGN | TPM_VERTICAL);
        assert_eq!(align(Edge::Left), TPM_LEFTALIGN);
        assert_eq!(align(Edge::Right), TPM_RIGHTALIGN);
    }
}
