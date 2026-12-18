//! Bringing a window to the front on X11 (Linux Mint's Cinnamon, Xfce, MATE, GNOME on Xorg):
//! the window manager's list of windows (`_NET_CLIENT_LIST`), each window's process
//! (`_NET_WM_PID`), and the request a pager sends to activate one (`_NET_ACTIVE_WINDOW`), all
//! from the EWMH standard every current window manager follows. Through the system's libX11,
//! loaded when it's needed: no build dependency, and nothing happens where it isn't there.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_uchar, c_ulong, c_void};
use trayward_core::os::library::Library;

type Display = c_void;
type Window = c_ulong;
type Atom = c_ulong;

/// `XA_WINDOW` and `XA_CARDINAL`, the types of the two properties read.
const XA_WINDOW: Atom = 33;
const XA_CARDINAL: Atom = 6;
const CLIENT_MESSAGE: c_int = 33;
/// `SubstructureRedirectMask | SubstructureNotifyMask`: how EWMH asks for a root message.
const ROOT_MASK: c_long = (1 << 20) | (1 << 19);
/// The request comes from a pager or task bar, as a click on its button would (EWMH).
const SOURCE_PAGER: c_long = 2;

/// `XClientMessageEvent`, as Xlib lays it out.
#[repr(C)]
#[derive(Clone, Copy)]
struct ClientMessage {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    message_type: Atom,
    format: c_int,
    data: [c_long; 5],
}

/// `XEvent`: any event, 24 longs long.
#[repr(C)]
union Event {
    client: ClientMessage,
    pad: [c_long; 24],
}

type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
type CloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
type DefaultRoot = unsafe extern "C" fn(*mut Display) -> Window;
type InternAtom = unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom;
type GetProperty = unsafe extern "C" fn(
    *mut Display,
    Window,
    Atom,
    c_long,
    c_long,
    c_int,
    Atom,
    *mut Atom,
    *mut c_int,
    *mut c_ulong,
    *mut c_ulong,
    *mut *mut c_uchar,
) -> c_int;
type Free = unsafe extern "C" fn(*mut c_void) -> c_int;
type SendEvent = unsafe extern "C" fn(*mut Display, Window, c_int, c_long, *mut Event) -> c_int;
type Flush = unsafe extern "C" fn(*mut Display) -> c_int;
/// An X error handler: what Xlib calls on an error the server sends back.
type ErrorHandler = unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int;
type SetErrorHandler = unsafe extern "C" fn(Option<ErrorHandler>) -> Option<ErrorHandler>;

/// Ignores an X error: a window that closed between reading the list and asking about it says
/// `BadWindow`, and Xlib's own handler would end the whole program over it.
unsafe extern "C" fn ignore_error(_: *mut Display, _: *mut c_void) -> c_int {
    0
}

/// Xlib's functions used here, from the loaded library (which outlives them: `_lib`).
struct Xlib {
    open: OpenDisplay,
    close: CloseDisplay,
    root: DefaultRoot,
    atom: InternAtom,
    property: GetProperty,
    free: Free,
    send: SendEvent,
    flush: Flush,
    _lib: Library,
}

impl Xlib {
    fn load() -> Option<Xlib> {
        let lib = Library::load("libX11.so.6")?;
        // SAFETY: each symbol is Xlib's function of that name, given its documented C type.
        unsafe {
            let set_handler = std::mem::transmute::<*const (), SetErrorHandler>(lib.symbol("XSetErrorHandler")?);
            // Process-wide, set before any display is opened here; GTK's windows run in their own
            // program (`trayward-gtk`), so nothing else in this one has a handler of its own.
            set_handler(Some(ignore_error));
            Some(Xlib {
                open: std::mem::transmute::<*const (), OpenDisplay>(lib.symbol("XOpenDisplay")?),
                close: std::mem::transmute::<*const (), CloseDisplay>(lib.symbol("XCloseDisplay")?),
                root: std::mem::transmute::<*const (), DefaultRoot>(lib.symbol("XDefaultRootWindow")?),
                atom: std::mem::transmute::<*const (), InternAtom>(lib.symbol("XInternAtom")?),
                property: std::mem::transmute::<*const (), GetProperty>(lib.symbol("XGetWindowProperty")?),
                free: std::mem::transmute::<*const (), Free>(lib.symbol("XFree")?),
                send: std::mem::transmute::<*const (), SendEvent>(lib.symbol("XSendEvent")?),
                flush: std::mem::transmute::<*const (), Flush>(lib.symbol("XFlush")?),
                _lib: lib,
            })
        }
    }
}

/// A connection to the X server named by `$DISPLAY`, closed when dropped.
struct Connection {
    x: Xlib,
    display: *mut Display,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: the display was opened by `open` and isn't used after this.
        unsafe { (self.x.close)(self.display) };
    }
}

impl Connection {
    fn open() -> Option<Connection> {
        let x = Xlib::load()?;
        // SAFETY: a null name means `$DISPLAY`; the result is checked before it's used.
        let display = unsafe { (x.open)(std::ptr::null()) };
        (!display.is_null()).then_some(Connection { x, display })
    }

    fn root(&self) -> Window {
        // SAFETY: an open display.
        unsafe { (self.x.root)(self.display) }
    }

    fn atom(&self, name: &std::ffi::CStr) -> Atom {
        // SAFETY: an open display and a nul-terminated name; only an existing atom is asked for.
        unsafe { (self.x.atom)(self.display, name.as_ptr(), 1) }
    }

    /// A property of 32-bit items (Xlib hands them over as longs), as numbers.
    fn longs(&self, window: Window, property: Atom, kind: Atom) -> Vec<c_ulong> {
        let (mut actual, mut format, mut count, mut after) = (0, 0, 0, 0);
        let mut data: *mut c_uchar = std::ptr::null_mut();
        // SAFETY: an open display; every out pointer is a local that lives through the call.
        let status = unsafe {
            (self.x.property)(
                self.display,
                window,
                property,
                0,
                4096,
                0,
                kind,
                &mut actual,
                &mut format,
                &mut count,
                &mut after,
                &mut data,
            )
        };
        if data.is_null() {
            return Vec::new();
        }
        let items = if status == 0 && actual == kind && format == 32 {
            // SAFETY: Xlib returned `count` items of format 32, which it stores as longs.
            unsafe { std::slice::from_raw_parts(data.cast::<c_ulong>(), count as usize) }.to_vec()
        } else {
            Vec::new()
        };
        // SAFETY: the data Xlib allocated for us, freed once and not used after.
        unsafe { (self.x.free)(data.cast()) };
        items
    }

    /// Asks the window manager to activate `window` (switching to its desktop, restoring it).
    fn activate(&self, window: Window) -> bool {
        let root = self.root();
        let mut event = Event { pad: [0; 24] };
        event.client = ClientMessage {
            kind: CLIENT_MESSAGE,
            serial: 0,
            send_event: 1,
            display: self.display,
            window,
            message_type: self.atom(c"_NET_ACTIVE_WINDOW"),
            format: 32,
            data: [SOURCE_PAGER, 0, 0, 0, 0],
        };
        // SAFETY: an open display and an event laid out as Xlib's, alive through the calls.
        unsafe {
            let sent = (self.x.send)(self.display, root, 0, ROOT_MASK, &mut event);
            (self.x.flush)(self.display);
            sent != 0
        }
    }
}

/// Brings to the front the window of the first of `pids` that has one; whether one was found.
pub fn raise(pids: &[u32]) -> bool {
    let Some(x) = Connection::open() else { return false };
    let root = x.root();
    let (list, pid) = (x.atom(c"_NET_CLIENT_LIST"), x.atom(c"_NET_WM_PID"));
    if list == 0 || pid == 0 {
        return false;
    }
    let windows: Vec<(u32, Window)> = x
        .longs(root, list, XA_WINDOW)
        .into_iter()
        .filter_map(|w| Some((u32::try_from(*x.longs(w, pid, XA_CARDINAL).first()?).ok()?, w)))
        .collect();
    match pick(&windows, pids) {
        Some(w) => x.activate(w),
        None => false,
    }
}

/// The window of the first of `pids` (nearest first) that has one: the first such window in
/// the window manager's list, which is the order they were opened in.
fn pick(windows: &[(u32, Window)], pids: &[u32]) -> Option<Window> {
    let mut first: HashMap<u32, Window> = HashMap::new();
    for &(pid, w) in windows {
        first.entry(pid).or_insert(w);
    }
    pids.iter().find_map(|p| first.get(p).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_process_with_a_window_wins() {
        let windows = [(500, 11), (40, 12), (40, 13), (7, 14)];
        // The session's own process has none; its terminal (40) has two: the first.
        assert_eq!(pick(&windows, &[900, 40, 7]), Some(12));
        assert_eq!(pick(&windows, &[900, 7, 40]), Some(14));
        assert_eq!(pick(&windows, &[900, 901]), None);
        assert_eq!(pick(&[], &[40]), None);
    }

    #[test]
    fn the_event_is_laid_out_as_xlib_expects() {
        // Xlib's XEvent is 24 longs; its client message's data starts after 7 fields.
        assert_eq!(std::mem::size_of::<Event>(), 24 * std::mem::size_of::<c_long>());
        assert_eq!(std::mem::offset_of!(ClientMessage, data), 56);
    }
}
