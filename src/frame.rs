//! What the drawn windows (the flyout, the bubble, the tooltip, the settings and
//! statistics windows) share around their drawing: their scale, the dark title bar,
//! round corners, where a window opens and the WM_PAINT handling.

use crate::gfx::{self, Canvas};
use crate::hits::Hit;
use crate::theme::Color;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, PAINTSTRUCT,
    RDW_ALLCHILDREN, RDW_INVALIDATE, RedrawWindow,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetClientRect, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, WINDOW_EX_STYLE, WINDOW_STYLE,
};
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

/// Draws every window of this thread again, with their children (the settings' text
/// fields): after the colours changed in a way their models don't show (a contrast theme).
pub fn repaint_all() {
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> BOOL {
        // SAFETY: a window of this thread, handed over by EnumThreadWindows.
        let _ = unsafe { RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN) };
        BOOL::from(true)
    }
    // SAFETY: the callback only marks the windows it's given to be drawn again.
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(0)) };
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

thread_local! {
    /// [`place`] is moving a window.
    static PLACING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Puts a window that opens at (`x`, `y`), `w` × `h` pixels: a size worked out for the display
/// it goes to. Coming from a display with another scaling, Windows suggests a size of its own
/// meanwhile (WM_DPICHANGED), scaled once more: [`take_suggested`] leaves that one out.
pub fn place(hwnd: HWND, (x, y): (i32, i32), (w, h): (i32, i32)) {
    PLACING.set(true);
    // SAFETY: our own window.
    let _ = unsafe { SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
    PLACING.set(false);
}

/// WM_DPICHANGED (`lp` is its lParam): the window takes the rectangle Windows suggests; none when
/// another program posted the message, or while [`place`] gives the window its size.
pub fn take_suggested(hwnd: HWND, lp: LPARAM) {
    if lp.0 == 0 || PLACING.get() {
        return;
    }
    // SAFETY: for WM_DPICHANGED, lParam (not null) points to the suggested window rectangle.
    let r = unsafe { &*(lp.0 as *const RECT) };
    // SAFETY: our own window.
    let _ = unsafe {
        SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE)
    };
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

/// The keyboard focus's ring around `hit`: a 2-DIP rounded outline just outside it,
/// in `color` (the palette's text colour, so it shows in light and dark). The
/// windows draw it after their content, and only once the keyboard was used.
pub fn focus_ring<A, T>(c: &Canvas, hit: &Hit<A, T>, color: Color) {
    if hit.w > 0.0 && hit.h > 0.0 {
        c.stroke_round_rect(hit.x - 1.0, hit.y - 1.0, hit.w + 2.0, hit.h + 2.0, 6.0, 2.0, color);
    }
}

/// Whether a WM_KEYDOWN (its lParam) is the key held down and repeating, not pressed.
pub fn key_repeats(lp: LPARAM) -> bool {
    lp.0 & (1 << 30) != 0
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

/// For tests: real windows that are never shown.
#[cfg(test)]
pub mod testing {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, IsWindowVisible, RegisterClassW, WINDOW_EX_STYLE,
        WINDOW_STYLE, WNDCLASSW,
    };
    use windows::core::{PCWSTR, w};

    /// The tests' own window class, with Windows' default handling of every message. Not
    /// the app's classes: tests check that without those, nothing is created or shown.
    pub fn class() -> PCWSTR {
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        let class = w!("Trayward.Test");
        REGISTERED.call_once(|| {
            // SAFETY: the class struct and its name live through the call; the procedure
            // is a plain extern "system" function.
            unsafe {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(plain),
                    hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                    lpszClassName: class,
                    ..Default::default()
                };
                RegisterClassW(&wc);
            }
        });
        class
    }

    unsafe extern "system" fn plain(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // SAFETY: the message as Windows sent it, to Windows' default procedure.
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    /// A window that's destroyed when the test ends, with the render target it was painted with.
    pub struct Gone(pub HWND);

    impl Drop for Gone {
        fn drop(&mut self) {
            // SAFETY: the window this test made, on this thread.
            let _ = unsafe { DestroyWindow(self.0) };
            crate::gfx::forget_hidden();
        }
    }

    /// A message-only window of the tests' class: it can't be shown at all.
    pub fn hidden() -> Gone {
        // SAFETY: plain window creation of a registered class, under the message-only parent.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class(),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                400,
                300,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        };
        Gone(hwnd.unwrap())
    }

    /// Whether the window is shown (it never should be in a test).
    pub fn shown(hwnd: HWND) -> bool {
        // SAFETY: plain query on a window of this test.
        unsafe { IsWindowVisible(hwnd) }.as_bool()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, WS_CAPTION, WS_EX_TOOLWINDOW, WS_OVERLAPPED, WS_POPUP, WS_SYSMENU,
    };
    use windows::core::w;

    /// On a real window, as the popups have it (never shown): round corners, a dark and a
    /// light title bar, its scale, and WM_PAINT with and without something to draw.
    #[test]
    fn a_window_gets_its_frame_and_is_painted_without_being_shown() {
        // SAFETY: plain window creation of the tests' class; without WS_VISIBLE it stays hidden.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                testing::class(),
                w!("Trayward test"),
                WS_POPUP,
                0,
                0,
                200,
                100,
                None,
                None,
                None,
                None,
            )
        };
        let window = testing::Gone(hwnd.unwrap());
        round_corners(window.0);
        set_dark(window.0, true);
        set_dark(window.0, false);
        assert!(scale_of(window.0) >= 1.0);
        paint_nothing(window.0);
        let mut drawn = false;
        paint(window.0, 1.5, crate::theme::palette(true).surface, |_| drawn = true);
        assert!(drawn);
        assert!(!testing::shown(window.0));
        // A message-only window too.
        let hidden = testing::hidden();
        paint_nothing(hidden.0);
        paint(hidden.0, 1.0, crate::theme::palette(false).window, |_| {});
        assert!(!testing::shown(hidden.0));
    }

    /// A window that opens on a display with another scaling gets the size worked out for it, not
    /// that size scaled once more. With displays of one scaling only, Windows suggests nothing:
    /// what's suggested is then handed over here. Smaller than any screen, which Windows would cut
    /// them to.
    #[test]
    fn a_window_opens_as_large_as_it_was_asked_to() {
        use windows::Win32::Foundation::{LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            DefWindowProcW, GWLP_WNDPROC, GetWindowRect, SendMessageW, SetWindowLongPtrW, WM_DPICHANGED,
            WM_WINDOWPOSCHANGED,
        };
        unsafe extern "system" fn suggests(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            let suggested = RECT { left: 0, top: 0, right: 480, bottom: 400 };
            match msg {
                WM_DPICHANGED => take_suggested(hwnd, lp),
                // While it's being placed, as Windows does on the way to another display.
                WM_WINDOWPOSCHANGED if PLACING.get() => take_suggested(hwnd, LPARAM(&raw const suggested as isize)),
                _ => {}
            }
            // SAFETY: the message as Windows sent it, to Windows' default procedure.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        let window = testing::hidden();
        let size = || {
            let mut r = RECT::default();
            // SAFETY: a plain query with a valid out-pointer.
            unsafe { GetWindowRect(window.0, &mut r) }.unwrap();
            (r.right - r.left, r.bottom - r.top)
        };
        // SAFETY: this test's own window gets a procedure of the right kind.
        unsafe { SetWindowLongPtrW(window.0, GWLP_WNDPROC, suggests as *const () as isize) };
        place(window.0, (10, 10), (600, 500));
        assert_eq!(size(), (600, 500));
        // Later (dragged to another display) it takes what's suggested; nothing from a message
        // another program made up.
        let suggested = RECT { left: 0, top: 0, right: 480, bottom: 400 };
        for lp in [0, &raw const suggested as isize] {
            // SAFETY: the rectangle lives through the call.
            unsafe { SendMessageW(window.0, WM_DPICHANGED, None, Some(LPARAM(lp))) };
            assert_eq!(size(), if lp == 0 { (600, 500) } else { (480, 400) });
        }
    }

    #[test]
    fn the_work_area_is_on_the_screen() {
        // The primary display has the point (0, 0).
        let work = work_area(&RECT { left: 0, top: 0, right: 10, bottom: 10 });
        assert!(work.right > work.left && work.bottom > work.top, "{work:?}");
        // SAFETY: plain queries.
        let (x, y, w, h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        assert!(work.left >= x && work.top >= y && work.right <= x + w && work.bottom <= y + h, "{work:?}");
        // Far off every display: the nearest one's.
        let far = work_area(&RECT { left: -100_000, top: -100_000, right: -99_990, bottom: -99_990 });
        assert!(far.right > far.left && far.left >= x && far.right <= x + w, "{far:?}");
    }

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
    fn the_focus_ring_is_drawn_just_outside_its_area() {
        let hit = Hit::new(10.0, 10.0, 20.0, 10.0, (), ());
        let white = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        let px = gfx::testing::offscreen(40, 30, 96.0, |c| focus_ring(c, &hit, white)).unwrap();
        let alpha = |x: usize, y: usize| px[(y * 40 + x) * 4 + 3];
        // Left of it and below it: the ring; inside it and further out: only the
        // almost transparent background.
        assert!(alpha(9, 15) > 2 && alpha(20, 20) > 2, "{} {}", alpha(9, 15), alpha(20, 20));
        assert_eq!((alpha(20, 15), alpha(5, 15), alpha(20, 25)), (2, 2, 2));
        // An area of no size (a row scrolled out of view) gets none.
        let gone = Hit { h: 0.0, ..hit };
        let px = gfx::testing::offscreen(40, 30, 96.0, |c| focus_ring(c, &gone, white)).unwrap();
        assert!(!gfx::testing::drew(&px));
        assert!(key_repeats(LPARAM(1 << 30)) && !key_repeats(LPARAM(1)));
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
