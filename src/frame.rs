//! What the drawn windows (the flyout, the bubble, the tooltip, the settings and
//! statistics windows) share around their drawing: their scale, the dark title bar,
//! round corners, where a window opens and the WM_PAINT handling.

use crate::gfx::{self, Canvas};
use crate::theme::Color;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, PAINTSTRUCT,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::core::BOOL;

/// Pixels per DIP at `dpi`; never below 1.
pub fn scale(dpi: u32) -> f32 {
    dpi.max(96) as f32 / 96.0
}

/// Pixels per DIP of the window `hwnd`, at the DPI of its display.
pub fn scale_of(hwnd: HWND) -> f32 {
    // SAFETY: plain query on our own window.
    scale(unsafe { GetDpiForWindow(hwnd) })
}

/// Dark or light title bar and frame, to go with the window's colours.
pub fn set_dark(hwnd: HWND, dark: bool) {
    let dark = BOOL::from(dark);
    // SAFETY: attribute value of the documented size; our own window.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<BOOL>() as u32,
        )
    };
}

/// Round corners for a popup, as Windows 11 gives its own.
pub fn round_corners(hwnd: HWND) {
    let round = DWMWCP_ROUND;
    // SAFETY: attribute value of the documented size; our own window.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            std::mem::size_of_val(&round) as u32,
        )
    };
}

/// The work area (the display without the taskbar) of the monitor `anchor` is on, or
/// nearest to.
pub fn work_area(anchor: &RECT) -> RECT {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: plain query with a valid out-pointer.
    let _ = unsafe { GetMonitorInfoW(MonitorFromRect(anchor, MONITOR_DEFAULTTONEAREST), &mut mi) };
    mi.rcWork
}

/// The size in pixels of a window with `style` (no extended style) whose client area
/// is `w` × `h` DIPs at `dpi`: the client area, its title bar and borders.
pub fn outer_size(w: f32, h: f32, dpi: u32, style: WINDOW_STYLE) -> (i32, i32) {
    let s = dpi as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (w * s).ceil() as i32, bottom: (h * s).ceil() as i32 };
    // SAFETY: valid rectangle.
    let _ = unsafe { AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi) };
    (r.right - r.left, r.bottom - r.top)
}

/// Where a window `w` × `h` (pixels) goes to sit in the middle of `work`. On a work area
/// smaller than the window, its top left corner stays inside: the title bar stays on the
/// screen.
pub fn centred(work: &RECT, w: i32, h: i32) -> (i32, i32) {
    let x = (work.left + ((work.right - work.left) - w) / 2).max(work.left);
    let y = (work.top + ((work.bottom - work.top) - h) / 2).max(work.top);
    (x, y)
}

/// Handles WM_PAINT: fills the client area with `background` and draws on it, at
/// `scale` pixels per DIP.
pub fn paint(hwnd: HWND, scale: f32, background: Color, draw: impl FnOnce(&Canvas)) {
    // SAFETY: BeginPaint/EndPaint pair on our own window.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let _ = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let _ = gfx::paint_window(hwnd, rc.right, rc.bottom, 96.0 * scale, background, draw);
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Handles WM_PAINT with nothing to show (yet): the window counts as painted.
pub fn paint_nothing(hwnd: HWND) {
    // SAFETY: BeginPaint/EndPaint pair on our own window.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let _ = BeginPaint(hwnd, &mut ps);
        let _ = EndPaint(hwnd, &ps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_OVERLAPPED, WS_SYSMENU};

    #[test]
    fn the_scale_follows_the_dpi_and_is_never_below_one() {
        assert_eq!(scale(96), 1.0);
        assert_eq!(scale(144), 1.5);
        assert_eq!(scale(192), 2.0);
        // No DPI (a window that isn't there): 1.
        assert_eq!(scale(0), 1.0);
        assert_eq!(scale_of(HWND::default()), 1.0);
    }

    #[test]
    fn a_window_is_centred_in_the_work_area() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        assert_eq!(centred(&work, 800, 600), (560, 220));
        // On a second display, left of the first and with its taskbar at the top.
        let work = RECT { left: -1280, top: 48, right: 0, bottom: 1024 };
        assert_eq!(centred(&work, 400, 300), (-840, 386));
    }

    #[test]
    fn a_window_too_big_for_the_work_area_keeps_its_title_bar_on_the_screen() {
        let work = RECT { left: 100, top: 50, right: 900, bottom: 650 };
        assert_eq!(centred(&work, 1000, 800), (100, 50));
        // Too wide only: still centred top to bottom.
        assert_eq!(centred(&work, 1000, 400), (100, 150));
    }

    #[test]
    fn the_outer_size_adds_the_title_bar_and_borders() {
        let style = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0);
        let (w, h) = outer_size(400.0, 300.0, 96, style);
        assert!(w >= 400 && h > 300, "{w} × {h}");
        // At 150 %: the client area is 1.5 times as big (rounded up), and so is the frame.
        let (w2, h2) = outer_size(400.5, 300.0, 144, style);
        assert!(w2 >= 601 && h2 > 450 && h2 > h, "{w2} × {h2}");
    }
}
