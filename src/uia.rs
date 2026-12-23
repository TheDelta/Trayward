//! Reads where things are on each taskbar that the widget can't learn from
//! windows: where the app buttons end (so the widget can tell how much room
//! is left), where Windows' Widgets button is (the widget can sit on it) and,
//! on the taskbars of other displays, where the clock starts (the widget sits
//! left of it). Both are XAML without windows of their own;
//! UI Automation is the supported way to see them.
//!
//! Runs on its own thread: UI Automation calls go to Explorer and must never
//! block the UI thread.

use crate::taskbars;
use crate::win::{SendHwnd, post_boxed};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ClassNamePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows::core::{BSTR, Result};

const TASK_BUTTON: &str = "Taskbar.TaskListButtonAutomationPeer";
/// The clock (with the date) on the taskbars of other displays.
const CLOCK: &str = "SystemTray.OmniButton";
/// Windows' Widgets button (the weather), by its automation id.
const WIDGETS: &str = "WidgetsButton";
const EVERY: Duration = Duration::from_secs(3);

/// What UI Automation found on one taskbar (screen pixels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edges {
    /// The taskbar window, as a number (window handles can't cross threads).
    pub taskbar: isize,
    /// Right edge of the last app button.
    pub buttons_right: Option<i32>,
    /// Left edge of the clock.
    pub clock_left: Option<i32>,
    /// Top edge of the clock (on a taskbar at the left or right).
    pub clock_top: Option<i32>,
    /// The Widgets button: its left and right edge.
    pub widgets: Option<(i32, i32)>,
}

impl Edges {
    /// Nothing found on `taskbar`.
    fn none(taskbar: isize) -> Edges {
        Edges { taskbar, buttons_right: None, clock_left: None, clock_top: None, widgets: None }
    }

    /// Takes in an element found on the taskbar at `tb`: its class, automation id and place.
    fn take(&mut self, class: &str, id: &str, r: RECT, tb: &RECT) {
        // Only what's on this taskbar and actually shown.
        if r.right <= r.left
            || r.top < tb.top - 2
            || r.bottom > tb.bottom + 2
            || r.left < tb.left - 2
            || r.right > tb.right + 2
        {
            return;
        }
        if class == TASK_BUTTON {
            self.buttons_right = Some(self.buttons_right.map_or(r.right, |x| x.max(r.right)));
        } else if class == CLOCK {
            self.clock_left = Some(self.clock_left.map_or(r.left, |x| x.min(r.left)));
            self.clock_top = Some(self.clock_top.map_or(r.top, |y| y.min(r.top)));
        } else if self.widgets.is_none() && id == WIDGETS {
            self.widgets = Some((r.left, r.right));
        }
    }
}

fn edges(automation: &IUIAutomation, taskbar: HWND) -> Result<Edges> {
    // SAFETY: COM calls on valid interfaces; the taskbar handle is checked.
    unsafe {
        let mut tb = RECT::default();
        GetWindowRect(taskbar, &mut tb)?;
        let root = automation.ElementFromHandle(taskbar)?;
        // Fetch class names and positions in one round trip.
        let cache = automation.CreateCacheRequest()?;
        cache.AddProperty(UIA_ClassNamePropertyId)?;
        cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
        cache.AddProperty(UIA_AutomationIdPropertyId)?;
        // Only the elements wanted, filtered in Explorer: not every element of the taskbar
        // marshalled out every few seconds.
        let class =
            |name: &str| automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from(BSTR::from(name)));
        let widgets =
            automation.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(WIDGETS)))?;
        let wanted = automation
            .CreateOrCondition(&automation.CreateOrCondition(&class(TASK_BUTTON)?, &class(CLOCK)?)?, &widgets)?;
        let all = root.FindAllBuildCache(TreeScope_Descendants, &wanted, &cache)?;
        let mut found = Edges::none(taskbar.0 as isize);
        for i in 0..all.Length()? {
            let e = all.GetElement(i)?;
            let (class, id) = (e.CachedClassName()?, e.CachedAutomationId()?);
            found.take(&class.display().to_string(), &id.display().to_string(), e.CachedBoundingRectangle()?, &tb);
        }
        Ok(found)
    }
}

/// Starts the watcher. Posts `Vec<Edges>`, one per taskbar, to `ctl` as
/// message `msg` whenever something moved. It only looks while `active`.
pub fn spawn(ctl: SendHwnd, msg: u32, active: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        // SAFETY: COM for this thread only; it lives as long as the process.
        let automation: Result<IUIAutomation> = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        };
        let Ok(automation) = automation else { return };
        let mut last: Option<Vec<Edges>> = None;
        loop {
            if !active.load(Ordering::Relaxed) {
                last = None;
                std::thread::sleep(EVERY);
                continue;
            }
            let now: Vec<Edges> = taskbars::list()
                .into_iter()
                .map(|t| {
                    let taskbar = t.hwnd.0 as isize;
                    // A query that failed (Explorer busy) keeps what was found
                    // last: "nothing found" would put the widget over the clock.
                    let before = || last.as_ref()?.iter().find(|e| e.taskbar == taskbar).copied();
                    edges(&automation, t.hwnd).ok().or_else(before).unwrap_or(Edges::none(taskbar))
                })
                .collect();
            if last.as_ref() != Some(&now) {
                last = Some(now.clone());
                post_boxed(ctl, msg, now);
            }
            std::thread::sleep(EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_the_edges_from_what_is_on_the_taskbar() {
        let tb = RECT { left: 0, top: 1032, right: 1920, bottom: 1080 };
        let at = |left: i32, right: i32| RECT { left, right, ..tb };
        let mut e = Edges::none(7);
        e.take("Start", "StartButton", at(700, 740), &tb);
        assert_eq!(e, Edges::none(7));
        // The last app button, in whatever order they come.
        for (left, right) in [(740, 780), (820, 860), (780, 820)] {
            e.take(TASK_BUTTON, "", at(left, right), &tb);
        }
        // The clock's first part.
        e.take(CLOCK, "", at(1850, 1900), &tb);
        e.take(CLOCK, "", at(1800, 1850), &tb);
        e.take("Other", WIDGETS, at(8, 180), &tb);
        // Hidden (no width), or on another display's taskbar: not looked at.
        e.take(TASK_BUTTON, "", at(900, 900), &tb);
        e.take(TASK_BUTTON, "", at(2000, 2040), &tb);
        e.take(CLOCK, "", RECT { left: 100, top: 0, right: 140, bottom: 48 }, &tb);
        assert_eq!((e.buttons_right, e.clock_left, e.clock_top), (Some(860), Some(1800), Some(1032)));
        assert_eq!(e.widgets, Some((8, 180)));
    }
}
