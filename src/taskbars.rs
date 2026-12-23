//! The taskbars Windows shows: the main one and, with "Show my taskbar on all
//! displays", one on each other display. Each is described by its display,
//! with an id that stays the same across restarts, so a choice of taskbars
//! can be remembered.

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromPoint,
    MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, IsWindowVisible};
use windows::core::{PCWSTR, w};

/// A taskbar and the display it's on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Taskbar {
    pub hwnd: HWND,
    /// The main taskbar (with the notification area).
    pub main: bool,
    /// Its display's handle and bounds (screen pixels).
    pub monitor: isize,
    pub bounds: RECT,
}

/// The screen edge a taskbar is on (Windows 11 can put it on any of them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Bottom,
    Top,
    Left,
    Right,
}

impl Edge {
    /// A taskbar on the left or right: the widget is a column.
    pub fn vertical(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }
}

/// The edge of `screen` (a display's bounds) that `r` (a taskbar, or
/// something on it) is nearest to; a tie goes to the bottom.
pub fn edge_in(r: &RECT, screen: &RECT) -> Edge {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    // A taskbar is long and thin: its long side says horizontal or vertical,
    // and the nearer end of the short side which edge.
    if h > w {
        if r.left - screen.left <= screen.right - r.right { Edge::Left } else { Edge::Right }
    } else if r.top - screen.top < screen.bottom - r.bottom {
        Edge::Top
    } else {
        Edge::Bottom
    }
}

/// The edge the taskbar `hwnd` is on, of its display.
pub fn edge(hwnd: HWND, tb: &RECT) -> Edge {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: plain query with a valid out-pointer.
    let ok =
        unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi.monitorInfo).as_bool() };
    if ok { edge_in(tb, &mi.monitorInfo.rcMonitor) } else { Edge::Bottom }
}

/// Where a popup `w` × `h` (pixels) opens for `anchor` (the widget, on its
/// taskbar): along the taskbar's edge of the work area, lined up with the
/// widget (its right edge on a horizontal taskbar, its bottom on a vertical
/// one), `margin` from the edges. `beside`: right next to the widget instead
/// of at the work area's edge (the tooltip). Always inside the work area.
pub fn popup(anchor: &RECT, w: i32, h: i32, margin: i32, beside: bool) -> (i32, i32) {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: plain query with a valid out-pointer.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromRect(anchor, MONITOR_DEFAULTTONEAREST), &mut mi.monitorInfo);
    }
    let (screen, work) = (mi.monitorInfo.rcMonitor, mi.monitorInfo.rcWork);
    place(popup_edge(anchor, &screen, &work), anchor, &work, w, h, margin, beside)
}

/// Where a popup opens while no widget is placed, as [`popup`] takes it: the bottom right corner
/// of the main display, and its scaling.
pub fn main_corner() -> (RECT, u32) {
    // SAFETY: plain queries with valid out-pointers.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        let _ = GetMonitorInfoW(monitor, &mut mi.monitorInfo);
        let RECT { right, bottom, .. } = mi.monitorInfo.rcMonitor;
        let (mut dpi, mut same) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        (RECT { left: right - 1, top: bottom - 1, right, bottom }, dpi)
    }
}

/// The edge a popup opens from: the one the taskbar takes from the work area,
/// or, with an auto-hiding taskbar (which takes nothing), the screen edge
/// nearest to the widget. Not the widget's shape: a slim widget can be
/// narrower than high.
fn popup_edge(anchor: &RECT, screen: &RECT, work: &RECT) -> Edge {
    if work.top > screen.top {
        Edge::Top
    } else if work.left > screen.left {
        Edge::Left
    } else if work.right < screen.right {
        Edge::Right
    } else if work.bottom < screen.bottom {
        Edge::Bottom
    } else {
        let gaps = [
            (screen.bottom - anchor.bottom, Edge::Bottom),
            (anchor.top - screen.top, Edge::Top),
            (anchor.left - screen.left, Edge::Left),
            (screen.right - anchor.right, Edge::Right),
        ];
        gaps.iter().min_by_key(|(gap, _)| *gap).map_or(Edge::Bottom, |(_, e)| *e)
    }
}

/// [`popup`]'s arithmetic, for an anchor on the taskbar at `edge`.
fn place(edge: Edge, anchor: &RECT, work: &RECT, w: i32, h: i32, margin: i32, beside: bool) -> (i32, i32) {
    // Within the work area; when it's smaller, the left or top edge wins (a
    // clamp with max < min panics).
    let fit_x = |x: i32| x.clamp(work.left + margin, (work.right - w - margin).max(work.left + margin));
    let fit_y = |y: i32| y.clamp(work.top + margin, (work.bottom - h - margin).max(work.top + margin));
    match edge {
        Edge::Bottom => {
            let y = if beside { anchor.top.min(work.bottom) - h - margin } else { work.bottom - h - margin };
            (fit_x(anchor.right - w), y.max(work.top))
        }
        Edge::Top => {
            let y = if beside { anchor.bottom.max(work.top) + margin } else { work.top + margin };
            (fit_x(anchor.right - w), y.min((work.bottom - h).max(work.top)))
        }
        Edge::Left => {
            let x = if beside { anchor.right.max(work.left) + margin } else { work.left + margin };
            (x.min((work.right - w).max(work.left)), fit_y(anchor.bottom - h))
        }
        Edge::Right => {
            let x = if beside { anchor.left.min(work.right) - w - margin } else { work.right - w - margin };
            (x.max(work.left), fit_y(anchor.bottom - h))
        }
    }
}

/// A display with a taskbar, as shown in the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Display {
    /// Stays the same for a monitor on the same connector: its device path,
    /// or its GDI name if that's unknown.
    pub id: String,
    /// The monitor's model, e.g. "DELL U2720Q".
    pub name: String,
    /// Where it is and its resolution.
    pub detail: String,
    pub main: bool,
    pub taskbar: HWND,
    /// Its device path was found (else `id` is the GDI name for now: the displays were
    /// still being set up, say).
    pub known: bool,
}

/// The taskbars shown now: the main one first, then the others left to right.
pub fn list() -> Vec<Taskbar> {
    let mut found = Vec::new();
    // SAFETY: window lookups and monitor queries with valid out-pointers.
    unsafe {
        let mut add = |hwnd: HWND, main: bool| {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(monitor, &mut mi.monitorInfo).as_bool() {
                found.push(Taskbar { hwnd, main, monitor: monitor.0 as isize, bounds: mi.monitorInfo.rcMonitor });
            }
        };
        if let Ok(main) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            add(main, true);
        }
        let mut after = None;
        while let Ok(h) = FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), PCWSTR::null()) {
            if IsWindowVisible(h).as_bool() {
                add(h, false);
            }
            after = Some(h);
        }
    }
    found.sort_by_key(|t| (!t.main, t.bounds.left, t.bounds.top));
    found
}

/// How many displays are connected (with a taskbar or not).
pub fn monitor_count() -> usize {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS};
    // SAFETY: plain query.
    usize::try_from(unsafe { GetSystemMetrics(SM_CMONITORS) }).unwrap_or(1)
}

/// Names and ids for the displays of `taskbars`.
pub fn describe(taskbars: &[Taskbar]) -> Vec<Display> {
    let names = monitor_names();
    let main = taskbars.iter().find(|t| t.main).map(|t| t.bounds);
    let mut out: Vec<Display> = taskbars
        .iter()
        .map(|t| {
            let gdi = gdi_name(t.monitor);
            let known = names.iter().find(|n| n.gdi == gdi);
            let id = known.map(|n| n.path.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| gdi.clone());
            let name = known.map(|n| n.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| {
                if known.is_some_and(|n| n.internal) {
                    crate::i18n::t("Built-in display").into()
                } else {
                    crate::i18n::t("Display").into()
                }
            });
            let b = t.bounds;
            let size = format!("{} × {}", b.right - b.left, b.bottom - b.top);
            let place = if t.main {
                crate::i18n::t("Main display").to_string()
            } else {
                main.map_or_else(String::new, |m| side(&b, &m))
            };
            let detail = if place.is_empty() { size } else { format!("{place} · {size}") };
            let known_path = known.is_some_and(|n| !n.path.is_empty());
            Display { id, name, detail, main: t.main, taskbar: t.hwnd, known: known_path }
        })
        .collect();
    // Same model twice: number them so they can be told apart.
    let names: Vec<String> = out.iter().map(|d| d.name.clone()).collect();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for d in &mut out {
        if names.iter().filter(|n| **n == d.name).count() > 1 {
            let n = seen.entry(d.name.clone()).or_insert(0);
            *n += 1;
            d.name = format!("{} ({n})", d.name);
        }
    }
    out
}

/// Where `r` is, seen from the main display `main`.
fn side(r: &RECT, main: &RECT) -> String {
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let (mx, my) = ((main.left + main.right) / 2, (main.top + main.bottom) / 2);
    let (dx, dy) = (cx - mx, cy - my);
    let s = if dx.abs() >= dy.abs() {
        if dx < 0 { "Left of the main display" } else { "Right of the main display" }
    } else if dy < 0 {
        "Above the main display"
    } else {
        "Below the main display"
    };
    crate::i18n::t(s).to_string()
}

fn gdi_name(monitor: isize) -> String {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: valid out-pointer sized as stated.
    let ok = unsafe {
        GetMonitorInfoW(windows::Win32::Graphics::Gdi::HMONITOR(monitor as *mut _), &mut mi.monitorInfo).as_bool()
    };
    if ok { utf16(&mi.szDevice) } else { String::new() }
}

fn utf16(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(buf.get(..len).unwrap_or(buf))
}

struct MonitorName {
    /// GDI name of the source, e.g. `\\.\DISPLAY1`.
    gdi: String,
    name: String,
    path: String,
    internal: bool,
}

/// Model names and device paths of the active displays.
fn monitor_names() -> Vec<MonitorName> {
    let mut out = Vec::new();
    // SAFETY: buffers sized by GetDisplayConfigBufferSizes; each info packet
    // carries its own size in its header.
    unsafe {
        // The displays can change between the two calls (one waking up after another):
        // then the buffers are too small, and Windows says to ask again.
        let mut paths = Vec::new();
        for _ in 0..3 {
            let (mut np, mut nm) = (0u32, 0u32);
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
                return out;
            }
            paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
            let got = QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut np,
                paths.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                None,
            );
            if got == ERROR_SUCCESS {
                paths.truncate(np as usize);
                break;
            }
            paths.clear();
            if got != ERROR_INSUFFICIENT_BUFFER {
                return out;
            }
        }
        for p in &paths {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: p.sourceInfo.adapterId,
                    id: p.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: p.targetInfo.adapterId,
                    id: p.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut target.header) != 0 {
                continue;
            }
            let gdi = utf16(&source.viewGdiDeviceName);
            // A mirrored source has several targets; the first one names it.
            if out.iter().any(|n: &MonitorName| n.gdi == gdi) {
                continue;
            }
            out.push(MonitorName {
                gdi,
                name: utf16(&target.monitorFriendlyDeviceName),
                path: utf16(&target.monitorDevicePath),
                internal: target.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
            });
        }
    }
    out
}

/// Which taskbars to show the widget on, given the setting and what's there.
/// Never none: if no chosen display is connected, the main taskbar.
pub fn pick<'a>(displays: &'a [Display], mode: crate::settings::Taskbars, chosen: &[String]) -> Vec<&'a Display> {
    use crate::settings::Taskbars;
    let picked: Vec<&Display> = match mode {
        Taskbars::Main => displays.iter().filter(|d| d.main).collect(),
        Taskbars::All => displays.iter().collect(),
        Taskbars::Chosen => displays.iter().filter(|d| chosen.contains(&d.id)).collect(),
    };
    if picked.is_empty() { displays.iter().filter(|d| d.main).take(1).collect() } else { picked }
}

/// [`pick`] while a display isn't known yet (it's waking up): its widget, of those `shown` now,
/// stays, and so do all of them until a chosen display is found, instead of going to the main
/// taskbar for a moment.
pub fn pick_settling<'a>(
    displays: &'a [Display],
    mode: crate::settings::Taskbars,
    chosen: &[String],
    shown: &[HWND],
) -> Vec<&'a Display> {
    let unknown = displays.iter().any(|d| !d.known);
    if mode == crate::settings::Taskbars::Chosen && unknown {
        let is_shown = |d: &&Display| shown.contains(&d.taskbar);
        let found = |d: &&Display| chosen.contains(&d.id) || (!d.known && is_shown(d));
        let picked: Vec<&Display> = displays.iter().filter(found).collect();
        let stay = if picked.is_empty() { displays.iter().filter(is_shown).collect() } else { picked };
        if !stay.is_empty() {
            return stay;
        }
    }
    pick(displays, mode, chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn knows_the_taskbar_edge() {
        let screen = rect(0, 0, 1920, 1080);
        assert_eq!(edge_in(&rect(0, 1032, 1920, 1080), &screen), Edge::Bottom);
        assert_eq!(edge_in(&rect(0, 0, 1920, 48), &screen), Edge::Top);
        assert_eq!(edge_in(&rect(0, 0, 48, 1080), &screen), Edge::Left);
        assert_eq!(edge_in(&rect(1872, 0, 1920, 1080), &screen), Edge::Right);
        // On a second display to the left.
        assert_eq!(edge_in(&rect(-1920, 0, -1872, 1080), &rect(-1920, 0, 0, 1080)), Edge::Left);
        // Popups go by the work area, not the widget's shape (a slim one is narrow).
        let slim = rect(1500, 1036, 1540, 1076);
        assert_eq!(popup_edge(&slim, &screen, &rect(0, 0, 1920, 1032)), Edge::Bottom);
        assert_eq!(popup_edge(&slim, &screen, &rect(48, 0, 1920, 1080)), Edge::Left);
        // An auto-hiding taskbar takes no room: the edge nearest to the widget.
        assert_eq!(popup_edge(&slim, &screen, &screen), Edge::Bottom);
        assert_eq!(popup_edge(&rect(1874, 800, 1918, 980), &screen, &screen), Edge::Right);
    }

    #[test]
    fn popups_open_from_the_taskbar() {
        let (w, h, m) = (300, 200, 12);
        // Bottom: right-aligned with the widget, at the work area's bottom.
        let work = rect(0, 0, 1920, 1032);
        assert_eq!(place(Edge::Bottom, &rect(1500, 1036, 1700, 1076), &work, w, h, m, false), (1400, 820));
        // Top: the same, at the work area's top; the tooltip right under the widget.
        let work = rect(0, 48, 1920, 1080);
        assert_eq!(place(Edge::Top, &rect(1500, 4, 1700, 44), &work, w, h, m, false), (1400, 60));
        assert_eq!(place(Edge::Top, &rect(1500, 4, 1700, 44), &work, w, h, m, true), (1400, 60));
        // Left: next to the taskbar, bottoms lined up with the widget.
        let work = rect(48, 0, 1920, 1080);
        assert_eq!(place(Edge::Left, &rect(2, 800, 46, 980), &work, w, h, m, false), (60, 780));
        // Right: the same from the other side; kept inside when the widget is low.
        let work = rect(0, 0, 1872, 1080);
        assert_eq!(place(Edge::Right, &rect(1874, 900, 1918, 1075), &work, w, h, m, false), (1560, 868));
        // Near the left end of a bottom taskbar: inside the work area.
        let work = rect(0, 0, 1920, 1032);
        assert_eq!(place(Edge::Bottom, &rect(0, 1036, 100, 1076), &work, w, h, m, false), (12, 820));
    }
    use crate::settings::Taskbars;

    fn display(id: &str, main: bool) -> Display {
        Display { id: id.into(), name: id.into(), detail: String::new(), main, taskbar: HWND::default(), known: true }
    }

    #[test]
    fn picks_taskbars() {
        let all = [display("a", true), display("b", false), display("c", false)];
        let ids = |v: Vec<&Display>| v.iter().map(|d| d.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(pick(&all, Taskbars::Main, &[])), ["a"]);
        assert_eq!(ids(pick(&all, Taskbars::All, &[])), ["a", "b", "c"]);
        assert_eq!(ids(pick(&all, Taskbars::Chosen, &["c".into()])), ["c"]);
        // A chosen display that isn't connected: back to the main taskbar.
        assert_eq!(ids(pick(&all, Taskbars::Chosen, &["gone".into()])), ["a"]);
    }

    #[test]
    fn a_display_waking_up_moves_no_widget() {
        let bar = |n: isize| HWND(n as *mut _);
        let at = |id: &str, main, known, n| Display { known, taskbar: bar(n), ..display(id, main) };
        let chosen = ["b".to_string(), "c".to_string()];
        let ids = |all: &[Display], shown: &[HWND]| -> Vec<String> {
            pick_settling(all, Taskbars::Chosen, &chosen, shown).iter().map(|d| d.id.clone()).collect()
        };
        // Known only by its GDI name so far: its widget stays, no other comes.
        let waking = [at("a", true, true, 1), at("DISPLAY2", false, false, 2)];
        assert_eq!(ids(&waking, &[bar(2)]), ["DISPLAY2"]);
        // A chosen one is there already, the other's widget stays.
        let both = [at("b", true, true, 1), at("DISPLAY3", false, false, 3)];
        assert_eq!(ids(&both, &[bar(1), bar(3)]), ["b", "DISPLAY3"]);
        // Shown on the main one meanwhile: until the chosen one is known.
        assert_eq!(ids(&waking, &[bar(1)]), ["a"]);
        assert_eq!(ids(&[at("a", true, true, 1), at("b", false, true, 2)], &[bar(1)]), ["b"]);
        // None shown yet: never none.
        assert_eq!(ids(&waking, &[]), ["a"]);
    }

    #[test]
    fn popups_beside_the_widget_and_in_a_small_work_area() {
        let (w, h, m) = (300, 200, 12);
        // The tooltip: right above, beside or below the widget, on each edge.
        let work = rect(0, 0, 1920, 1032);
        assert_eq!(place(Edge::Bottom, &rect(1500, 1036, 1700, 1076), &work, w, h, m, true), (1400, 820));
        let work = rect(48, 0, 1920, 1080);
        assert_eq!(place(Edge::Left, &rect(2, 800, 46, 980), &work, w, h, m, true), (60, 780));
        let work = rect(0, 0, 1872, 1080);
        assert_eq!(place(Edge::Right, &rect(1874, 900, 1918, 1075), &work, w, h, m, true), (1560, 868));
        // A work area smaller than the popup: its top left corner wins.
        let tiny = rect(0, 0, 100, 100);
        assert_eq!(place(Edge::Bottom, &rect(0, 100, 50, 140), &tiny, w, h, m, false), (12, 0));
        assert_eq!(place(Edge::Top, &rect(0, -40, 50, 0), &tiny, w, h, m, false), (12, 0));
        assert_eq!(place(Edge::Left, &rect(-40, 0, 0, 50), &tiny, w, h, m, false), (0, 12));
        assert_eq!(place(Edge::Right, &rect(100, 0, 140, 50), &tiny, w, h, m, false), (0, 12));
        // Taskbars at the top and right take their room from the work area.
        let screen = rect(0, 0, 1920, 1080);
        let anchor = rect(1500, 4, 1700, 44);
        assert_eq!(popup_edge(&anchor, &screen, &rect(0, 48, 1920, 1080)), Edge::Top);
        assert_eq!(popup_edge(&anchor, &screen, &rect(0, 0, 1872, 1080)), Edge::Right);
        // Auto-hiding at the top or the left.
        assert_eq!(popup_edge(&anchor, &screen, &screen), Edge::Top);
        assert_eq!(popup_edge(&rect(2, 500, 46, 700), &screen, &screen), Edge::Left);
        assert!(Edge::Left.vertical() && Edge::Right.vertical() && !Edge::Top.vertical() && !Edge::Bottom.vertical());
    }

    /// The real displays, read but not changed: whatever there is, a popup
    /// stays on one and every taskbar's display gets a name.
    #[test]
    fn reads_the_displays_there_are() {
        assert!(monitor_count() >= 1);
        let found = list();
        // The main taskbar first.
        assert!(found.iter().skip(1).all(|t| !t.main));
        for d in describe(&found) {
            assert!(!d.id.is_empty() && !d.name.is_empty() && !d.detail.is_empty(), "{d:?}");
        }
        let anchor = rect(1500, 1036, 1700, 1076);
        let (x, y) = popup(&anchor, 300, 200, 12, false);
        let (bx, by) = popup(&anchor, 300, 200, 12, true);
        assert!(x > -100_000 && y > -100_000 && bx > -100_000 && by > -100_000);
        // Without a widget: on the main display, which starts at 0, 0.
        let (corner, dpi) = main_corner();
        let (x, y) = popup(&corner, 300, 200, 12, false);
        assert!(x >= 0 && y >= 0 && x < corner.right && y < corner.bottom && dpi >= 96);
        // SAFETY: a plain query.
        let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        assert!(!gdi_name(monitor.0 as isize).is_empty());
        assert_eq!(gdi_name(0), "");
        // A strip along the bottom of the main display.
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: plain queries with a valid out-pointer.
        let desktop = unsafe {
            let _ = GetMonitorInfoW(monitor, &mut mi.monitorInfo);
            windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow()
        };
        let screen = mi.monitorInfo.rcMonitor;
        assert_eq!(edge(desktop, &rect(screen.left, screen.bottom - 48, screen.right, screen.bottom)), Edge::Bottom);
        // Taskbars on the same display twice: numbered; the second one says where it is.
        let main =
            Taskbar { hwnd: HWND::default(), main: true, monitor: monitor.0 as isize, bounds: rect(0, 0, 1920, 1080) };
        let other = Taskbar { main: false, bounds: rect(1920, 0, 3840, 1080), ..main };
        let unknown = Taskbar { main: false, monitor: 0, bounds: rect(0, 1080, 1920, 2160), ..main };
        let shown = describe(&[main, other, unknown]);
        assert!(shown[0].name.ends_with(" (1)") && shown[1].name.ends_with(" (2)"), "{shown:?}");
        assert!(shown[1].detail.ends_with("1920 × 1080") && shown[1].detail.len() > "1920 × 1080".len());
        // A display Windows doesn't know: no id, but a name.
        assert!(shown[2].id.is_empty() && !shown[2].name.is_empty());
        assert!(shown[2].detail.ends_with("1920 × 1080"));
    }

    #[test]
    fn reads_utf16_up_to_its_end() {
        let buf: Vec<u16> = "DISPLAY1\0junk".encode_utf16().collect();
        assert_eq!(utf16(&buf), "DISPLAY1");
        let full: Vec<u16> = "DISPLAY2".encode_utf16().collect();
        assert_eq!(utf16(&full), "DISPLAY2");
    }

    #[test]
    fn names_sides() {
        let main = RECT { left: 0, top: 0, right: 100, bottom: 100 };
        let at = |l, t| side(&RECT { left: l, top: t, right: l + 100, bottom: t + 100 }, &main);
        assert_eq!(at(100, 20), "Right of the main display");
        assert_eq!(at(-100, -20), "Left of the main display");
        assert_eq!(at(10, -100), "Above the main display");
        assert_eq!(at(0, 100), "Below the main display");
    }
}
