//! The tray icon over the session's D-Bus: a StatusNotifierItem (`org.kde.StatusNotifierItem`,
//! which KDE Plasma, Cinnamon, Xfce, Budgie, Waybar and GNOME's AppIndicator extension
//! show) with its menu as `com.canonical.dbusmenu`. It answers what the tray asks (the
//! icon, the tooltip, the menu) from the current [`View`], says when something changed,
//! and hands the menu's clicks to the app as [`Action`]s.

use crate::icon;
use crate::view::{Action, Entry, View};
use dbus::arg::{Append, Arg, ArgType, IterAppend, PropMap, RefArg, Variant};
use dbus::blocking::LocalConnection;
use dbus::channel::{MatchingReceiver, Sender};
use dbus::message::{MatchRule, MessageType};
use dbus::{Message, MethodErr, Path, Signature};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// How wide the label can get, so the panel doesn't move as its numbers change.
const LABEL_GUIDE: &str = "100% 100%";

/// A pixmap as the item sends it: width, height, ARGB pixels.
type Pixmap = (i32, i32, Vec<u8>);

/// One of dbusmenu's `EventGroup`: the item, the event, its data, when.
type MenuEvent = (i32, String, Variant<Box<dyn RefArg>>, u32);

/// What the tray shows, and the clicks not handled yet.
pub struct Tray {
    view: View,
    pixmaps: Vec<Pixmap>,
    /// The menu's layout number, raised with every change.
    revision: u32,
    clicks: Vec<Action>,
}

impl Tray {
    fn new(view: View) -> Tray {
        let pixmaps = pixmaps(&view);
        Tray { view, pixmaps, revision: 1, clicks: Vec::new() }
    }

    /// The answer to a method call, if it's one for the item or its menu.
    fn answer(&mut self, msg: &Message) -> Message {
        let (path, interface, member) = (msg.path(), msg.interface(), msg.member());
        let path = path.as_deref().unwrap_or_default();
        let interface = interface.as_deref().unwrap_or_default();
        let member = member.as_deref().unwrap_or_default();
        let answer = match (interface, member) {
            (INTROSPECTABLE, "Introspect") => Ok(msg.method_return().append1(introspect(path))),
            (PROPERTIES, "GetAll") => msg
                .read1::<&str>()
                .map_err(|e| MethodErr::invalid_arg(&e.to_string()))
                .map(|i| msg.method_return().append1(self.properties(path, i))),
            (PROPERTIES, "Get") => {
                msg.read2::<&str, &str>().map_err(|e| MethodErr::invalid_arg(&e.to_string())).and_then(|(i, name)| {
                    let mut all = self.properties(path, i);
                    let value = all.remove(name).ok_or_else(|| MethodErr::no_property(&name))?;
                    Ok(msg.method_return().append1(value))
                })
            }
            (PROPERTIES, "Set") => Err(MethodErr::ro_property(&member)),
            // A click on the icon: the menu opens on its own (ItemIsMenu).
            (ITEM, "Activate" | "SecondaryActivate" | "ContextMenu" | "Scroll" | "ProvideXdgActivationToken") => {
                Ok(msg.method_return())
            }
            (MENU, _) if path == MENU_PATH => self.menu_call(msg, member),
            _ => Err(MethodErr::no_method(&member)),
        };
        answer.unwrap_or_else(|e| e.to_message(msg))
    }

    /// The properties of the object at `path` for `interface`.
    fn properties(&self, path: &str, interface: &str) -> PropMap {
        let mut p = PropMap::new();
        let mut put = |name: &str, value: Box<dyn RefArg>| {
            p.insert(name.to_string(), Variant(value));
        };
        match (path, interface) {
            (ITEM_PATH, ITEM) => {
                put("Category", Box::new("ApplicationStatus".to_string()));
                put("Id", Box::new("trayward".to_string()));
                put("Title", Box::new("Trayward".to_string()));
                put("Status", Box::new(self.status().to_string()));
                put("WindowId", Box::new(0i32));
                put("IconName", Box::<String>::default());
                put("IconThemePath", Box::<String>::default());
                put("IconPixmap", Box::new(self.pixmaps.clone()));
                put("OverlayIconName", Box::<String>::default());
                put("OverlayIconPixmap", Box::<Vec<Pixmap>>::default());
                // Standing out is the tray's: the same bars.
                put("AttentionIconName", Box::<String>::default());
                put("AttentionIconPixmap", Box::new(self.pixmaps.clone()));
                put("AttentionMovieName", Box::<String>::default());
                put("ToolTip", Box::new(self.tooltip()));
                put("ItemIsMenu", Box::new(true));
                put("Menu", Box::new(Path::from(MENU_PATH)));
                put("XAyatanaLabel", Box::new(clean(&self.view.label)));
                put("XAyatanaLabelGuide", Box::new(LABEL_GUIDE.to_string()));
            }
            (MENU_PATH, MENU) => {
                put("Version", Box::new(3u32));
                put("TextDirection", Box::new("ltr".to_string()));
                put("Status", Box::new("normal".to_string()));
                put("IconThemePath", Box::<Vec<String>>::default());
            }
            _ => {}
        }
        p
    }

    fn status(&self) -> &'static str {
        if self.view.attention { "NeedsAttention" } else { "Active" }
    }

    /// `(icon name, icon pixmaps, title, text)`.
    fn tooltip(&self) -> (String, Vec<Pixmap>, String, String) {
        (String::new(), Vec::new(), "Trayward".to_string(), clean(&self.view.tooltip.join("\n")))
    }

    /// A call of `com.canonical.dbusmenu`.
    fn menu_call(&mut self, msg: &Message, member: &str) -> Result<Message, MethodErr> {
        let bad = |e: dbus::arg::TypeMismatchError| MethodErr::invalid_arg(&e.to_string());
        match member {
            "GetLayout" => {
                let (parent, _depth, names) = msg.read3::<i32, i32, Vec<String>>().map_err(bad)?;
                let layout = self.layout(parent, &names).ok_or_else(|| MethodErr::invalid_arg(&parent))?;
                Ok(msg.method_return().append2(self.revision, layout))
            }
            "GetGroupProperties" => {
                let (ids, names) = msg.read2::<Vec<i32>, Vec<String>>().map_err(bad)?;
                let all: Vec<i32> = (1..=self.view.menu.len() as i32).collect();
                let ids = if ids.is_empty() { all } else { ids };
                let found: Vec<(i32, PropMap)> =
                    ids.into_iter().filter_map(|id| Some((id, self.item_properties(id, &names)?))).collect();
                Ok(msg.method_return().append1(found))
            }
            "GetProperty" => {
                let (id, name) = msg.read2::<i32, String>().map_err(bad)?;
                let mut props = self.item_properties(id, &[]).ok_or_else(|| MethodErr::invalid_arg(&id))?;
                let value = props.remove(&name).ok_or_else(|| MethodErr::no_property(&name))?;
                Ok(msg.method_return().append1(value))
            }
            "Event" => {
                let (id, event) = msg.read2::<i32, &str>().map_err(bad)?;
                self.event(id, event);
                Ok(msg.method_return())
            }
            "EventGroup" => {
                let events: Vec<MenuEvent> = msg.read1().map_err(bad)?;
                for (id, event, _, _) in &events {
                    self.event(*id, event);
                }
                Ok(msg.method_return().append1(Vec::<i32>::new()))
            }
            "AboutToShow" => Ok(msg.method_return().append1(false)),
            "AboutToShowGroup" => Ok(msg.method_return().append2(Vec::<i32>::new(), Vec::<i32>::new())),
            _ => Err(MethodErr::no_method(&member)),
        }
    }

    /// A click (`clicked`) on the menu's item `id`.
    fn event(&mut self, id: i32, event: &str) {
        if event != "clicked" {
            return;
        }
        let entry = usize::try_from(id - 1).ok().and_then(|i| self.view.menu.get(i));
        if let Some(Entry::Action(_, action) | Entry::Toggle(_, action, _)) = entry {
            self.clicks.push(action.clone());
        }
    }

    /// The menu from item `parent` down (0: the whole menu).
    fn layout(&self, parent: i32, names: &[String]) -> Option<Layout> {
        let children = if parent == 0 {
            (1..=self.view.menu.len() as i32)
                .filter_map(|id| Some(Layout { id, props: self.item_properties(id, names)?, children: Vec::new() }))
                .collect()
        } else {
            Vec::new()
        };
        let props = if parent == 0 {
            let mut p = PropMap::new();
            p.insert("children-display".into(), Variant(Box::new("submenu".to_string())));
            p
        } else {
            self.item_properties(parent, names)?
        };
        Some(Layout { id: parent, props, children })
    }

    /// The properties of menu item `id` (all of them, or only `names`).
    fn item_properties(&self, id: i32, names: &[String]) -> Option<PropMap> {
        let entry = self.view.menu.get(usize::try_from(id - 1).ok()?)?;
        let mut p = PropMap::new();
        let mut put = |name: &str, value: Box<dyn RefArg>| {
            if names.is_empty() || names.iter().any(|n| n == name) {
                p.insert(name.to_string(), Variant(value));
            }
        };
        match entry {
            Entry::Separator => put("type", Box::new("separator".to_string())),
            Entry::Info(text) => {
                put("label", Box::new(label(text)));
                put("enabled", Box::new(false));
            }
            Entry::Action(text, _) => put("label", Box::new(label(text))),
            Entry::Toggle(text, _, on) => {
                put("label", Box::new(label(text)));
                put("toggle-type", Box::new("checkmark".to_string()));
                put("toggle-state", Box::new(i32::from(*on)));
            }
        }
        Some(p)
    }
}

/// The pixmaps of the view's bars, at every size.
fn pixmaps(view: &View) -> Vec<Pixmap> {
    icon::SIZES.iter().map(|&s| (s, s, icon::draw(s, view.bars))).collect()
}

/// Text as D-Bus takes it: no NUL.
fn clean(text: &str) -> String {
    text.replace('\0', "")
}

/// A menu item's label: dbusmenu reads `_` as the mark of an access key; `__` is one `_`.
fn label(text: &str) -> String {
    clean(text).replace('_', "__")
}

/// A menu item and the items under it: dbusmenu's `(ia{sv}av)`, each child in a variant.
struct Layout {
    id: i32,
    props: PropMap,
    children: Vec<Layout>,
}

impl Arg for Layout {
    const ARG_TYPE: ArgType = ArgType::Struct;
    fn signature() -> Signature<'static> {
        Signature::from("(ia{sv}av)")
    }
}

impl Append for Layout {
    fn append_by_ref(&self, i: &mut IterAppend) {
        i.append_struct(|s| {
            s.append(self.id);
            self.props.append_by_ref(s);
            s.append_array(&Signature::from("v"), |a| {
                for child in &self.children {
                    a.append_variant(&Layout::signature(), |v| child.append_by_ref(v));
                }
            });
        });
    }
}

/// What the object at `path` offers, for tools and trays that look.
fn introspect(path: &str) -> String {
    let body = match path {
        ITEM_PATH => {
            r#"<interface name="org.kde.StatusNotifierItem">
<property name="Category" type="s" access="read"/><property name="Id" type="s" access="read"/>
<property name="Title" type="s" access="read"/><property name="Status" type="s" access="read"/>
<property name="WindowId" type="i" access="read"/><property name="IconName" type="s" access="read"/>
<property name="IconThemePath" type="s" access="read"/><property name="IconPixmap" type="a(iiay)" access="read"/>
<property name="OverlayIconName" type="s" access="read"/><property name="OverlayIconPixmap" type="a(iiay)" access="read"/>
<property name="AttentionIconName" type="s" access="read"/><property name="AttentionIconPixmap" type="a(iiay)" access="read"/>
<property name="AttentionMovieName" type="s" access="read"/><property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
<property name="ItemIsMenu" type="b" access="read"/><property name="Menu" type="o" access="read"/>
<property name="XAyatanaLabel" type="s" access="read"/><property name="XAyatanaLabelGuide" type="s" access="read"/>
<method name="Activate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
<method name="SecondaryActivate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
<method name="ContextMenu"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
<method name="Scroll"><arg name="delta" type="i" direction="in"/><arg name="orientation" type="s" direction="in"/></method>
<signal name="NewTitle"/><signal name="NewIcon"/><signal name="NewAttentionIcon"/><signal name="NewOverlayIcon"/>
<signal name="NewToolTip"/><signal name="NewStatus"><arg name="status" type="s"/></signal>
<signal name="XAyatanaNewLabel"><arg name="label" type="s"/><arg name="guide" type="s"/></signal>
</interface>"#
        }
        MENU_PATH => {
            r#"<interface name="com.canonical.dbusmenu">
<property name="Version" type="u" access="read"/><property name="TextDirection" type="s" access="read"/>
<property name="Status" type="s" access="read"/><property name="IconThemePath" type="as" access="read"/>
<method name="GetLayout"><arg type="i" name="parentId" direction="in"/><arg type="i" name="recursionDepth" direction="in"/>
<arg type="as" name="propertyNames" direction="in"/><arg type="u" name="revision" direction="out"/>
<arg type="(ia{sv}av)" name="layout" direction="out"/></method>
<method name="GetGroupProperties"><arg type="ai" name="ids" direction="in"/><arg type="as" name="propertyNames" direction="in"/>
<arg type="a(ia{sv})" name="properties" direction="out"/></method>
<method name="GetProperty"><arg type="i" name="id" direction="in"/><arg type="s" name="name" direction="in"/>
<arg type="v" name="value" direction="out"/></method>
<method name="Event"><arg type="i" name="id" direction="in"/><arg type="s" name="eventId" direction="in"/>
<arg type="v" name="data" direction="in"/><arg type="u" name="timestamp" direction="in"/></method>
<method name="EventGroup"><arg type="a(isvu)" name="events" direction="in"/><arg type="ai" name="idErrors" direction="out"/></method>
<method name="AboutToShow"><arg type="i" name="id" direction="in"/><arg type="b" name="needUpdate" direction="out"/></method>
<method name="AboutToShowGroup"><arg type="ai" name="ids" direction="in"/><arg type="ai" name="updatesNeeded" direction="out"/>
<arg type="ai" name="idErrors" direction="out"/></method>
<signal name="ItemsPropertiesUpdated"><arg type="a(ia{sv})" name="updatedProps"/><arg type="a(ias)" name="removedProps"/></signal>
<signal name="LayoutUpdated"><arg type="u" name="revision"/><arg type="i" name="parent"/></signal>
</interface>"#
        }
        "/" => r#"<node name="StatusNotifierItem"/><node name="MenuBar"/>"#,
        _ => "",
    };
    format!(
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" \
         \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n<node>\n{body}\n</node>"
    )
}

/// The tray item on a connection: its name, its objects, and the tray it registered with.
pub struct Item {
    tray: Rc<RefCell<Tray>>,
    name: String,
    /// The tray (its watcher) came or went: register again.
    watcher_changed: Rc<RefCell<bool>>,
}

impl Item {
    /// Puts the item on `conn` with `view`, and registers it with the tray. `Ok(false)` when
    /// there's no tray yet: it registers once one comes.
    pub fn start(conn: &LocalConnection, view: View) -> Result<(Item, bool), String> {
        let name = format!("{ITEM}-{}-1", std::process::id());
        conn.request_name(name.as_str(), false, true, true).map_err(|e| e.to_string())?;
        let tray = Rc::new(RefCell::new(Tray::new(view)));
        let answering = Rc::clone(&tray);
        conn.start_receive(
            MatchRule::new_method_call(),
            Box::new(move |msg, conn| {
                let reply = answering.borrow_mut().answer(&msg);
                let _ = conn.send(reply);
                true
            }),
        );
        let watcher_changed = Rc::new(RefCell::new(false));
        let changed = Rc::clone(&watcher_changed);
        let rule = format!(
            "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
             member='NameOwnerChanged',arg0='{WATCHER}'"
        );
        conn.add_match_no_cb(&rule).map_err(|e| e.to_string())?;
        let mut owner_changed = MatchRule::new_signal("org.freedesktop.DBus", "NameOwnerChanged");
        owner_changed.msg_type = Some(MessageType::Signal);
        conn.start_receive(
            owner_changed,
            Box::new(move |msg, _| {
                if let Ok((name, _, new)) = msg.read3::<&str, &str, &str>() {
                    if name == WATCHER && !new.is_empty() {
                        *changed.borrow_mut() = true;
                    }
                }
                true
            }),
        );
        let item = Item { tray, name, watcher_changed };
        let registered = item.register(conn);
        Ok((item, registered))
    }

    /// Tells the tray the item is there; false if there's no tray.
    fn register(&self, conn: &LocalConnection) -> bool {
        let proxy = conn.with_proxy(WATCHER, WATCHER_PATH, Duration::from_secs(2));
        proxy.method_call::<(), _, _, _>(WATCHER, "RegisterStatusNotifierItem", (self.name.as_str(),)).is_ok()
    }

    /// After messages were processed: registers again if a tray came. True if it did.
    pub fn keep_registered(&self, conn: &LocalConnection) -> bool {
        let came = std::mem::take(&mut *self.watcher_changed.borrow_mut());
        came && self.register(conn)
    }

    /// The menu's clicks since the last call.
    pub fn clicks(&self) -> Vec<Action> {
        std::mem::take(&mut self.tray.borrow_mut().clicks)
    }

    /// Shows `view`, telling the tray what changed.
    pub fn show(&self, conn: &LocalConnection, view: View) {
        let mut tray = self.tray.borrow_mut();
        let old = std::mem::replace(&mut tray.view, view);
        let new = &tray.view;
        let mut signals = Vec::new();
        if old.bars != new.bars {
            signals.push((ITEM_PATH, ITEM, "NewIcon"));
            signals.push((ITEM_PATH, ITEM, "NewAttentionIcon"));
        }
        if old.tooltip != new.tooltip {
            signals.push((ITEM_PATH, ITEM, "NewToolTip"));
        }
        let mut sent: Vec<Message> = Vec::new();
        if old.attention != new.attention {
            sent.extend(Message::new_signal(ITEM_PATH, ITEM, "NewStatus").ok().map(|m| m.append1(tray.status())));
        }
        if old.label != new.label {
            let signal = Message::new_signal(ITEM_PATH, ITEM, "XAyatanaNewLabel").ok();
            sent.extend(signal.map(|m| m.append2(clean(&new.label), LABEL_GUIDE)));
        }
        if old.bars != new.bars {
            tray.pixmaps = pixmaps(&tray.view);
        }
        if old.menu != tray.view.menu {
            tray.revision = tray.revision.wrapping_add(1);
            let signal = Message::new_signal(MENU_PATH, MENU, "LayoutUpdated").ok();
            sent.extend(signal.map(|m| m.append2(tray.revision, 0i32)));
        }
        sent.extend(signals.into_iter().filter_map(|(p, i, m)| Message::new_signal(p, i, m).ok()));
        for m in sent {
            let _ = conn.send(m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Entry;

    fn view() -> View {
        View {
            bars: [Some(40.0), Some(90.0)],
            label: "40% 90%".into(),
            tooltip: vec!["5-hour: 40 %".into(), "Weekly: 90 %".into()],
            attention: true,
            menu: vec![
                Entry::Info("5-hour: 40 %".into()),
                Entry::Separator,
                Entry::Action("my_app · Needs you".into(), Action::Open("s1".into())),
                Entry::Toggle("Notifications".into(), Action::Notifications, true),
                Entry::Action("Quit".into(), Action::Quit),
            ],
        }
    }

    /// A call as one from the tray: sent, so it has a serial number to reply to.
    fn call(path: &str, interface: &str, member: &str) -> Message {
        let mut m = Message::new_method_call("org.example.Tray", path, interface, member).unwrap();
        m.set_serial(7);
        m
    }

    /// Reads a reply's arguments the way a tray would.
    fn items(m: &Message) -> Vec<dbus::arg::messageitem::MessageItem> {
        m.get_items()
    }

    #[test]
    fn answers_the_items_properties() {
        let mut tray = Tray::new(view());
        let reply = tray.answer(&call(ITEM_PATH, PROPERTIES, "GetAll").append1(ITEM));
        assert_eq!(reply.msg_type(), MessageType::MethodReturn);
        let props: PropMap = reply.read1().unwrap();
        assert_eq!(props["Status"].0.as_str(), Some("NeedsAttention"));
        assert_eq!(props["XAyatanaLabel"].0.as_str(), Some("40% 90%"));
        assert_eq!(props["Menu"].0.as_str(), Some(MENU_PATH));
        assert_eq!(props["ItemIsMenu"].0.as_u64(), Some(1));
        // One pixmap per size.
        let pixmaps: Vec<_> = props["IconPixmap"].0.as_iter().unwrap().collect();
        assert_eq!(pixmaps.len(), icon::SIZES.len());
        // One of them, by name.
        let one = tray.answer(&call(ITEM_PATH, PROPERTIES, "Get").append2(ITEM, "Title"));
        let title: Variant<String> = one.read1().unwrap();
        assert_eq!(title.0, "Trayward");
        let missing = tray.answer(&call(ITEM_PATH, PROPERTIES, "Get").append2(ITEM, "Nope"));
        assert_eq!(missing.msg_type(), MessageType::Error);
    }

    #[test]
    fn gives_the_menu_and_takes_its_clicks() {
        let mut tray = Tray::new(view());
        let reply = tray.answer(&call(MENU_PATH, MENU, "GetLayout").append3(0i32, -1i32, Vec::<String>::new()));
        assert_eq!(reply.msg_type(), MessageType::MethodReturn, "{:?}", items(&reply));
        let all = items(&reply);
        assert_eq!(all.len(), 2, "revision and layout");
        let text = format!("{all:?}");
        // Access keys: `_` doubled.
        assert!(text.contains("my__app · Needs you"), "{text}");
        assert!(text.contains("separator") && text.contains("checkmark"), "{text}");
        // A click on an action, on a toggle, on text: two actions.
        for id in [3, 4, 1] {
            let click = call(MENU_PATH, MENU, "Event").append3(id, "clicked", Variant(0i32)).append1(0u32);
            assert_eq!(tray.answer(&click).msg_type(), MessageType::MethodReturn);
        }
        let hover = call(MENU_PATH, MENU, "Event").append3(3i32, "hovered", Variant(0i32)).append1(0u32);
        tray.answer(&hover);
        assert_eq!(tray.clicks, [Action::Open("s1".into()), Action::Notifications]);
        // Properties of some items; one that isn't there is left out.
        let group = tray.answer(&call(MENU_PATH, MENU, "GetGroupProperties").append2(vec![1i32, 99], vec!["label"]));
        let found: Vec<(i32, PropMap)> = group.read1().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1["label"].0.as_str(), Some("5-hour: 40 %"));
    }

    #[test]
    fn says_what_it_offers_and_refuses_the_rest() {
        let mut tray = Tray::new(view());
        let xml = tray.answer(&call(MENU_PATH, INTROSPECTABLE, "Introspect"));
        let xml: String = xml.read1().unwrap();
        assert!(xml.contains("com.canonical.dbusmenu") && xml.contains("GetLayout"));
        let unknown = tray.answer(&call(ITEM_PATH, ITEM, "Explode"));
        assert_eq!(unknown.msg_type(), MessageType::Error);
        let set = tray.answer(&call(ITEM_PATH, PROPERTIES, "Set").append3(ITEM, "Title", Variant("x")));
        assert_eq!(set.msg_type(), MessageType::Error);
        let ok = tray.answer(&call(ITEM_PATH, ITEM, "Activate").append2(0i32, 0i32));
        assert_eq!(ok.msg_type(), MessageType::MethodReturn);
    }

    #[test]
    fn labels_are_safe_to_send() {
        assert_eq!(label("a_b\0c"), "a__bc");
        assert_eq!(clean("x\0"), "x");
    }
}
