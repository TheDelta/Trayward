//! Screen readers (Narrator, NVDA) and other UI Automation clients. The flyout, the
//! settings and the statistics window draw everything themselves, so to UI Automation
//! each would be one empty pane: each answers WM_GETOBJECT ([`answer`]) with a provider
//! whose children are its clickable areas ([`Hit`]s, in layout order), with their names,
//! kinds, places and states.
//!
//! UI Automation calls the provider on threads of its own. It never touches a window's
//! state: after each paint the window publishes a snapshot of its areas ([`publish`])
//! into a mutex the provider reads, and what a client does (Invoke, Toggle, Select,
//! SetFocus) is posted to the window ([`WM_INVOKE`], [`WM_FOCUS`]) and done there as a
//! click or a key would. A child stands for an area of one generation of the snapshot:
//! once the window's areas are others (another page, a new list), it answers
//! `UIA_E_ELEMENTNOTAVAILABLE` instead of describing the wrong one.

#![allow(non_upper_case_globals, reason = "UI Automation's constants, matched by their names")]

use crate::hits::{Desc, Hit, Kind};
use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect, ScreenToClient};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{BOOL, BSTR, ComObject, Error, HRESULT, IUnknown, IUnknownImpl, PCWSTR, Result, implement};

/// Posted to a window by a client's Invoke (or Toggle, Select, Expand): wParam the
/// area's index, lParam the generation it was of. The window does what a click does.
pub const WM_INVOKE: u32 = WM_APP + 0x60;
/// Posted by a client's SetFocus: the keyboard's focus goes to the area (as with Tab).
pub const WM_FOCUS: u32 = WM_APP + 0x61;

/// One area, as a screen reader sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub desc: Desc,
    /// What it does, written out: the same area in the next layout has the same key.
    pub key: String,
    /// Where it is in the window's client area, in pixels: left, top, width, height.
    pub rect: [i32; 4],
    /// Scrolled out of view, or of no size.
    pub hidden: bool,
}

/// The nodes for `hits` at `scale` pixels per DIP. `scroll` says how far an area is
/// scrolled up (DIPs: the statistics window's page), `view` how high the window's
/// visible part is (DIPs): an area outside it is hidden.
pub fn nodes<A: std::fmt::Debug, T>(
    hits: &[Hit<A, T>],
    scale: f32,
    scroll: impl Fn(&Hit<A, T>) -> f32,
    view: f32,
) -> Vec<Node> {
    let px = |v: f32| (v * scale).round() as i32;
    hits.iter()
        .map(|h| {
            let top = h.y - scroll(h);
            let mut desc = h.desc.clone();
            // Nothing to call it by (data without a title): what's said about it.
            if desc.name.is_empty() {
                desc.name = std::mem::take(&mut desc.help);
            }
            Node {
                desc,
                key: format!("{:?}", h.action),
                rect: [px(h.x), px(top), px(h.w), px(h.h)],
                hidden: h.w <= 0.0 || h.h <= 0.0 || top + h.h <= 0.0 || top >= view,
            }
        })
        .collect()
}

/// What a window's snapshot is: shared by its providers (any thread) and the window (its own).
#[derive(Default)]
struct Tree {
    /// The window, as a number (a handle isn't `Send`).
    hwnd: isize,
    /// Counts up whenever the areas are others: children of another generation are gone.
    generation: u32,
    nodes: Vec<Node>,
    /// The keyboard's focus, an index into `nodes`.
    focus: Option<usize>,
    /// The window has the keyboard focus (as of the last snapshot).
    active: bool,
    /// The window is gone.
    gone: bool,
}

impl Tree {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }
}

type Shared = Arc<Mutex<Tree>>;

/// The snapshot, even after a thread panicked holding it (nothing in it can be half-written).
fn lock(tree: &Shared) -> MutexGuard<'_, Tree> {
    tree.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A window a client has asked about: its snapshot and its root provider.
struct Window {
    hwnd: HWND,
    tree: Shared,
    /// Kept as the object, not an interface: the children hold it, and they must be `Send` and
    /// `Sync` (UI Automation calls them on its own threads).
    root: ComObject<Root>,
    /// Published at least once since the client asked.
    published: bool,
}

thread_local! {
    /// The windows of this (the UI) thread clients have asked about.
    static WINDOWS: RefCell<Vec<Window>> = const { RefCell::new(Vec::new()) };
}

/// Handles WM_GETOBJECT: the window's provider when UI Automation asks for it, else
/// `None` (the default handling answers).
pub fn answer(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if lp.0 as i32 != UiaRootObjectId {
        return None;
    }
    let (root, new): (IRawElementProviderSimple, bool) = WINDOWS.with(|w| {
        let mut list = w.borrow_mut();
        if let Some(found) = list.iter().find(|x| x.hwnd == hwnd) {
            return (found.root.to_interface(), false);
        }
        let tree: Shared = Arc::new(Mutex::new(Tree { hwnd: hwnd.0 as isize, ..Tree::default() }));
        let root = ComObject::new(Root { tree: tree.clone() });
        let simple = root.to_interface();
        list.push(Window { hwnd, tree, root, published: false });
        (simple, true)
    });
    if new {
        // Painted, it publishes what's in it.
        // SAFETY: our own window.
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
    // SAFETY: answering WM_GETOBJECT with our provider, as documented.
    Some(unsafe { UiaReturnRawElementProvider(hwnd, wp, lp, &root) })
}

/// Handles WM_DESTROY: the window's providers answer that it's gone, and UI Automation
/// lets go of them.
pub fn forget(hwnd: HWND) {
    let gone = WINDOWS.with(|w| {
        let mut list = w.borrow_mut();
        let i = list.iter().position(|x| x.hwnd == hwnd)?;
        Some(list.swap_remove(i))
    });
    if let Some(window) = gone {
        lock(&window.tree).gone = true;
        // SAFETY: the documented calls when a window with a provider goes away.
        unsafe {
            let _ = UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None);
            let _ = UiaDisconnectProvider(&window.root.to_interface::<IRawElementProviderSimple>());
        }
    }
}

/// What changed from one snapshot to the next.
#[derive(Debug, Default, PartialEq)]
struct Changes {
    /// Other areas: a new generation.
    others: bool,
    /// Areas (of the same generation) whose state changed: a switch, a choice, a list opened.
    states: Vec<usize>,
}

fn changes(old: &[Node], new: &[Node]) -> Changes {
    let same = old.len() == new.len() && old.iter().zip(new).all(|(a, b)| a.key == b.key && a.desc.kind == b.desc.kind);
    if !same {
        return Changes { others: true, states: Vec::new() };
    }
    let states = old.iter().zip(new).enumerate().filter(|(_, (a, b))| a.desc.state != b.desc.state).map(|(i, _)| i);
    Changes { others: false, states: states.collect() }
}

/// After a paint: the window's areas as they are now, and the keyboard's focus. Made
/// (`nodes`) only once a client has asked about the window. Raises the events clients
/// follow: the focus moved, the areas changed, a switch or choice changed.
pub fn publish(hwnd: HWND, nodes: impl FnOnce() -> Vec<Node>, focus: Option<usize>) {
    let Some((tree, root, first)) = WINDOWS.with(|w| {
        let mut list = w.borrow_mut();
        let window = list.iter_mut().find(|x| x.hwnd == hwnd)?;
        let first = !std::mem::replace(&mut window.published, true);
        Some((window.tree.clone(), window.root.clone(), first))
    }) else {
        return;
    };
    let nodes = nodes();
    let focus = focus.filter(|&i| i < nodes.len());
    // SAFETY: plain query on this (the window's) thread.
    let active = unsafe { GetFocus() } == hwnd;
    let (changes, generation, old_states, moved) = {
        let mut t = lock(&tree);
        let changes = changes(&t.nodes, &nodes);
        if changes.others {
            t.generation = t.generation.wrapping_add(1);
        }
        let old_states: Vec<Option<bool>> =
            changes.states.iter().map(|&i| t.nodes.get(i).and_then(|n| n.desc.state)).collect();
        let moved = first || changes.others || t.focus != focus || (active && !t.active);
        (t.nodes, t.focus, t.active) = (nodes, focus, active);
        (changes, t.generation, old_states, moved)
    };
    // SAFETY: plain query.
    if !unsafe { UiaClientsAreListening() }.as_bool() {
        return;
    }
    let child = |index: usize| -> IRawElementProviderSimple {
        Child { tree: tree.clone(), root: root.clone(), index, generation }.into()
    };
    let root: IRawElementProviderSimple = root.to_interface();
    // SAFETY: raising events with our own providers; failures only mean nobody hears them.
    unsafe {
        if changes.others {
            let _ =
                UiaRaiseStructureChangedEvent(&root, StructureChangeType_ChildrenInvalidated, std::ptr::null_mut(), 0);
        }
        let t = lock(&tree);
        let states: Vec<(usize, Kind, Option<bool>, Option<bool>)> = changes
            .states
            .iter()
            .zip(old_states)
            .filter_map(|(&i, old)| t.nodes.get(i).map(|n| (i, n.desc.kind, old, n.desc.state)))
            .collect();
        drop(t);
        for (i, kind, old, new) in states {
            let element = child(i);
            match kind {
                Kind::Switch => {
                    let (old, new) = (VARIANT::from(toggle(old).0), VARIANT::from(toggle(new).0));
                    let _ =
                        UiaRaiseAutomationPropertyChangedEvent(&element, UIA_ToggleToggleStatePropertyId, &old, &new);
                }
                Kind::Select => {
                    let (old, new) = (VARIANT::from(expand(old).0), VARIANT::from(expand(new).0));
                    let id = UIA_ExpandCollapseExpandCollapseStatePropertyId;
                    let _ = UiaRaiseAutomationPropertyChangedEvent(&element, id, &old, &new);
                }
                Kind::Choice | Kind::Tab | Kind::Item if new == Some(true) => {
                    let _ = UiaRaiseAutomationEvent(&element, UIA_SelectionItem_ElementSelectedEventId);
                }
                _ => {}
            }
        }
        if let (true, true, Some(i)) = (moved, active, focus) {
            let _ = UiaRaiseAutomationEvent(&child(i), UIA_AutomationFocusChangedEventId);
        }
    }
}

/// A posted [`WM_INVOKE`] or [`WM_FOCUS`]: the area's index, and its key, while the
/// snapshot it was of is the window's last one. The window checks the key against its
/// own areas (it may have laid out again since it published).
pub fn posted(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> Option<(usize, String)> {
    let tree = WINDOWS.with(|w| w.borrow().iter().find(|x| x.hwnd == hwnd).map(|x| x.tree.clone()))?;
    let t = lock(&tree);
    let node = t.nodes.get(wp.0).filter(|_| lp.0 as u32 == t.generation && !t.gone)?;
    Some((wp.0, node.key.clone()))
}

/// Whether `action` is the one a node's `key` was made from.
pub fn same<A: std::fmt::Debug>(action: &A, key: &str) -> bool {
    format!("{action:?}") == key
}

/// What a client gets for an area that's gone.
fn not_available() -> Error {
    Error::from(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

/// What a client gets for something an area doesn't do.
fn invalid() -> Error {
    Error::from(HRESULT(UIA_E_INVALIDOPERATION as i32))
}

/// "Nothing" to a client, where an element or a value may be missing.
fn none<T>() -> Result<T> {
    Err(Error::empty())
}

fn control_type(kind: Kind) -> UIA_CONTROLTYPE_ID {
    match kind {
        Kind::Button => UIA_ButtonControlTypeId,
        Kind::Switch => UIA_CheckBoxControlTypeId,
        Kind::Choice => UIA_RadioButtonControlTypeId,
        Kind::Tab => UIA_TabItemControlTypeId,
        Kind::Row | Kind::Item => UIA_ListItemControlTypeId,
        Kind::Select => UIA_ComboBoxControlTypeId,
        Kind::Link => UIA_HyperlinkControlTypeId,
        Kind::Info => UIA_TextControlTypeId,
    }
}

fn toggle(state: Option<bool>) -> ToggleState {
    if state == Some(true) { ToggleState_On } else { ToggleState_Off }
}

fn expand(state: Option<bool>) -> ExpandCollapseState {
    if state == Some(true) { ExpandCollapseState_Expanded } else { ExpandCollapseState_Collapsed }
}

/// The window's own element: its areas are its children.
#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IRawElementProviderFragmentRoot)]
struct Root {
    tree: Shared,
}

impl Root_Impl {
    fn child(&self, index: usize) -> Result<IRawElementProviderFragment> {
        let t = lock(&self.tree);
        if t.gone || index >= t.nodes.len() {
            return none();
        }
        let generation = t.generation;
        drop(t);
        Ok(Child { tree: self.tree.clone(), root: self.to_object(), index, generation }.into())
    }
}

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        none()
    }

    /// The window's own properties (its title, a pane) come from its host provider.
    fn GetPropertyValue(&self, _: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(VARIANT::default())
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        let hwnd = lock(&self.tree).hwnd();
        // SAFETY: a plain call for our own window (any thread may make it).
        unsafe { UiaHostProviderFromHwnd(hwnd) }
    }
}

impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let n = lock(&self.tree).nodes.len();
        match direction {
            NavigateDirection_FirstChild if n > 0 => self.child(0),
            NavigateDirection_LastChild if n > 0 => self.child(n - 1),
            _ => none(),
        }
    }

    /// The host provider gives the window's.
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    /// The host provider gives the window's.
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(UiaRect::default())
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.to_interface())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let t = lock(&self.tree);
        let mut p = POINT { x: x as i32, y: y as i32 };
        // SAFETY: a plain query about our own window (any thread may make it).
        let _ = unsafe { ScreenToClient(t.hwnd(), &mut p) };
        // Of several, the one laid out first (buttons before the row they sit on).
        let found = t.nodes.iter().position(|n| {
            let [l, top, w, h] = n.rect;
            !n.hidden && p.x >= l && p.x < l + w && p.y >= top && p.y < top + h
        });
        drop(t);
        match found {
            Some(i) => self.child(i),
            None => Ok(self.to_interface()),
        }
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let focus = lock(&self.tree).focus;
        focus.map_or_else(none, |i| self.child(i))
    }
}

/// One area of one generation of the window's snapshot.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IInvokeProvider,
    IToggleProvider,
    ISelectionItemProvider,
    IValueProvider,
    IExpandCollapseProvider
)]
struct Child {
    tree: Shared,
    root: ComObject<Root>,
    index: usize,
    generation: u32,
}

impl Child_Impl {
    /// Its node now, unless it's gone.
    fn node(&self) -> Result<Node> {
        let t = lock(&self.tree);
        match t.nodes.get(self.index) {
            Some(n) if !t.gone && t.generation == self.generation => Ok(n.clone()),
            _ => Err(not_available()),
        }
    }

    /// Another area of the same generation, if there is one.
    fn sibling(&self, index: Option<usize>) -> Result<IRawElementProviderFragment> {
        let Some(index) = index.filter(|&i| i < lock(&self.tree).nodes.len()) else { return none() };
        Ok(Child { tree: self.tree.clone(), root: self.root.clone(), index, generation: self.generation }.into())
    }

    /// Posts `msg` about this area to the window.
    fn post(&self, msg: u32) -> Result<()> {
        let node = self.node()?;
        if node.desc.kind == Kind::Info && msg == WM_INVOKE {
            return Err(invalid());
        }
        let hwnd = lock(&self.tree).hwnd();
        // SAFETY: posting to our own window; the message only carries numbers.
        unsafe { PostMessageW(Some(hwnd), msg, WPARAM(self.index), LPARAM(self.generation as isize)) }
    }
}

impl IRawElementProviderSimple_Impl for Child_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let d = self.node()?.desc;
        let has = match pattern {
            UIA_InvokePatternId => d.kind != Kind::Info,
            UIA_TogglePatternId => d.kind == Kind::Switch,
            UIA_SelectionItemPatternId => matches!(d.kind, Kind::Choice | Kind::Tab | Kind::Item),
            UIA_ValuePatternId => !d.value.is_empty(),
            UIA_ExpandCollapsePatternId => d.kind == Kind::Select,
            _ => false,
        };
        if !has {
            return none();
        }
        Ok(match pattern {
            UIA_InvokePatternId => self.to_interface::<IInvokeProvider>().into(),
            UIA_TogglePatternId => self.to_interface::<IToggleProvider>().into(),
            UIA_SelectionItemPatternId => self.to_interface::<ISelectionItemProvider>().into(),
            UIA_ValuePatternId => self.to_interface::<IValueProvider>().into(),
            _ => self.to_interface::<IExpandCollapseProvider>().into(),
        })
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let n = self.node()?;
        let focused = {
            let t = lock(&self.tree);
            t.focus == Some(self.index)
        };
        let d = &n.desc;
        Ok(match property {
            UIA_ControlTypePropertyId => VARIANT::from(control_type(d.kind).0),
            UIA_NamePropertyId => VARIANT::from(d.name.as_str()),
            UIA_HelpTextPropertyId if !d.help.is_empty() => VARIANT::from(d.help.as_str()),
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(d.kind != Kind::Info),
            UIA_HasKeyboardFocusPropertyId => VARIANT::from(focused),
            UIA_IsEnabledPropertyId => VARIANT::from(true),
            UIA_IsOffscreenPropertyId => VARIANT::from(n.hidden),
            _ => VARIANT::default(),
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        none()
    }
}

impl IRawElementProviderFragment_Impl for Child_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        self.node()?;
        match direction {
            NavigateDirection_Parent => Ok(self.root.to_interface()),
            NavigateDirection_NextSibling => self.sibling(self.index.checked_add(1)),
            NavigateDirection_PreviousSibling => self.sibling(self.index.checked_sub(1)),
            _ => none(),
        }
    }

    /// Unique in the window: its generation and index, after the window's own.
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        self.node()?;
        let id = [UiaAppendRuntimeId as i32, self.generation as i32, self.index as i32];
        // SAFETY: a vector of three 4-byte integers, filled within its bounds; UI Automation frees it.
        unsafe {
            let array = SafeArrayCreateVector(VT_I4, 0, id.len() as u32);
            if array.is_null() {
                return Err(Error::from(windows::Win32::Foundation::E_OUTOFMEMORY));
            }
            for (i, v) in id.iter().enumerate() {
                SafeArrayPutElement(array, &(i as i32), (v as *const i32).cast())?;
            }
            Ok(array)
        }
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let [l, top, w, h] = self.node()?.rect;
        let hwnd = lock(&self.tree).hwnd();
        let mut origin = POINT::default();
        // SAFETY: a plain query about our own window (any thread may make it).
        let _ = unsafe { ClientToScreen(hwnd, &mut origin) };
        Ok(UiaRect {
            left: f64::from(origin.x + l),
            top: f64::from(origin.y + top),
            width: f64::from(w),
            height: f64::from(h),
        })
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        if self.node()?.desc.kind == Kind::Info {
            return Err(invalid());
        }
        self.post(WM_FOCUS)
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.root.to_interface())
    }
}

impl IInvokeProvider_Impl for Child_Impl {
    fn Invoke(&self) -> Result<()> {
        self.post(WM_INVOKE)
    }
}

impl IToggleProvider_Impl for Child_Impl {
    fn Toggle(&self) -> Result<()> {
        self.post(WM_INVOKE)
    }

    fn ToggleState(&self) -> Result<ToggleState> {
        Ok(toggle(self.node()?.desc.state))
    }
}

impl ISelectionItemProvider_Impl for Child_Impl {
    fn Select(&self) -> Result<()> {
        if self.node()?.desc.state == Some(true) { Ok(()) } else { self.post(WM_INVOKE) }
    }

    fn AddToSelection(&self) -> Result<()> {
        self.Select()
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        Err(invalid())
    }

    fn IsSelected(&self) -> Result<BOOL> {
        Ok(BOOL::from(self.node()?.desc.state == Some(true)))
    }

    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        none()
    }
}

impl IValueProvider_Impl for Child_Impl {
    fn SetValue(&self, _: &PCWSTR) -> Result<()> {
        Err(invalid())
    }

    fn Value(&self) -> Result<BSTR> {
        Ok(BSTR::from(self.node()?.desc.value.as_str()))
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        Ok(BOOL::from(true))
    }
}

impl IExpandCollapseProvider_Impl for Child_Impl {
    fn Expand(&self) -> Result<()> {
        if self.node()?.desc.state == Some(true) { Ok(()) } else { self.post(WM_INVOKE) }
    }

    fn Collapse(&self) -> Result<()> {
        if self.node()?.desc.state == Some(true) { self.post(WM_INVOKE) } else { Ok(()) }
    }

    fn ExpandCollapseState(&self) -> Result<ExpandCollapseState> {
        Ok(expand(self.node()?.desc.state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, OBJID_CLIENT,
        PM_REMOVE, PeekMessageW, PostThreadMessageW, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_GETOBJECT,
        WM_QUIT, WNDCLASSW, WS_POPUP,
    };
    use windows::core::Interface;
    use windows::core::w;

    #[derive(Clone, Debug, PartialEq)]
    enum Act {
        Save,
        Dark(bool),
        Row(u8),
        Tip,
    }

    fn hit(x: f32, y: f32, action: Act, name: &str, kind: Kind, state: Option<bool>, scrolls: bool) -> Hit<Act, bool> {
        let mut h = Hit::new(x, y, 40.0, 20.0, action, scrolls).named(name);
        (h.desc.kind, h.desc.state) = (kind, state);
        h
    }

    /// A button, two choices, a row scrolled with the page, an area with a tooltip.
    fn sample() -> Vec<Hit<Act, bool>> {
        let mut row = hit(10.0, 300.0, Act::Row(1), "", Kind::Row, None, true);
        row.desc.help = "Fix the cart".into();
        vec![
            hit(10.0, 10.0, Act::Save, "Save", Kind::Button, None, false),
            hit(60.0, 10.0, Act::Dark(true), "Dark (Theme)", Kind::Choice, Some(true), false),
            hit(110.0, 10.0, Act::Dark(false), "Light (Theme)", Kind::Choice, Some(false), false),
            row,
            hit(10.0, 40.0, Act::Tip, "Monday", Kind::Info, None, false),
        ]
    }

    fn scrolled(h: &Hit<Act, bool>) -> f32 {
        if h.tag { 250.0 } else { 0.0 }
    }

    #[test]
    fn the_areas_are_in_pixels_where_they_are_scrolled_to() {
        let n = nodes(&sample(), 1.5, scrolled, 100.0);
        assert_eq!(n.len(), 5);
        // At 150 %: DIPs times 1.5, rounded.
        assert_eq!(n[0].rect, [15, 15, 60, 30]);
        assert_eq!((n[0].desc.name.as_str(), n[0].key.as_str(), n[0].hidden), ("Save", "Save", false));
        assert_eq!(n[1].key, "Dark(true)");
        // The row, scrolled up by 250 DIPs: at 50, in view.
        assert_eq!(n[3].rect, [15, 75, 60, 30]);
        assert!(!n[3].hidden);
        // Without a name of its own, it's called what's said about it.
        assert_eq!((n[3].desc.name.as_str(), n[3].desc.help.as_str()), ("Fix the cart", ""));
        // Scrolled less, below the view; scrolled more, above it: hidden.
        assert!(nodes(&sample(), 1.0, |h| if h.tag { 100.0 } else { 0.0 }, 100.0)[3].hidden);
        assert!(nodes(&sample(), 1.0, |h| if h.tag { 400.0 } else { 0.0 }, 100.0)[3].hidden);
        // Of no size (a flyout's row scrolled out of view): hidden.
        let mut gone = sample();
        gone[0].h = 0.0;
        assert!(nodes(&gone, 1.0, |_| 0.0, f32::INFINITY)[0].hidden);
    }

    #[test]
    fn a_new_generation_only_when_the_areas_are_others() {
        let old = nodes(&sample(), 1.0, |_| 0.0, 1000.0);
        // Moved (scrolled) and renamed: the same areas.
        let mut moved = sample();
        moved[0].y += 30.0;
        moved[3].desc.name = "Fix the cart · 3 prompts".into();
        assert_eq!(changes(&old, &nodes(&moved, 1.0, |_| 0.0, 1000.0)), Changes::default());
        // Another choice chosen: the same areas, two states changed.
        let mut chosen = sample();
        (chosen[1].desc.state, chosen[2].desc.state) = (Some(false), Some(true));
        assert_eq!(changes(&old, &nodes(&chosen, 1.0, |_| 0.0, 1000.0)), Changes { others: false, states: vec![1, 2] });
        // An area more, one less, or another in its place: others.
        let mut more = sample();
        more.push(hit(0.0, 0.0, Act::Save, "Save", Kind::Button, None, false));
        let fewer = &sample()[..4];
        let mut other = sample();
        other[3].action = Act::Row(2);
        for new in [more.as_slice(), fewer, other.as_slice()] {
            assert!(changes(&old, &nodes(new, 1.0, |_| 0.0, 1000.0)).others);
        }
        assert!(same(&Act::Row(1), "Row(1)") && !same(&Act::Row(1), "Row(2)"));
    }

    struct Window(HWND);

    impl Drop for Window {
        fn drop(&mut self) {
            forget(self.0);
            // SAFETY: the window this test made, on this thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// A message-only window of a system class, on this thread, that a client has asked about.
    fn asked() -> Window {
        // SAFETY: plain window creation of a system class, under the message-only parent.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        };
        let window = Window(hwnd.unwrap());
        // Asked for something else: not ours to answer. For the provider: answered.
        assert!(answer(window.0, WPARAM(0), LPARAM(OBJID_CLIENT.0 as isize)).is_none());
        assert!(answer(window.0, WPARAM(0), LPARAM(UiaRootObjectId as isize)).is_some());
        window
    }

    fn root_of(hwnd: HWND) -> IRawElementProviderSimple {
        WINDOWS.with(|w| w.borrow().iter().find(|x| x.hwnd == hwnd).map(|x| x.root.to_interface())).unwrap()
    }

    fn generation_of(hwnd: HWND) -> u32 {
        let tree = WINDOWS.with(|w| w.borrow().iter().find(|x| x.hwnd == hwnd).map(|x| x.tree.clone())).unwrap();
        lock(&tree).generation
    }

    fn simple(e: &IRawElementProviderFragment) -> IRawElementProviderSimple {
        e.cast().unwrap()
    }

    fn property(e: &IRawElementProviderFragment, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        // SAFETY: a call on our own provider.
        unsafe { simple(e).GetPropertyValue(id) }
    }

    fn name(e: &IRawElementProviderFragment) -> String {
        let v = property(e, UIA_NamePropertyId).unwrap();
        assert_eq!(v.vt(), windows::Win32::System::Variant::VT_BSTR);
        // SAFETY: a text, as just checked.
        unsafe { v.Anonymous.Anonymous.Anonymous.bstrVal.display().to_string() }
    }

    fn control(e: &IRawElementProviderFragment) -> i32 {
        i32::try_from(&property(e, UIA_ControlTypePropertyId).unwrap()).unwrap()
    }

    fn flag(e: &IRawElementProviderFragment, id: UIA_PROPERTY_ID) -> bool {
        bool::try_from(&property(e, id).unwrap()).unwrap()
    }

    fn pattern<I: Interface>(e: &IRawElementProviderFragment, id: UIA_PATTERN_ID) -> Result<I> {
        // SAFETY: a call on our own provider.
        unsafe { simple(e).GetPatternProvider(id) }?.cast()
    }

    /// The message the provider posted to `hwnd`, if any: its id and wParam (and lParam).
    fn taken(hwnd: HWND) -> Option<(u32, usize, isize)> {
        let mut msg = MSG::default();
        // SAFETY: reading this thread's own queue.
        let got = unsafe { PeekMessageW(&mut msg, Some(hwnd), WM_INVOKE, WM_FOCUS, PM_REMOVE) }.as_bool();
        got.then_some((msg.message, msg.wParam.0, msg.lParam.0))
    }

    #[test]
    fn the_provider_describes_each_area_and_posts_what_a_client_does() {
        let window = asked();
        let hwnd = window.0;
        publish(hwnd, || nodes(&sample(), 1.0, scrolled, 100.0), Some(1));
        let root = root_of(hwnd);
        let frag: IRawElementProviderFragment = root.cast().unwrap();
        let root_frag: IRawElementProviderFragmentRoot = root.cast().unwrap();
        // SAFETY: calls on our own providers, as UI Automation makes them.
        unsafe {
            assert_eq!(root.ProviderOptions().unwrap(), ProviderOptions_ServerSideProvider);
            assert!(root.HostRawElementProvider().is_ok());
            assert!(frag.GetRuntimeId().unwrap().is_null(), "the host's");
            // The children, in layout order, there and back.
            let first = frag.Navigate(NavigateDirection_FirstChild).unwrap();
            assert_eq!(name(&first), "Save");
            let second = first.Navigate(NavigateDirection_NextSibling).unwrap();
            assert_eq!(name(&second), "Dark (Theme)");
            assert_eq!(name(&second.Navigate(NavigateDirection_PreviousSibling).unwrap()), "Save");
            assert!(first.Navigate(NavigateDirection_PreviousSibling).is_err());
            let last = frag.Navigate(NavigateDirection_LastChild).unwrap();
            assert_eq!(name(&last), "Monday");
            assert!(last.Navigate(NavigateDirection_NextSibling).is_err());
            assert!(first.Navigate(NavigateDirection_FirstChild).is_err());
            let parent = first.Navigate(NavigateDirection_Parent).unwrap();
            assert!(parent.Navigate(NavigateDirection_FirstChild).is_ok());
            assert!(first.FragmentRoot().is_ok());
            // What each is.
            assert_eq!(control(&first), UIA_ButtonControlTypeId.0);
            assert_eq!(control(&second), UIA_RadioButtonControlTypeId.0);
            assert_eq!(control(&last), UIA_TextControlTypeId.0);
            assert!(flag(&first, UIA_IsKeyboardFocusablePropertyId));
            assert!(!flag(&last, UIA_IsKeyboardFocusablePropertyId));
            assert!(flag(&second, UIA_HasKeyboardFocusPropertyId) && !flag(&first, UIA_HasKeyboardFocusPropertyId));
            assert!(!flag(&first, UIA_IsOffscreenPropertyId));
            assert!(property(&first, UIA_AutomationIdPropertyId).unwrap().is_empty());
            // Where: client pixels from the window's place on the screen.
            let mut origin = POINT::default();
            let _ = ClientToScreen(hwnd, &mut origin);
            let (ox, oy) = (f64::from(origin.x), f64::from(origin.y));
            let r = first.BoundingRectangle().unwrap();
            assert_eq!((r.left, r.top, r.width, r.height), (ox + 10.0, oy + 10.0, 40.0, 20.0));
            let row = last.Navigate(NavigateDirection_PreviousSibling).unwrap();
            assert_eq!(row.BoundingRectangle().unwrap().top, oy + 50.0, "scrolled up by 250");
            // The one at a point, and the focused one.
            assert_eq!(name(&root_frag.ElementProviderFromPoint(ox + 70.0, oy + 15.0).unwrap()), "Dark (Theme)");
            let nothing = root_frag.ElementProviderFromPoint(ox + 500.0, oy + 500.0).unwrap();
            assert!(nothing.Navigate(NavigateDirection_FirstChild).is_ok(), "the window itself");
            assert_eq!(name(&root_frag.GetFocus().unwrap()), "Dark (Theme)");
            // Each its id: the window's, then its generation and index.
            let id = second.GetRuntimeId().unwrap();
            let mut parts = [0i32; 3];
            for (i, v) in parts.iter_mut().enumerate() {
                SafeArrayGetElement(id, &(i as i32), (v as *mut i32).cast()).unwrap();
            }
            let _ = SafeArrayDestroy(id);
            assert_eq!(parts, [UiaAppendRuntimeId as i32, generation_of(hwnd) as i32, 1]);

            // What each can do.
            assert!(pattern::<IInvokeProvider>(&last, UIA_InvokePatternId).is_err(), "a tooltip only");
            assert!(pattern::<IToggleProvider>(&first, UIA_TogglePatternId).is_err());
            let choice: ISelectionItemProvider = pattern(&second, UIA_SelectionItemPatternId).unwrap();
            assert!(choice.IsSelected().unwrap().as_bool());
            assert!(choice.SelectionContainer().is_err());
            assert!(choice.RemoveFromSelection().is_err());
            // Chosen already: choosing it does nothing.
            choice.Select().unwrap();
            assert_eq!(taken(hwnd), None);
            // Invoke posts the area and its generation to the window, which takes it while
            // the snapshot is its last.
            let invoke: IInvokeProvider = pattern(&first, UIA_InvokePatternId).unwrap();
            invoke.Invoke().unwrap();
            let (msg, wp, lp) = taken(hwnd).unwrap();
            assert_eq!((msg, wp), (WM_INVOKE, 0));
            assert_eq!(posted(hwnd, WPARAM(wp), LPARAM(lp)), Some((0, "Save".to_string())));
            assert_eq!(posted(hwnd, WPARAM(9), LPARAM(lp)), None, "no such area");
            assert_eq!(posted(hwnd, WPARAM(wp), LPARAM(lp + 1)), None, "another generation");
            first.SetFocus().unwrap();
            assert_eq!(taken(hwnd).map(|(m, w, _)| (m, w)), Some((WM_FOCUS, 0)));
            assert!(last.SetFocus().is_err(), "the keyboard passes it by");
            assert!(last.Navigate(NavigateDirection_Parent).is_ok());

            // The same areas again, another choice chosen: the elements stay.
            let mut chosen = sample();
            (chosen[1].desc.state, chosen[2].desc.state) = (Some(false), Some(true));
            publish(hwnd, || nodes(&chosen, 1.0, scrolled, 100.0), None);
            assert!(!choice.IsSelected().unwrap().as_bool());
            assert!(root_frag.GetFocus().is_err(), "no focus");
            // Other areas: the old elements are gone.
            publish(hwnd, || nodes(&sample()[..2], 1.0, scrolled, 100.0), None);
            let err = choice.IsSelected().unwrap_err();
            assert_eq!(err.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
            assert_eq!(property(&first, UIA_NamePropertyId).err().map(|e| e.code()), Some(err.code()));
            assert!(invoke.Invoke().is_err());
            assert_eq!(taken(hwnd), None);
            assert_eq!(name(&frag.Navigate(NavigateDirection_LastChild).unwrap()), "Dark (Theme)");
        }
        // The window gone: its provider answers nothing more.
        forget(hwnd);
        // SAFETY: a call on our own provider.
        unsafe {
            assert!(frag.Navigate(NavigateDirection_FirstChild).is_err());
        }
        assert_eq!(posted(hwnd, WPARAM(0), LPARAM(0)), None);
    }

    #[test]
    fn switches_and_lists_say_how_they_stand() {
        let window = asked();
        let hwnd = window.0;
        let mut select = hit(0.0, 0.0, Act::Save, "Language", Kind::Select, Some(false), false);
        select.desc.value = "English".into();
        let hits = vec![
            hit(0.0, 30.0, Act::Dark(true), "Start with Windows", Kind::Switch, Some(true), false),
            select,
            hit(0.0, 60.0, Act::Row(1), "Help (Language)", Kind::Link, None, false),
        ];
        publish(hwnd, || nodes(&hits, 1.0, |_| 0.0, 1000.0), None);
        let frag: IRawElementProviderFragment = root_of(hwnd).cast().unwrap();
        // SAFETY: calls on our own providers, as UI Automation makes them.
        unsafe {
            let switch = frag.Navigate(NavigateDirection_FirstChild).unwrap();
            let list = switch.Navigate(NavigateDirection_NextSibling).unwrap();
            let link = list.Navigate(NavigateDirection_NextSibling).unwrap();
            assert_eq!(control(&switch), UIA_CheckBoxControlTypeId.0);
            assert_eq!(control(&list), UIA_ComboBoxControlTypeId.0);
            assert_eq!(control(&link), UIA_HyperlinkControlTypeId.0);
            let toggle: IToggleProvider = pattern(&switch, UIA_TogglePatternId).unwrap();
            assert_eq!(toggle.ToggleState().unwrap(), ToggleState_On);
            toggle.Toggle().unwrap();
            assert_eq!(taken(hwnd).map(|(m, w, _)| (m, w)), Some((WM_INVOKE, 0)));
            let value: IValueProvider = pattern(&list, UIA_ValuePatternId).unwrap();
            assert_eq!(value.Value().unwrap().display().to_string(), "English");
            assert!(value.IsReadOnly().unwrap().as_bool());
            assert!(value.SetValue(PCWSTR::null()).is_err());
            let open: IExpandCollapseProvider = pattern(&list, UIA_ExpandCollapsePatternId).unwrap();
            assert_eq!(open.ExpandCollapseState().unwrap(), ExpandCollapseState_Collapsed);
            // Closed: collapsing does nothing, expanding clicks it.
            open.Collapse().unwrap();
            assert_eq!(taken(hwnd), None);
            open.Expand().unwrap();
            assert_eq!(taken(hwnd).map(|(m, w, _)| (m, w)), Some((WM_INVOKE, 1)));
            assert!(pattern::<IValueProvider>(&switch, UIA_ValuePatternId).is_err());
            assert!(pattern::<IToggleProvider>(&link, UIA_TogglePatternId).is_err());
            assert!(pattern::<IInvokeProvider>(&link, UIA_InvokePatternId).is_ok());
        }
    }

    /// What the window of the test below was asked to do: the index of the area invoked, plus one.
    static INVOKED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn test_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_GETOBJECT {
            if let Some(answered) = answer(hwnd, wp, lp) {
                // As the windows do when they paint.
                publish(hwnd, || nodes(&sample(), 1.0, scrolled, 100.0), Some(0));
                return answered;
            }
        }
        if msg == WM_INVOKE {
            if let Some((i, _)) = posted(hwnd, wp, lp) {
                INVOKED.store(i + 1, Ordering::SeqCst);
            }
            return LRESULT(0);
        }
        // SAFETY: default handling.
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    /// A client (as Narrator is) finds the areas through UI Automation and invokes one:
    /// the window, on a thread of its own that handles its messages, is told.
    #[test]
    fn a_client_finds_the_areas_and_invokes_one() {
        let (sent, made) = std::sync::mpsc::channel();
        let pump = std::thread::spawn(move || {
            // SAFETY: a window of this test's class on this thread, and its messages until WM_QUIT.
            unsafe {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(test_proc),
                    lpszClassName: w!("Trayward.A11yTest"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let hwnd = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("Trayward.A11yTest"),
                    w!("Trayward test"),
                    // No title bar: its children are the window's own.
                    WS_POPUP,
                    0,
                    0,
                    300,
                    200,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                sent.send((hwnd.0 as isize, GetCurrentThreadId())).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
                forget(hwnd);
                let _ = DestroyWindow(hwnd);
            }
        });
        let (window, thread) = made.recv().unwrap();
        let hwnd = HWND(window as *mut _);
        // SAFETY: COM on this test's thread, then calls on the objects UI Automation gives.
        let names = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
            let element = uia.ElementFromHandle(hwnd).unwrap();
            let children = element.FindAll(TreeScope_Children, &uia.CreateTrueCondition().unwrap()).unwrap();
            let mut names = Vec::new();
            for i in 0..children.Length().unwrap() {
                names.push(children.GetElement(i).unwrap().CurrentName().unwrap().display().to_string());
            }
            let save = children.GetElement(0).unwrap();
            assert_eq!(save.CurrentControlType().unwrap(), UIA_ButtonControlTypeId);
            let invoke: IUIAutomationInvokePattern = save.GetCurrentPatternAs(UIA_InvokePatternId).unwrap();
            invoke.Invoke().unwrap();
            names
        };
        assert_eq!(names, ["Save", "Dark (Theme)", "Light (Theme)", "Fix the cart", "Monday"]);
        // The window does it when it gets to its messages.
        let deadline = Instant::now() + Duration::from_secs(5);
        while INVOKED.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(INVOKED.load(Ordering::SeqCst), 1);
        // SAFETY: ending the thread's loop.
        unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        pump.join().unwrap();
    }
}
