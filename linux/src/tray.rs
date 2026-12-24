//! The tray icon over the session's D-Bus: a StatusNotifierItem (`org.kde.StatusNotifierItem`,
//! which KDE Plasma, Cinnamon, Xfce, Budgie, Waybar and GNOME's AppIndicator extension
//! show) with its menu as `com.canonical.dbusmenu`. It answers what the tray asks (the
//! icon, the tooltip, the menu) from the current [`View`], says when something changed,
//! and hands the menu's clicks to the app as [`Action`]s, what its windows ask as
//! [`Request`]s. Any program on the session's bus can call it: what it's sent is checked, so
//! nothing it's sent can crash the app, but a menu click it sends (Quit, a switch) does what the
//! click does, as the tray's own would.
//!
//! Trayward's GNOME Shell extension (`gnome-shell/`) reads the same view as JSON
//! (`io.github.thedelta.Trayward.Panel1`) and draws it in the top bar; while it runs, the item
//! says it's passive, so trays that also show items (the AppIndicator extension) hide it.

use crate::icon;
use crate::view::{Action, Entry, Request, View};
use dbus::arg::{Append, Arg, ArgType, IterAppend, PropMap, RefArg, Variant};
use dbus::blocking::LocalConnection;
use dbus::channel::{MatchingReceiver, Sender};
use dbus::message::MatchRule;
use dbus::{Message, MethodErr, Path, Signature};
use serde_json::json;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use trayward_core::usage::Level;

const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const BUS: &str = "org.freedesktop.DBus";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// The view as JSON, for Trayward's GNOME Shell extension.
pub const PANEL_PATH: &str = "/io/github/thedelta/Trayward";
const PANEL: &str = "io.github.thedelta.Trayward.Panel1";
/// What the settings window asks of the app.
pub const APP: &str = "io.github.thedelta.Trayward.App1";
/// The web companion, for the settings window: how it stands (JSON, `web.rs`), pairing.
const WEB: &str = "io.github.thedelta.Trayward.Web1";
/// The name Trayward's GNOME Shell extension takes on the bus while it runs.
pub const SHELL: &str = "io.github.thedelta.Trayward.Shell";
pub const SHELL_PATH: &str = "/io/github/thedelta/Trayward/Shell";
/// How wide the label can get, so the panel doesn't move as its numbers change.
const LABEL_GUIDE: &str = "100% 100%";

/// A pixmap as the item sends it: width, height, ARGB pixels.
type Pixmap = (i32, i32, Vec<u8>);

/// One of dbusmenu's `EventGroup`: the item, the event, its data, when.
type MenuEvent = (i32, String, Variant<Box<dyn RefArg>>, u32);

/// What the item shows, and the clicks not handled yet.
pub struct ItemState {
    view: View,
    pixmaps: Vec<Pixmap>,
    /// The menu's layout number, raised with every change.
    revision: u32,
    /// The menu's entries with their ids. An entry keeps its id while it's there, and an id
    /// is never given to another: a click the tray sends for a layout that changed since
    /// lands on what it was meant for, or on nothing.
    /// Each with the id of the submenu it's in (0: the menu itself); a submenu's entries come
    /// after it.
    items: Vec<(i32, i32, Entry)>,
    ids: HashMap<String, i32>,
    next_id: i32,
    clicks: Vec<Action>,
    /// What Trayward's windows asked, not handled yet (only calls that passed their check).
    requests: Vec<Request>,
    /// Trayward's GNOME Shell extension shows the view: the item steps back.
    shell: bool,
    /// How the web companion stands, as JSON for the settings window.
    web: String,
    /// How what the settings window shows stands (JSON), for `App1.State`.
    state: String,
}

impl ItemState {
    fn new(view: View) -> ItemState {
        let mut state = ItemState {
            view: View::default(),
            pixmaps: Vec::new(),
            revision: 1,
            items: Vec::new(),
            ids: HashMap::new(),
            next_id: 1,
            clicks: Vec::new(),
            requests: Vec::new(),
            shell: false,
            web: "{}".to_string(),
            state: "{}".to_string(),
        };
        state.set(view);
        state
    }

    /// Shows `view`: its pixmaps, and ids for the menu's entries.
    fn set(&mut self, view: View) {
        if view.bars != self.view.bars || self.pixmaps.is_empty() {
            self.pixmaps = pixmaps(&view);
        }
        let mut ids = HashMap::with_capacity(view.menu.len());
        let mut items = Vec::with_capacity(view.menu.len());
        self.add(&view.menu, 0, "", &mut items, &mut ids);
        self.items = items;
        self.ids = ids;
        self.view = view;
    }

    /// Gives `menu`'s entries (in the submenu `parent`, whose key is `under`) their ids: the
    /// ones they had, or new ones; a submenu's entries follow it.
    fn add(
        &mut self,
        menu: &[Entry],
        parent: i32,
        under: &str,
        items: &mut Vec<(i32, i32, Entry)>,
        ids: &mut HashMap<String, i32>,
    ) {
        for (key, entry) in keys(menu).into_iter().zip(menu) {
            let key = format!("{under}/{key}");
            let id = match self.ids.get(&key) {
                Some(&id) => id,
                None => {
                    let id = self.next_id;
                    self.next_id = self.next_id.saturating_add(1);
                    id
                }
            };
            items.push((id, parent, entry.clone()));
            ids.insert(key.clone(), id);
            if let Entry::Submenu(_, children) = entry {
                self.add(children, id, &key, items, ids);
            }
        }
    }

    fn entry(&self, id: i32) -> Option<&Entry> {
        self.items.iter().find(|(i, ..)| *i == id).map(|(.., e)| e)
    }

    /// The entries of `parent` (0: the menu itself), as (id, entry).
    fn children(&self, parent: i32) -> impl Iterator<Item = (i32, &Entry)> {
        self.items.iter().filter(move |(_, p, _)| *p == parent).map(|(id, _, e)| (*id, e))
    }

    /// The answer to a method call.
    fn answer(&mut self, msg: &Message) -> Option<Message> {
        let (path, interface, member) = (msg.path(), msg.interface(), msg.member());
        let path = path.as_deref().unwrap_or_default();
        let interface = interface.as_deref().unwrap_or_default();
        let member = member.as_deref().unwrap_or_default();
        let bad = |e: dbus::arg::TypeMismatchError| MethodErr::invalid_arg(&e.to_string());
        let answer = match (interface, member) {
            (INTROSPECTABLE, "Introspect") => Ok(msg.method_return().append1(introspect(path))),
            (PROPERTIES, "GetAll") => {
                msg.read1::<&str>().map_err(bad).map(|i| msg.method_return().append1(self.properties(path, i)))
            }
            (PROPERTIES, "Get") => msg.read2::<&str, &str>().map_err(bad).and_then(|(i, name)| {
                let value = self.properties(path, i).remove(name).ok_or_else(|| MethodErr::no_property(&name))?;
                Ok(msg.method_return().append1(value))
            }),
            (PROPERTIES, "Set") => {
                let name = msg.read2::<&str, &str>().map(|(_, n)| n.to_string()).unwrap_or_default();
                Err(MethodErr::ro_property(&name))
            }
            // A click on the icon: the menu opens on its own (ItemIsMenu).
            (ITEM, "Activate" | "SecondaryActivate" | "ContextMenu" | "Scroll" | "ProvideXdgActivationToken") => {
                Ok(msg.method_return())
            }
            (MENU, _) if path == MENU_PATH => self.menu_call(msg, member),
            (PANEL, _) if path == PANEL_PATH => self.panel_call(msg, member),
            (WEB, _) if path == PANEL_PATH => self.web_call(msg, member),
            // The settings window saved them: read them again.
            (APP, "Reload") if path == PANEL_PATH => {
                self.requests.push(Request::Reload);
                Ok(msg.method_return())
            }
            (APP, "State") if path == PANEL_PATH => Ok(msg.method_return().append1(clean(&self.state))),
            // The live view of a session is open: its dialog is read while it waits.
            (APP, "Look") if path == PANEL_PATH => msg.read1::<&str>().map_err(bad).map(|id| {
                self.requests.push(Request::LiveLook(id.to_string()));
                msg.method_return()
            }),
            // With the key of the dialog the window showed; an older window sends none.
            (APP, "Answer") if path == PANEL_PATH => msg
                .read3::<&str, u32, &str>()
                .map(|(id, number, key)| (id, number, Some(key.to_string())))
                .or_else(|_| msg.read2::<&str, u32>().map(|(id, number)| (id, number, None)))
                .map_err(bad)
                .map(|(id, number, key)| {
                    self.requests.push(Request::LiveAnswer(id.to_string(), number, key));
                    msg.method_return()
                }),
            // A token was kept or removed: GitLab and GitHub are asked again.
            (APP, "Recheck") if path == PANEL_PATH => {
                self.requests.push(Request::Recheck);
                Ok(msg.method_return())
            }
            // A notification to try, as the settings say it looks and sounds.
            (APP, "Try") if path == PANEL_PATH => msg.read2::<&str, &str>().map_err(bad).and_then(|(kind, title)| {
                let kind = crate::notify::kind_of(kind).ok_or_else(|| MethodErr::invalid_arg(&kind))?;
                self.requests.push(Request::Try(kind, title.to_string()));
                Ok(msg.method_return())
            }),
            // GitHub is asked for a newer version now.
            (APP, "CheckUpdate") if path == PANEL_PATH => {
                self.requests.push(Request::CheckUpdate);
                Ok(msg.method_return())
            }
            // Ping and the like, as the library answers them; everything else is unknown.
            _ => return dbus::channel::default_reply(msg),
        };
        Some(answer.unwrap_or_else(|e| e.to_message(msg)))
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
                // Standing out is the tray's (KDE shows it): the same bars.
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
        match (self.shell, self.view.attention) {
            (true, _) => "Passive",
            (false, true) => "NeedsAttention",
            (false, false) => "Active",
        }
    }

    /// A call of the extension's interface: the view, a click, the menu opening.
    fn panel_call(&mut self, msg: &Message, member: &str) -> Result<Message, MethodErr> {
        match member {
            "GetStatus" => Ok(msg.method_return().append1(clean(&self.panel_json().to_string()))),
            "Activate" => {
                let id = msg.read1::<i32>().map_err(|e| MethodErr::invalid_arg(&e.to_string()))?;
                self.event(id, "clicked");
                Ok(msg.method_return())
            }
            "Opened" => {
                self.event(0, "opened");
                Ok(msg.method_return())
            }
            "Clicked" => {
                let id = msg.read1::<u32>().map_err(|e| MethodErr::invalid_arg(&e.to_string()))?;
                self.clicks.push(Action::Popup(id));
                Ok(msg.method_return())
            }
            _ => Err(MethodErr::no_method(&member)),
        }
    }

    /// A call of the web companion's interface: how it stands, or something to do (the app
    /// does it, as a click).
    fn web_call(&mut self, msg: &Message, member: &str) -> Result<Message, MethodErr> {
        use crate::web::Ask;
        let bad = |e: dbus::arg::TypeMismatchError| MethodErr::invalid_arg(&e.to_string());
        let ask = match member {
            "State" => return Ok(msg.method_return().append1(clean(&self.web))),
            "Pair" => Ask::Pair,
            "CancelPair" => Ask::CancelPair,
            "Answer" => {
                let (allow, check) = msg.read2::<bool, &str>().map_err(bad)?;
                Ask::Answer(allow, check.to_string())
            }
            "Revoke" => Ask::Revoke(msg.read1::<&str>().map_err(bad)?.to_string()),
            "RevokeAll" => Ask::RevokeAll,
            "MaySend" => {
                let (id, allow) = msg.read2::<&str, bool>().map_err(bad)?;
                Ask::MaySend(id.to_string(), allow)
            }
            "Renew" => Ask::Renew,
            "Forget" => Ask::Forget,
            "ClearLog" => Ask::ClearLog,
            _ => return Err(MethodErr::no_method(&member)),
        };
        self.requests.push(Request::Web(ask));
        Ok(msg.method_return())
    }

    /// The view for the extension: the bars with their levels, the label, the tooltip's
    /// lines the menu doesn't have (an extension from before the flyout shows them atop the menu),
    /// the flyout with the tooltip's rows, and the menu's entries with the ids a click names.
    fn panel_json(&self) -> serde_json::Value {
        let level = |used: Option<f64>| {
            used.map(|u| match Level::of(u) {
                Level::Normal => "normal",
                Level::Warning => "warning",
                Level::Critical => "critical",
            })
        };
        let items = self.panel_items(0);
        // What the flyout doesn't show itself: the switches, snoozing, pairing a phone, Quit, and a
        // newer release that was skipped (the menu then has no Skip). Of the submenus only that one:
        // the live view's sessions have it in their rows.
        let skipped = !self.children(0).any(|(_, e)| matches!(e, Entry::Action(_, Action::SkipUpdate(_))));
        let more: Vec<i32> = self
            .children(0)
            .filter(|(_, e)| match e {
                Entry::Toggle(..) | Entry::Action(_, Action::Pair | Action::Quit) => true,
                Entry::Action(_, Action::Link(_)) => skipped,
                Entry::Submenu(_, inner) => inner.iter().any(|e| matches!(e, Entry::Action(_, Action::Snooze(_)))),
                _ => false,
            })
            .map(|(id, _)| id)
            .collect();
        let id = |action: &Action| {
            self.items.iter().find(|(.., e)| matches!(e, Entry::Action(_, a) if a == action)).map(|(id, ..)| *id)
        };
        json!({
            "bars": self.view.bars,
            "levels": self.view.bars.map(level),
            "label": self.view.label,
            "details": self.view.details,
            "attention": self.view.attention,
            "items": items,
            "flyout": self.view.flyout.json(id),
            "more": more,
        })
    }

    /// The entries of `parent` for the extension, a submenu's with its own.
    fn panel_items(&self, parent: i32) -> Vec<serde_json::Value> {
        self.children(parent)
            .map(|(id, entry)| match entry {
                Entry::Separator => json!({ "id": id, "type": "separator" }),
                Entry::Info(text) => json!({ "id": id, "type": "info", "label": text }),
                Entry::Action(text, _) => json!({ "id": id, "type": "action", "label": text }),
                Entry::Toggle(text, _, on) => json!({ "id": id, "type": "toggle", "label": text, "on": on }),
                Entry::Submenu(text, _) => {
                    json!({ "id": id, "type": "submenu", "label": text, "items": self.panel_items(id) })
                }
            })
            .collect()
    }

    /// `(icon name, icon pixmaps, title, text)`. The text is markup to KDE Plasma (the item's
    /// specification allows it), so a session's or an extension's `<` and `&` are escaped.
    fn tooltip(&self) -> (String, Vec<Pixmap>, String, String) {
        let text = crate::notify::escape(&clean(&self.view.tooltip.join("\n")));
        (String::new(), Vec::new(), "Trayward".to_string(), text)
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
                let ids = if ids.is_empty() { self.items.iter().map(|(id, ..)| *id).collect() } else { ids };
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

    /// An event of the menu: a click on item `id`, or the menu opening (`opened` on the root).
    fn event(&mut self, id: i32, event: &str) {
        match (id, event) {
            (0, "opened") => self.clicks.push(Action::Opened),
            (_, "clicked") => {
                if let Some(Entry::Action(_, action) | Entry::Toggle(_, action, _)) = self.entry(id) {
                    let action = action.clone();
                    self.clicks.push(action);
                }
            }
            _ => {}
        }
    }

    /// The menu from item `parent` down (0: the whole menu), submenus with their entries.
    fn layout(&self, parent: i32, names: &[String]) -> Option<Layout> {
        let props = if parent == 0 {
            let mut props = PropMap::new();
            props.insert("children-display".into(), Variant(Box::new("submenu".to_string())));
            props
        } else {
            self.item_properties(parent, names)?
        };
        let children = self.children(parent).filter_map(|(id, _)| self.layout(id, names)).collect();
        Some(Layout { id: parent, props, children })
    }

    /// The properties of menu item `id` (all of them, or only `names`).
    fn item_properties(&self, id: i32, names: &[String]) -> Option<PropMap> {
        let entry = self.entry(id)?;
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
            Entry::Submenu(text, _) => {
                put("label", Box::new(label(text)));
                put("children-display", Box::new("submenu".to_string()));
            }
        }
        Some(p)
    }
}

/// A key per entry of `menu` that stays the same while the entry does: its action, or its
/// text; a second entry with the same key gets a number.
fn keys(menu: &[Entry]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    menu.iter()
        .map(|e| {
            let base = match e {
                Entry::Action(_, a) | Entry::Toggle(_, a, _) => format!("{a:?}"),
                Entry::Info(text) => format!("info {text}"),
                Entry::Submenu(text, _) => format!("submenu {text}"),
                Entry::Separator => "separator".to_string(),
            };
            let n = seen.entry(base.clone()).or_default();
            *n += 1;
            if *n == 1 { base } else { format!("{base} #{n}") }
        })
        .collect()
}

/// The pixmaps of the view's bars, at every size.
fn pixmaps(view: &View) -> Vec<Pixmap> {
    icon::SIZES.iter().map(|&s| (s, s, icon::draw(s, view.bars))).collect()
}

/// Text as D-Bus takes it: no NUL (libdbus would end the app on one).
pub fn clean(text: &str) -> String {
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
        PANEL_PATH => {
            r#"<interface name="io.github.thedelta.Trayward.Panel1">
<method name="GetStatus"><arg type="s" name="status" direction="out"/></method>
<method name="Activate"><arg type="i" name="id" direction="in"/></method>
<method name="Opened"/>
<method name="Clicked"><arg type="u" name="bubble" direction="in"/></method>
<signal name="Changed"/>
</interface>
<interface name="io.github.thedelta.Trayward.App1">
<method name="Reload"/>
<method name="Recheck"/>
<method name="Try"><arg type="s" name="kind" direction="in"/><arg type="s" name="title" direction="in"/></method>
<method name="CheckUpdate"/>
<method name="Look"><arg type="s" name="session" direction="in"/></method>
<method name="Answer"><arg type="s" name="session" direction="in"/><arg type="u" name="option" direction="in"/><arg type="s" name="dialog" direction="in"/></method>
<method name="State"><arg type="s" name="state" direction="out"/></method>
<signal name="Changed"/>
</interface>
<interface name="io.github.thedelta.Trayward.Web1">
<method name="State"><arg type="s" name="state" direction="out"/></method>
<method name="Pair"/><method name="CancelPair"/>
<method name="Answer"><arg type="b" name="allow" direction="in"/><arg type="s" name="check" direction="in"/></method>
<method name="Revoke"><arg type="s" name="id" direction="in"/></method>
<method name="RevokeAll"/><method name="Renew"/><method name="Forget"/><method name="ClearLog"/>
<method name="MaySend"><arg type="s" name="id" direction="in"/><arg type="b" name="allow" direction="in"/></method>
<signal name="Changed"/>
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

/// Whether `msg` comes from Trayward's settings window (`trayward-gtk` next to this program):
/// the bus says which process sent it, `/proc` which program that process runs. Kept per sender in
/// `known`: the bus never gives a connection's unique name to another, so asking once is enough
/// (and the loop waits for the bus only on a sender's first call). A bus that didn't answer in
/// time is asked again on the next call, not taken as a no for good.
///
/// A hurdle, not a boundary: a program of the user's can still run its code inside
/// `trayward-gtk` (`LD_PRELOAD`, a GTK module) or hand its connection to one. What it keeps out is
/// any program on the bus asking for the pairing code or a dialog's keys by just calling.
fn settings_window_calls(conn: &LocalConnection, msg: &Message, known: &RefCell<HashMap<String, bool>>) -> bool {
    let Some(sender) = msg.sender() else { return false };
    if let Some(&ok) = known.borrow().get(&*sender) {
        return ok;
    }
    let Some(ok) = asks_from_settings_window(conn, &sender) else { return false };
    let mut known = known.borrow_mut();
    // Old windows' names: a few are enough, they never come back.
    if known.len() >= 32 {
        known.clear();
    }
    known.insert(sender.to_string(), ok);
    ok
}

/// Whether `sender` runs the settings window next to this program; `None` when the bus didn't say
/// which process it is.
fn asks_from_settings_window(conn: &LocalConnection, sender: &str) -> Option<bool> {
    let bus = conn.with_proxy(BUS, "/org/freedesktop/DBus", std::time::Duration::from_millis(500));
    let pid: Result<(u32,), _> = bus.method_call(BUS, "GetConnectionUnixProcessID", (sender,));
    let (pid,) = pid.ok()?;
    let Some(theirs) = trayward_core::os::process_image(pid) else { return Some(false) };
    let ours = crate::program::windows();
    Some(ours.is_some_and(|ours| std::fs::canonicalize(&ours).is_ok_and(|ours| ours == theirs)))
}

/// The tray item on a connection: its name, its objects, and the tray it registered with.
pub struct Item {
    state: Rc<RefCell<ItemState>>,
    name: String,
    /// The tray (its watcher) came: register again.
    watcher_came: Rc<RefCell<bool>>,
    /// A tray took it, or came since.
    tray: std::cell::Cell<bool>,
}

/// Whether `name` has an owner on the bus now.
fn has_owner(conn: &LocalConnection, name: &str) -> bool {
    conn.with_proxy(BUS, "/org/freedesktop/DBus", Duration::from_secs(2))
        .method_call::<(bool,), _, _, _>(BUS, "NameHasOwner", (name,))
        .is_ok_and(|(owned,)| owned)
}

impl Item {
    /// Puts the item on `conn` with `view`, and registers it with the tray. `Ok(false)` when
    /// there's no tray yet: it registers once one comes.
    pub fn start(conn: &LocalConnection, view: View) -> Result<(Item, bool), String> {
        let name = format!("{ITEM}-{}-1", std::process::id());
        conn.request_name(name.as_str(), false, true, true).map_err(|e| e.to_string())?;
        let state = Rc::new(RefCell::new(ItemState::new(view)));
        let answering = Rc::clone(&state);
        let known = RefCell::new(HashMap::new());
        conn.start_receive(
            MatchRule::new_method_call(),
            Box::new(move |msg, conn| {
                // The web companion's pairing only for Trayward's own settings window, so a
                // program on the bus can't just ask for the code and allow its own phone (see
                // `settings_window_calls`: a hurdle, not a boundary). The settings' state (logins
                // to GitLab and GitHub, the GPG key) and the live view's dialog only for it too.
                let interface = msg.interface();
                let member = msg.member();
                let theirs = interface.as_deref() == Some(WEB)
                    || (interface.as_deref() == Some(APP)
                        && matches!(member.as_deref(), Some("State" | "Look" | "Answer")));
                if theirs && !settings_window_calls(conn, &msg, &known) {
                    let denied =
                        MethodErr::from(("org.freedesktop.DBus.Error.AccessDenied", "Not Trayward's settings window"));
                    let _ = conn.send(denied.to_message(&msg));
                    return true;
                }
                if let Some(reply) = answering.borrow_mut().answer(&msg).filter(|_| !msg.get_no_reply()) {
                    let _ = conn.send(reply);
                }
                true
            }),
        );
        let watcher_came = Rc::new(RefCell::new(false));
        let came = Rc::clone(&watcher_came);
        for name in [WATCHER, SHELL] {
            let rule =
                format!("type='signal',sender='{BUS}',interface='{BUS}',member='NameOwnerChanged',arg0='{name}'");
            conn.add_match_no_cb(&rule).map_err(|e| e.to_string())?;
        }
        state.borrow_mut().shell = has_owner(conn, SHELL);
        let shell = Rc::clone(&state);
        // Only the bus's own word counts: another program could send the signal too.
        let mut owner_changed = MatchRule::new_signal(BUS, "NameOwnerChanged");
        owner_changed.sender = Some(BUS.into());
        conn.start_receive(
            owner_changed,
            Box::new(move |msg, conn| {
                match msg.read3::<&str, &str, &str>() {
                    Ok((WATCHER, _, new)) if !new.is_empty() => *came.borrow_mut() = true,
                    // The extension came or went: the item steps back, or comes back.
                    Ok((SHELL, _, new)) => {
                        let mut state = shell.borrow_mut();
                        state.shell = !new.is_empty();
                        if let Ok(m) = Message::new_signal(ITEM_PATH, ITEM, "NewStatus") {
                            let _ = conn.send(m.append1(state.status()));
                        }
                    }
                    _ => {}
                }
                true
            }),
        );
        let registered = conn
            .with_proxy(WATCHER, WATCHER_PATH, Duration::from_secs(2))
            .method_call::<(), _, _, _>(WATCHER, "RegisterStatusNotifierItem", (name.as_str(),))
            .is_ok();
        Ok((Item { state, name, watcher_came, tray: registered.into() }, registered))
    }

    /// After messages were processed: registers with a tray that came, without waiting for
    /// its answer.
    pub fn keep_registered(&self, conn: &LocalConnection) {
        if std::mem::take(&mut *self.watcher_came.borrow_mut()) {
            self.tray.set(true);
            let call = Message::new_method_call(WATCHER, WATCHER_PATH, WATCHER, "RegisterStatusNotifierItem");
            if let Ok(call) = call {
                let _ = conn.send(call.append1(self.name.as_str()));
            }
        }
    }

    /// Whether anything shows it: a tray, or Trayward's GNOME Shell extension.
    pub fn shown(&self) -> bool {
        self.tray.get() || self.shell()
    }

    /// Whether Trayward's GNOME Shell extension runs (and can bring windows to the front).
    pub fn shell(&self) -> bool {
        self.state.borrow().shell
    }

    /// How the web companion stands (JSON): kept for the settings window, which hears of a
    /// change (`Web1.Changed`) and asks for it.
    pub fn set_web(&self, conn: &LocalConnection, json: String) {
        let mut state = self.state.borrow_mut();
        if state.web == json {
            return;
        }
        state.web = json;
        if let Ok(signal) = Message::new_signal(PANEL_PATH, WEB, "Changed") {
            let _ = conn.send(signal);
        }
    }

    /// How what the settings window shows stands (JSON): kept for it, which hears of a change
    /// (`App1.Changed`) and asks for it.
    pub fn set_state(&self, conn: &LocalConnection, json: String) {
        let mut state = self.state.borrow_mut();
        if state.state == json {
            return;
        }
        state.state = json;
        if let Ok(signal) = Message::new_signal(PANEL_PATH, APP, "Changed") {
            let _ = conn.send(signal);
        }
    }

    /// The menu's clicks since the last call.
    pub fn clicks(&self) -> Vec<Action> {
        std::mem::take(&mut self.state.borrow_mut().clicks)
    }

    /// What Trayward's windows asked since the last call.
    pub fn requests(&self) -> Vec<Request> {
        std::mem::take(&mut self.state.borrow_mut().requests)
    }

    /// Shows `view`, telling the tray what changed.
    pub fn show(&self, conn: &LocalConnection, view: View) {
        let mut state = self.state.borrow_mut();
        if state.view == view {
            return;
        }
        let old = state.view.clone();
        state.set(view);
        let new = &state.view;
        let signal = |path: &str, interface: &str, member: &str| Message::new_signal(path, interface, member).ok();
        let mut to_send = Vec::new();
        if old.bars != new.bars {
            to_send.extend(signal(ITEM_PATH, ITEM, "NewIcon"));
            to_send.extend(signal(ITEM_PATH, ITEM, "NewAttentionIcon"));
        }
        if old.tooltip != new.tooltip {
            to_send.extend(signal(ITEM_PATH, ITEM, "NewToolTip"));
        }
        if old.attention != new.attention {
            to_send.extend(signal(ITEM_PATH, ITEM, "NewStatus").map(|m| m.append1(state.status())));
        }
        if old.label != new.label {
            let label = clean(&new.label);
            to_send.extend(signal(ITEM_PATH, ITEM, "XAyatanaNewLabel").map(|m| m.append2(label, LABEL_GUIDE)));
        }
        if old.menu != new.menu {
            state.revision = state.revision.wrapping_add(1);
            to_send.extend(signal(MENU_PATH, MENU, "LayoutUpdated").map(|m| m.append2(state.revision, 0i32)));
        }
        to_send.extend(signal(PANEL_PATH, PANEL, "Changed"));
        for m in to_send {
            let _ = conn.send(m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::message::MessageType;

    fn view() -> View {
        View {
            bars: [Some(40.0), Some(90.0)],
            label: "40% 90%".into(),
            tooltip: vec!["5-hour: 40 %".into(), "Weekly: 90 %".into()],
            details: Vec::new(),
            attention: true,
            menu: vec![
                Entry::Info("5-hour: 40 %".into()),
                Entry::Separator,
                Entry::Action("my_app · Needs you".into(), Action::Open("s1".into())),
                Entry::Toggle("Notifications".into(), Action::Notifications, true),
                Entry::Separator,
                Entry::Action("Quit".into(), Action::Quit),
            ],
            flyout: crate::flyout::Flyout::default(),
        }
    }

    /// A call as one from the tray: sent, so it has a serial number to reply to.
    fn call(path: &str, interface: &str, member: &str) -> Message {
        let mut m = Message::new_method_call("org.example.Tray", path, interface, member).unwrap();
        m.set_serial(7);
        m
    }

    fn click(state: &mut ItemState, id: i32) {
        let event = call(MENU_PATH, MENU, "Event").append3(id, "clicked", Variant(0i32)).append1(0u32);
        assert_eq!(state.answer(&event).unwrap().msg_type(), MessageType::MethodReturn);
    }

    fn id_of(state: &ItemState, wanted: &Entry) -> i32 {
        state.items.iter().find(|(.., e)| e == wanted).unwrap().0
    }

    #[test]
    fn answers_the_items_properties() {
        let mut state = ItemState::new(view());
        let reply = state.answer(&call(ITEM_PATH, PROPERTIES, "GetAll").append1(ITEM)).unwrap();
        assert_eq!(reply.msg_type(), MessageType::MethodReturn);
        let props: PropMap = reply.read1().unwrap();
        assert_eq!(props["Status"].0.as_str(), Some("NeedsAttention"));
        assert_eq!(props["XAyatanaLabel"].0.as_str(), Some("40% 90%"));
        assert_eq!(props["Menu"].0.as_str(), Some(MENU_PATH));
        let pixmaps: Vec<_> = props["IconPixmap"].0.as_iter().unwrap().collect();
        assert_eq!(pixmaps.len(), icon::SIZES.len());
        let one = state.answer(&call(ITEM_PATH, PROPERTIES, "Get").append2(ITEM, "Title")).unwrap();
        let title: Variant<String> = one.read1().unwrap();
        assert_eq!(title.0, "Trayward");
        let missing = state.answer(&call(ITEM_PATH, PROPERTIES, "Get").append2(ITEM, "Nope")).unwrap();
        assert_eq!(missing.msg_type(), MessageType::Error);
    }

    #[test]
    fn gives_the_menu_and_takes_its_clicks() {
        let mut state = ItemState::new(view());
        let reply =
            state.answer(&call(MENU_PATH, MENU, "GetLayout").append3(0i32, -1i32, Vec::<String>::new())).unwrap();
        assert_eq!(reply.msg_type(), MessageType::MethodReturn);
        let text = format!("{:?}", reply.get_items());
        // Access keys: `_` doubled.
        assert!(text.contains("my__app · Needs you"), "{text}");
        assert!(text.contains("separator") && text.contains("checkmark"), "{text}");
        let open = id_of(&state, &view().menu[2]);
        let notifications = id_of(&state, &view().menu[3]);
        let info = id_of(&state, &view().menu[0]);
        for id in [open, notifications, info] {
            click(&mut state, id);
        }
        let hover = call(MENU_PATH, MENU, "Event").append3(open, "hovered", Variant(0i32)).append1(0u32);
        state.answer(&hover);
        let opened = call(MENU_PATH, MENU, "Event").append3(0i32, "opened", Variant(0i32)).append1(0u32);
        state.answer(&opened);
        assert_eq!(state.clicks, [Action::Open("s1".into()), Action::Notifications, Action::Opened]);
        let group = state
            .answer(&call(MENU_PATH, MENU, "GetGroupProperties").append2(vec![info, 9999], vec!["label"]))
            .unwrap();
        let found: Vec<(i32, PropMap)> = group.read1().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1["label"].0.as_str(), Some("5-hour: 40 %"));
    }

    /// The flyout leaves a skipped release out: the extension's own menu has it then.
    #[test]
    fn a_skipped_release_is_in_the_extensions_menu() {
        let link = Entry::Action("Trayward 9.9.9".into(), Action::Link("https://example.com/9.9.9".into()));
        let more = |v: View| ItemState::new(v).panel_json()["more"].as_array().unwrap().len();
        let without = more(view());
        let mut v = view();
        v.menu.push(link);
        assert_eq!(more(v.clone()), without + 1);
        v.menu.push(Entry::Action("Skip this version".into(), Action::SkipUpdate("9.9.9".into())));
        assert_eq!(more(v), without, "not skipped: the flyout shows it");
    }

    #[test]
    fn a_submenu_has_its_entries_in_the_menu_and_for_the_extension() {
        let live = Entry::Action("shop · Fix the login".into(), Action::Live("s1".into()));
        let mut v = view();
        v.menu.insert(3, Entry::Submenu("Live view".into(), vec![live.clone()]));
        let mut state = ItemState::new(v.clone());
        let submenu = id_of(&state, &v.menu[3]);
        let child = id_of(&state, &live);
        // The menu's layout has the entry under its submenu, which says it has some.
        let layout = state.layout(0, &[]).unwrap();
        let sub = layout.children.iter().find(|c| c.id == submenu).unwrap();
        assert_eq!(sub.children.iter().map(|c| c.id).collect::<Vec<_>>(), [child]);
        assert_eq!(sub.props["children-display"].0.as_str(), Some("submenu"));
        assert!(!layout.children.iter().any(|c| c.id == child), "only under its submenu");
        // Asked for the submenu alone: it and its entry.
        let alone = state.layout(submenu, &[]).unwrap();
        assert_eq!((alone.id, alone.children.len()), (submenu, 1));
        let reply =
            state.answer(&call(MENU_PATH, MENU, "GetLayout").append3(submenu, -1i32, Vec::<String>::new())).unwrap();
        assert_eq!(reply.msg_type(), MessageType::MethodReturn);
        click(&mut state, child);
        assert_eq!(state.clicks, [Action::Live("s1".into())]);
        // The extension gets it nested.
        let json = state.panel_json();
        let item = json["items"].as_array().unwrap().iter().find(|i| i["type"] == "submenu").unwrap().clone();
        assert_eq!(item["label"], "Live view");
        assert_eq!(item["items"][0]["label"], "shop · Fix the login");
        assert_eq!(json["items"].as_array().unwrap().len(), v.menu.len());
        // The same entries keep their ids when the menu is made again.
        state.set(v.clone());
        assert_eq!((id_of(&state, &v.menu[3]), id_of(&state, &live)), (submenu, child));
    }

    #[test]
    fn a_click_on_a_changed_menu_lands_on_what_it_was_for_or_nothing() {
        let mut state = ItemState::new(view());
        let notifications = id_of(&state, &view().menu[3]);
        let session = id_of(&state, &view().menu[2]);
        // The session ended: the entries below it moved up, their ids stayed.
        let mut shorter = view();
        shorter.menu.remove(2);
        state.set(shorter);
        click(&mut state, notifications);
        click(&mut state, session);
        assert_eq!(state.clicks, [Action::Notifications]);
        // Ids aren't given again.
        let mut back = view();
        back.menu[2] = Entry::Action("other · Working".into(), Action::Open("s2".into()));
        state.set(back);
        assert_ne!(id_of(&state, &Entry::Action("other · Working".into(), Action::Open("s2".into()))), session);
    }

    #[test]
    fn says_what_it_offers_and_refuses_the_rest() {
        let mut state = ItemState::new(view());
        let xml = state.answer(&call(MENU_PATH, INTROSPECTABLE, "Introspect")).unwrap();
        let xml: String = xml.read1().unwrap();
        assert!(xml.contains("com.canonical.dbusmenu") && xml.contains("GetLayout"));
        let unknown = state.answer(&call(ITEM_PATH, ITEM, "Explode")).unwrap();
        assert_eq!(unknown.msg_type(), MessageType::Error);
        let set = state.answer(&call(ITEM_PATH, PROPERTIES, "Set").append3(ITEM, "Title", Variant("x"))).unwrap();
        assert_eq!(set.msg_type(), MessageType::Error);
        let ok = state.answer(&call(ITEM_PATH, ITEM, "Activate").append2(0i32, 0i32)).unwrap();
        assert_eq!(ok.msg_type(), MessageType::MethodReturn);
        // Ping, as every object on the bus answers it.
        let ping = state.answer(&call(ITEM_PATH, "org.freedesktop.DBus.Peer", "Ping")).unwrap();
        assert_eq!(ping.msg_type(), MessageType::MethodReturn);
        // Bad arguments: an error, never an end.
        let bad = state.answer(&call(MENU_PATH, MENU, "GetLayout").append1("x")).unwrap();
        assert_eq!(bad.msg_type(), MessageType::Error);
        let extreme = call(MENU_PATH, MENU, "Event").append3(i32::MIN, "clicked", Variant(0i32)).append1(0u32);
        assert_eq!(state.answer(&extreme).unwrap().msg_type(), MessageType::MethodReturn);
    }

    #[test]
    fn gives_the_extension_the_view_and_takes_its_clicks() {
        let mut state = ItemState::new(view());
        let reply = state.answer(&call(PANEL_PATH, PANEL, "GetStatus")).unwrap();
        let status: serde_json::Value = serde_json::from_str(reply.read1::<&str>().unwrap()).unwrap();
        assert_eq!(status["bars"], json!([40.0, 90.0]));
        assert_eq!(status["levels"], json!(["normal", "warning"]));
        assert_eq!(status["label"], "40% 90%");
        assert_eq!(status["attention"], true);
        let items = status["items"].as_array().unwrap();
        assert_eq!(items.len(), 6);
        assert_eq!(items[1]["type"], "separator");
        assert_eq!(items[3], json!({ "id": items[3]["id"], "type": "toggle", "label": "Notifications", "on": true }));
        // Its labels as they are: no access keys in the Shell's menus.
        assert_eq!(items[2]["label"], "my_app · Needs you");

        let quit = items[5]["id"].as_i64().unwrap() as i32;
        let activate = call(PANEL_PATH, PANEL, "Activate").append1(quit);
        assert_eq!(state.answer(&activate).unwrap().msg_type(), MessageType::MethodReturn);
        assert_eq!(state.answer(&call(PANEL_PATH, PANEL, "Opened")).unwrap().msg_type(), MessageType::MethodReturn);
        assert_eq!(state.clicks, [Action::Quit, Action::Opened]);
        let reload = call(PANEL_PATH, APP, "Reload");
        assert_eq!(state.answer(&reload).unwrap().msg_type(), MessageType::MethodReturn);
        assert_eq!(state.requests.pop(), Some(Request::Reload));
        // Nothing for an id that isn't there, an error for what isn't an id.
        state.answer(&call(PANEL_PATH, PANEL, "Activate").append1(9999));
        assert_eq!(state.clicks.len(), 2);
        state.answer(&call(PANEL_PATH, PANEL, "Clicked").append1(3u32));
        assert_eq!(state.clicks.pop(), Some(Action::Popup(3)));
        assert!(state.answer(&call(PANEL_PATH, APP, "Try").append2("loud", "?")).unwrap().as_result().is_err());
        assert!(state.requests.is_empty());
        let wrong = call(PANEL_PATH, PANEL, "Activate").append1("quit");
        assert_eq!(state.answer(&wrong).unwrap().msg_type(), MessageType::Error);
    }

    #[test]
    fn steps_back_while_the_extension_shows_it() {
        let mut state = ItemState::new(view());
        assert_eq!(state.status(), "NeedsAttention");
        state.shell = true;
        assert_eq!(state.status(), "Passive");
        let get = call(ITEM_PATH, PROPERTIES, "Get").append2(ITEM, "Status");
        let reply = state.answer(&get).unwrap();
        assert_eq!(reply.read1::<Variant<String>>().unwrap().0, "Passive");
    }

    #[test]
    fn labels_are_safe_to_send() {
        assert_eq!(label("a_b\0c"), "a__bc");
        assert_eq!(clean("x\0"), "x");
        assert_eq!(keys(&[Entry::Separator, Entry::Separator]), ["separator", "separator #2"]);
    }

    #[test]
    fn takes_the_windows_calls_as_clicks() {
        use crate::web::Ask;
        let mut state = ItemState::new(view());
        state.web = "{\"on\":true}\0".into();
        state.state = "{\"gpg\":1}".into();
        let web = |member: &str| call(PANEL_PATH, WEB, member);
        let state_of = |state: &mut ItemState, m: Message| state.answer(&m).unwrap().read1::<String>().unwrap();
        assert_eq!(state_of(&mut state, web("State")), "{\"on\":true}");
        assert_eq!(state_of(&mut state, call(PANEL_PATH, APP, "State")), "{\"gpg\":1}");
        for m in [
            web("Pair"),
            web("CancelPair"),
            web("Answer").append2(true, "482 913"),
            web("Revoke").append1("d1"),
            web("RevokeAll"),
            web("MaySend").append2("d1", false),
            web("Renew"),
            web("Forget"),
            web("ClearLog"),
            call(PANEL_PATH, APP, "Look").append1("s1"),
            call(PANEL_PATH, APP, "Answer").append3("s1", 2u32, "k"),
            call(PANEL_PATH, APP, "Answer").append2("s1", 3u32),
            call(PANEL_PATH, APP, "Recheck"),
            call(PANEL_PATH, APP, "Try").append2("done", "A session is done"),
            call(PANEL_PATH, APP, "CheckUpdate"),
        ] {
            assert_eq!(state.answer(&m).unwrap().msg_type(), MessageType::MethodReturn);
        }
        let asks = [
            Ask::Pair,
            Ask::CancelPair,
            Ask::Answer(true, "482 913".into()),
            Ask::Revoke("d1".into()),
            Ask::RevokeAll,
            Ask::MaySend("d1".into(), false),
            Ask::Renew,
            Ask::Forget,
            Ask::ClearLog,
        ];
        let mut want: Vec<Request> = asks.into_iter().map(Request::Web).collect();
        want.extend([
            Request::LiveLook("s1".into()),
            Request::LiveAnswer("s1".into(), 2, Some("k".into())),
            Request::LiveAnswer("s1".into(), 3, None),
            Request::Recheck,
            Request::Try(trayward_core::sounds::Kind::Done, "A session is done".into()),
            Request::CheckUpdate,
        ]);
        assert!(state.clicks.is_empty(), "no menu click");
        assert_eq!(state.requests, want);
        // What isn't one of them, or has the wrong arguments: an error, no click.
        for m in [web("Explode"), web("Answer").append1("yes"), call(PANEL_PATH, PANEL, "Explode")] {
            assert_eq!(state.answer(&m).unwrap().msg_type(), MessageType::Error);
        }
        assert_eq!(state.requests.len(), want.len());
    }

    #[test]
    fn each_object_says_what_it_offers() {
        for (path, has) in
            [(ITEM_PATH, ITEM), (MENU_PATH, MENU), (PANEL_PATH, WEB), ("/", "MenuBar"), ("/nothing", "<node>")]
        {
            assert!(introspect(path).contains(has), "{path}");
        }
        let state = ItemState::new(view());
        let tooltip = state.tooltip();
        assert_eq!((tooltip.2.as_str(), tooltip.3.as_str()), ("Trayward", "5-hour: 40 %\nWeekly: 90 %"));
        // What a session or an extension wrote stays text, not markup.
        let mut marked = view();
        marked.tooltip = vec!["Backup: <b>a & b</b>".into()];
        assert_eq!(ItemState::new(marked).tooltip().3, "Backup: &lt;b&gt;a &amp; b&lt;/b&gt;");
    }

    /// The tray's item on a bus of the test's own: it registers with the tray, answers calls, keeps
    /// the windows' calls for Trayward's own window, and says what changed.
    #[test]
    fn lives_on_the_bus() {
        use crate::test_bus::{Bus, until};
        use std::sync::{Arc, Mutex};
        let Some(bus) = Bus::start() else { return };
        let conn = bus.local();
        // No tray yet: it says so, and registers once one comes.
        let (item, registered) = Item::start(&conn, view()).unwrap();
        assert!(!registered);
        assert!(!item.shell() && !item.shown());
        let names: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = names.clone();
        let _tray = bus.serve(WATCHER, move |msg, _| {
            kept.lock().unwrap().push(msg.read1::<&str>().unwrap_or_default().to_string());
            Some(msg.method_return())
        });
        assert!(until(&conn, || *item.watcher_came.borrow()), "the tray's coming is heard");
        item.keep_registered(&conn);
        assert!(item.shown());
        assert!(until(&conn, || !names.lock().unwrap().is_empty()));
        assert_eq!(names.lock().unwrap()[0], item.name);
        // Registered at once where a tray runs.
        let (second, registered) = Item::start(&bus.local(), view()).unwrap();
        assert!(registered);
        drop(second);

        // Another program on the bus: it gets the properties, but not the windows' state.
        let client = bus.connection();
        let name = item.name.clone();
        let asks = std::thread::spawn(move || {
            let item = client.with_proxy(name.as_str(), ITEM_PATH, Duration::from_secs(2));
            let title: Result<(Variant<String>,), _> = item.method_call(PROPERTIES, "Get", (ITEM, "Title"));
            let panel = client.with_proxy(name.as_str(), PANEL_PATH, Duration::from_secs(2));
            let state: Result<(String,), _> = panel.method_call(APP, "State", ());
            let web: Result<(String,), _> = panel.method_call(WEB, "Pair", ());
            // Nor may it read or clear what phones did.
            let log: Result<(String,), _> = panel.method_call(WEB, "State", ());
            let cleared: Result<(), _> = panel.method_call(WEB, "ClearLog", ());
            let status: Result<(String,), _> = panel.method_call(PANEL, "GetStatus", ());
            let refused = web.is_err() && log.is_err() && cleared.is_err();
            (title.map(|t| t.0.0), state.map_err(|e| e.name().map(str::to_string)), refused, status.is_ok())
        });
        assert!(until(&conn, || asks.is_finished()));
        let (title, state, web, status) = asks.join().unwrap();
        assert_eq!(title.unwrap(), "Trayward");
        assert_eq!(state.unwrap_err().as_deref(), Some("org.freedesktop.DBus.Error.AccessDenied"));
        assert!(web && status);
        assert!(item.clicks().is_empty() && item.requests().is_empty(), "refused calls ask nothing");

        // What changed is said by signals; the same view or state again says nothing.
        let listener = bus.connection();
        listener.add_match_no_cb("type='signal'").unwrap();
        let mut changed = view();
        changed.bars = [Some(10.0), None];
        changed.tooltip = vec!["new".into()];
        changed.attention = false;
        changed.label = "10%".into();
        changed.menu.pop();
        item.show(&conn, changed.clone());
        item.show(&conn, changed);
        item.set_state(&conn, "{\"gpg\":1}".into());
        item.set_state(&conn, "{\"gpg\":1}".into());
        item.set_web(&conn, "{\"on\":true}".into());
        item.set_web(&conn, "{\"on\":true}".into());
        conn.channel().flush();
        let mut members = Vec::new();
        for _ in 0..100 {
            let _ = listener.channel().read_write(Some(Duration::from_millis(10)));
            while let Some(m) = listener.channel().pop_message() {
                if m.sender().is_some_and(|s| *s != *BUS) {
                    members.push(m.member().unwrap().to_string());
                }
            }
            if members.len() >= 9 {
                break;
            }
        }
        assert_eq!(
            members,
            [
                "NewIcon",
                "NewAttentionIcon",
                "NewToolTip",
                "NewStatus",
                "XAyatanaNewLabel",
                "LayoutUpdated",
                "Changed",
                "Changed",
                "Changed"
            ]
        );
        // Trayward's extension came: the item steps back.
        let _shell = bus.serve(SHELL, |_, _| None);
        assert!(until(&conn, || item.shell()));
    }
}
