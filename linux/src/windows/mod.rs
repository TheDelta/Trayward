//! The windows a menu can't hold, as `trayward-gtk` (GTK4 and libadwaita, GNOME's look, on any
//! desktop): the settings (`settings.rs`), Welcome on the first start (`welcome.rs`), the statistics (`statistics.rs`) and a session's live
//! view (`live.rs`, `trayward-gtk live <session>`). The tray's
//! menu starts the program with the window's name; a second start hands it to the one that
//! runs (GApplication), which shows that window or brings it to the front.
//!
//! What they show is the core's (`trayward_core::stats`) and the settings file's
//! (`prefs.rs`); after a change they save the file and ask the tray to read it again
//! (`App1.Reload` over D-Bus).

mod agents;
mod away;
mod charts;
mod combine;
mod export;
mod extensions;
mod feed;
mod forge;
mod format;
mod limits;
mod lists;
mod live;
mod monitor;
mod mqtt;
mod notifications;
mod pages;
mod plot;
mod reveal;
mod session;
mod settings;
mod signs;
mod statistics;
mod web;
mod weeks;
mod welcome;

use crate::prefs::Prefs;
use crate::state::State;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use trayward_core::demo;
use trayward_core::provider::Provider;
use trayward_core::status::{Status, Tone};

const APP_ID: &str = "io.github.thedelta.Trayward.Windows";
/// The demo's, so it runs next to the real one.
const DEMO_APP_ID: &str = "io.github.thedelta.Trayward.Windows.Demo";

use pages::{LIVE, PAIR, SETTINGS, STATISTICS, WELCOME, live_id, which};

/// Runs the windows' program; the exit code.
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let demo = args.iter().any(|a| a == "--demo");
    if demo {
        demo::start();
    }
    let prefs = Prefs::load();
    trayward_core::i18n::set(prefs.language.choice());
    // The statistics count what was kept, too.
    trayward_core::keep::set_enabled(prefs.keep_stats);
    count_agents(&prefs);
    let app = adw::Application::builder()
        .application_id(if demo { DEMO_APP_ID } else { APP_ID })
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    // Trayward's icon on every window, once GTK runs (its desktop entry,
    // io.github.thedelta.Trayward.Windows, says the same to the desktop).
    app.connect_startup(|_| gtk::Window::set_default_icon_name("io.github.thedelta.Trayward"));
    app.connect_command_line(|app, line| {
        let args: Vec<String> = line.arguments().iter().filter_map(|a| a.to_str().map(str::to_string)).collect();
        show(app, which(&args), live_id(&args));
        glib::ExitCode::SUCCESS
    });
    // GApplication reads options it knows; ours are words it hands on as they are.
    let which = which(&args);
    let mut forwarded = vec![args.first().map_or("trayward-gtk", String::as_str), which];
    let id = live_id(&args);
    forwarded.extend(id.as_deref().filter(|_| which == LIVE));
    let code = app.run_with_args(&forwarded);
    if code == glib::ExitCode::SUCCESS { 0 } else { 1 }
}

/// The statistics count the agents that are switched on.
fn count_agents(prefs: &Prefs) {
    trayward_core::stats::set_claude_on(prefs.claude);
    trayward_core::codex_stats::set_on(prefs.codex);
    trayward_core::copilot::set_on(prefs.copilot);
}

/// An agent was switched on or off: the statistics count as `prefs` say from now on, those that are
/// open too, and the live views of agents that are off close, which ends their reading.
fn agents_switched(prefs: &Prefs) {
    count_agents(prefs);
    let Some(app) = gio::Application::default().and_downcast::<adw::Application>() else { return };
    for window in app.windows() {
        let name = window.widget_name();
        if name.strip_prefix("live:").is_some_and(|id| !prefs.reads(Provider::of(id))) {
            window.close();
        }
        if name == STATISTICS {
            statistics::start_afresh(&window);
        }
    }
}

/// Shows session `id`'s live view: the one that's open, or a new one.
fn show_live(app: &adw::Application, id: &str) {
    match app.windows().into_iter().find(|w| w.widget_name() == format!("live:{id}")) {
        Some(open) => open.present(),
        None => live::window(app, id).present(),
    }
}

/// Shows the window `name` (for a live view, of session `id`): the one that's open, or a new one.
fn show(app: &adw::Application, name: &str, id: Option<String>) {
    if name == LIVE {
        if let Some(id) = id {
            show_live(app, &id);
        }
        return;
    }
    if let Some(open) = app.windows().into_iter().find(|w| w.widget_name() == name) {
        if name == STATISTICS {
            // Counted again, as on Windows: it may have been open since yesterday.
            statistics::count_again(&open);
        }
        open.present();
        return;
    }
    if name == PAIR {
        web::pairing_window(app, None).present();
        return;
    }
    if name == STATISTICS {
        let window = statistics::window(app);
        window.set_widget_name(name);
        window.present();
        return;
    }
    // Welcome and the settings have the same switches: one of them at a time, so neither shows what
    // the other changed. The new one is there first: the program ends with its last window.
    let instead_of = |other: &str| {
        for window in app.windows().into_iter().filter(|w| w.widget_name() == other) {
            window.close();
        }
    };
    if name == WELCOME {
        welcome::window(app).present();
        instead_of(SETTINGS);
        return;
    }
    // The settings, on the page asked for (one window for all its pages).
    if let Some(open) = app.windows().into_iter().find(|w| w.widget_name() == SETTINGS) {
        if let Some(pages) = settings::pages_of(&open).filter(|_| pages::page(name).is_some()) {
            settings::show_page(&pages, name);
        }
        open.present();
        return;
    }
    let window = settings::window(app, name);
    window.set_widget_name(SETTINGS);
    window.present();
    instead_of(WELCOME);
}

/// The tray's object on the bus.
const TRAY_PATH: &str = "/io/github/thedelta/Trayward";
/// The tray's interface for the windows: reading the settings again, and how what they show stands.
const TRAY_APP: &str = "io.github.thedelta.Trayward.App1";

/// The tray's name on the bus (the demo's runs under its own).
fn tray() -> &'static str {
    if demo::active() { "io.github.thedelta.Trayward.Demo" } else { "io.github.thedelta.Trayward" }
}

/// Asks the tray to do `method` of `interface` (with `args`), without waiting; nothing when it
/// doesn't run.
fn tray_call(interface: &str, method: &str, args: Option<&glib::Variant>) {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
    conn.call(
        Some(tray()),
        TRAY_PATH,
        interface,
        method,
        args,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2000,
        gio::Cancellable::NONE,
        |_| {},
    );
}

/// How `interface` of the tray stands (its `State`, JSON; what this version doesn't know of it is
/// its default), to `then`; `None` when the tray doesn't run or didn't answer.
fn tray_state<T: serde::de::DeserializeOwned + Default>(interface: &str, then: impl FnOnce(Option<T>) + 'static) {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        then(None);
        return;
    };
    conn.call(
        Some(tray()),
        TRAY_PATH,
        interface,
        "State",
        None,
        Some(glib::VariantTy::new("(s)").unwrap_or(glib::VariantTy::STRING)),
        gio::DBusCallFlags::NO_AUTO_START,
        2000,
        gio::Cancellable::NONE,
        move |answer| {
            let text = answer.ok().map(|v| v.child_value(0).get::<String>().unwrap_or_default());
            then(text.map(|text| serde_json::from_str(&text).unwrap_or_default()));
        },
    );
}

/// What a [`Follower`] does with the state it's told (`None`: the tray doesn't run).
type Then<T> = Box<dyn Fn(Option<&T>)>;

/// What follows an interface of the tray for a widget: what it does with the state, and what it
/// listens to; both dropped once the widget's window closes, so nothing it holds stays.
struct Follower<T> {
    then: RefCell<Option<Then<T>>>,
    heard: RefCell<Vec<gio::SignalSubscription>>,
    interface: &'static str,
    widget: glib::WeakRef<gtk::Widget>,
}

impl<T: serde::de::DeserializeOwned + Default + 'static> Follower<T> {
    /// Asks the tray how it stands, while the widget is shown, and hands it on.
    fn ask(self: &Rc<Self>) {
        if self.then.borrow().is_none() || !self.widget.upgrade().is_some_and(|w| w.is_mapped()) {
            return;
        }
        let me = Rc::downgrade(self);
        tray_state(self.interface, move |state: Option<T>| {
            let Some(me) = me.upgrade() else { return };
            if let Some(then) = me.then.borrow().as_ref() {
                then(state.as_ref());
            }
        });
    }

    /// Listens, once, for the tray saying it changed (`Changed`), and for it starting or ending.
    fn listen(self: &Rc<Self>) {
        if !self.heard.borrow().is_empty() || self.then.borrow().is_none() {
            return;
        }
        let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
        let ask = |me: std::rc::Weak<Self>| {
            move |_: gio::DBusSignalRef| {
                if let Some(me) = me.upgrade() {
                    me.ask();
                }
            }
        };
        let flags = gio::DBusSignalFlags::NONE;
        let changed = conn.subscribe_to_signal(
            Some(tray()),
            Some(self.interface),
            Some("Changed"),
            Some(TRAY_PATH),
            None,
            flags,
            ask(Rc::downgrade(self)),
        );
        let owner = conn.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some(tray()),
            flags,
            ask(Rc::downgrade(self)),
        );
        self.heard.replace(vec![changed, owner]);
    }

    /// The widget's window closed: nothing more is asked or heard, and what was kept goes.
    fn end(&self) {
        self.heard.take();
        self.then.take();
    }
}

/// Follows interface `interface` of the tray for `widget`: how it stands whenever `widget` is
/// shown, and again whenever the tray says it changed (`Changed`) or starts or ends; to `then`
/// (`None`: the tray doesn't run). It ends when `widget`'s window closes.
fn follow<T: serde::de::DeserializeOwned + Default + 'static>(
    widget: &impl IsA<gtk::Widget>,
    interface: &'static str,
    then: impl Fn(Option<&T>) + 'static,
) {
    let widget = widget.upcast_ref::<gtk::Widget>();
    let follower = Rc::new(Follower {
        then: RefCell::new(Some(Box::new(then))),
        heard: RefCell::default(),
        interface,
        widget: widget.downgrade(),
    });
    let hooked = Cell::new(false);
    widget.connect_map(move |widget| {
        // Its window, the first time it's shown: closing it ends the following.
        if !hooked.replace(true) {
            if let Some(window) = widget.root().and_downcast::<gtk::Window>() {
                let ended = Rc::downgrade(&follower);
                window.connect_close_request(move |_| {
                    if let Some(follower) = ended.upgrade() {
                        follower.end();
                    }
                    glib::Propagation::Proceed
                });
            }
        }
        follower.listen();
        follower.ask();
    });
}

/// [`follow`]s `App1`: how what the settings and the live view show stands (nothing known while
/// the tray doesn't run).
fn follow_state(widget: &impl IsA<gtk::Widget>, then: impl Fn(&State) + 'static) {
    follow(widget, TRAY_APP, move |state: Option<&State>| then(state.unwrap_or(&State::default())));
}

/// A banner that says Trayward isn't running while it doesn't (what the window shows comes from
/// it), for the top of a window's content.
fn not_running() -> adw::Banner {
    let banner = adw::Banner::new(crate::i18n::t("Trayward isn't running: start it to see how things stand here"));
    let shown = banner.downgrade();
    follow(&banner, TRAY_APP, move |state: Option<&State>| {
        if let Some(banner) = shown.upgrade() {
            banner.set_revealed(state.is_none());
        }
    });
    banner
}

/// A row that says, while the tray says so, that the desktop doesn't tell how long the PC has
/// been idle (KDE Plasma on Wayland, sway, Hyprland): `text` says what that leaves out. Hidden
/// elsewhere. Added to `group`, which is what follows the tray: a hidden row isn't mapped, and would
/// never hear that it's to show.
pub(super) fn add_unknown_idle_row(group: &adw::PreferencesGroup, text: &str) {
    let row = adw::ActionRow::builder()
        .title(crate::i18n::t("Idle time unknown"))
        .subtitle(text)
        .use_markup(false)
        .visible(false)
        .build();
    let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
    icon.add_css_class("warning");
    row.add_suffix(&icon);
    group.add(&row);
    let shown = row.downgrade();
    follow_state(group, move |state| {
        if let Some(row) = shown.upgrade() {
            row.set_visible(state.idle == Some(false));
        }
    });
}

/// Shows `text` in a toast: plain text, never markup (it can hold a path or an error with `&` or
/// `<`, which as markup would show nothing).
pub(super) fn toast(overlay: &adw::ToastOverlay, text: &str) {
    overlay.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
}

/// `text` for a widget that reads markup and has no switch to read plain text (a preferences
/// group's title and description): `&`, `<`, `>` and quotes as entities, so a path, a project's
/// or a session's name shows as it is.
pub(super) fn plain(text: &str) -> String {
    glib::markup_escape_text(text).to_string()
}

/// A row that says, while it is, that the keyring is locked, with Unlock: the tray then asks for its
/// password again, also after its dialog was closed once. For a page whose feature keeps something
/// there. Added to `group`, which follows the tray (see [`add_unknown_idle_row`]).
pub(super) fn add_keyring_row(group: &adw::PreferencesGroup) {
    let row = adw::ActionRow::builder()
        .title(trayward_core::status::keyring_locked())
        .use_markup(false)
        .visible(false)
        .build();
    let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
    icon.add_css_class("warning");
    row.add_prefix(&icon);
    let unlock = gtk::Button::builder().label(crate::i18n::t("Unlock…")).valign(gtk::Align::Center).build();
    unlock.connect_clicked(|_| tray_call(TRAY_APP, "Recheck", None));
    row.add_suffix(&unlock);
    group.add(&row);
    let shown = row.downgrade();
    follow_state(group, move |state| {
        if let Some(row) = shown.upgrade() {
            row.set_visible(state.keyring_locked);
        }
    });
}

/// Asks the running tray to read the settings again; nothing when it doesn't run. Not in the
/// demo, which saves nothing.
fn tell_tray() {
    if !demo::active() {
        tray_call(TRAY_APP, "Reload", None);
    }
}

/// Shows a status line the tray sent as `row`'s subtitle, with an icon at its end (`icon`) for
/// one that needs a look or failed (one that works starts with ✓). The line can hold paths, host
/// names and errors: never read as markup.
fn show_status(row: &impl IsA<adw::ActionRow>, icon: &gtk::Image, line: &Status) {
    row.upcast_ref::<adw::ActionRow>().set_use_markup(false);
    row.set_subtitle(&line.text);
    for class in ["warning", "error"] {
        icon.remove_css_class(class);
    }
    let (name, class) = match line.tone {
        Tone::Warn => ("dialog-warning-symbolic", "warning"),
        Tone::Bad => ("dialog-error-symbolic", "error"),
        Tone::Plain | Tone::Busy | Tone::Info | Tone::Good => ("", ""),
    };
    icon.set_icon_name(Some(name));
    icon.set_visible(!name.is_empty());
    if !class.is_empty() {
        icon.add_css_class(class);
    }
}

/// Rows made of what the tray says: made anew only when that changed (a row made again whenever
/// the tray says something would lose the focus and what's open on it).
pub(crate) struct Rows<K, W> {
    made_of: std::cell::RefCell<Option<K>>,
    rows: std::cell::RefCell<Vec<W>>,
}

impl<K, W> Default for Rows<K, W> {
    fn default() -> Rows<K, W> {
        Rows { made_of: std::cell::RefCell::new(None), rows: std::cell::RefCell::default() }
    }
}

impl<K: PartialEq + Clone, W> Rows<K, W> {
    /// Makes the rows anew unless they're made of `key` already: the old ones are handed to
    /// `remove`, `make` gives the new ones. Whether it did.
    pub(crate) fn renew(&self, key: &K, remove: impl Fn(&W), make: impl FnOnce() -> Vec<W>) -> bool {
        if self.made_of.borrow().as_ref() == Some(key) {
            return false;
        }
        for row in self.rows.take() {
            remove(&row);
        }
        let made = make();
        self.rows.replace(made);
        self.made_of.replace(Some(key.clone()));
        true
    }

    /// Each row as last made, with its place.
    pub(crate) fn each(&self, mut then: impl FnMut(usize, &W)) {
        for (at, row) in self.rows.borrow().iter().enumerate() {
            then(at, row);
        }
    }
}

/// Opens `url` (https only: the docs' help) in the default browser, from `from`'s window.
fn open_link(from: &impl IsA<gtk::Widget>, url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let parent = from.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(url).launch(parent.as_ref(), gio::Cancellable::NONE, |_| {});
}

/// The red Remove button with a waste bin, as everywhere something saved is forgotten: it asks
/// first (`heading`, what it means: `body`), and `then` runs only when Remove is chosen.
fn remove_button(heading: &str, body: &str, then: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(crate::i18n::t("Remove"))
        .valign(gtk::Align::Center)
        .css_classes(["destructive-action"])
        .build();
    let (heading, body, then) = (heading.to_string(), body.to_string(), Rc::new(then));
    button.connect_clicked(move |button| {
        let then = then.clone();
        confirm(button, &heading, &body, crate::i18n::t("Remove"), move || then());
    });
    button
}

/// Asks before something saved is forgotten, as Remove does everywhere: `heading`, what it
/// means (`body`), and the red button's `action`; `then` runs only when that's chosen.
fn confirm(over: &impl IsA<gtk::Widget>, heading: &str, body: &str, action: &str, then: impl Fn() + 'static) {
    question(over, (heading, body), action, adw::ResponseAppearance::Destructive, then);
}

/// Asks before something with a risk is switched on, as on Windows: `heading`, what it lets
/// happen (`body`); `then` runs only when the user agrees.
fn agree(over: &impl IsA<gtk::Widget>, heading: &str, body: &str, then: impl Fn() + 'static) {
    question(over, (heading, body), crate::i18n::t("Switch on"), adw::ResponseAppearance::Default, then);
}

/// A question over `over`'s window, its heading and body, with Cancel (also what Enter and Escape
/// choose) and `action`, which alone runs `then`.
fn question(
    over: &impl IsA<gtk::Widget>,
    (heading, body): (&str, &str),
    action: &str,
    look: adw::ResponseAppearance,
    then: impl Fn() + 'static,
) {
    let parent = over.root().and_downcast::<gtk::Window>();
    let dialog = adw::MessageDialog::new(parent.as_ref(), Some(heading), Some(body));
    dialog.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("do", action)]);
    dialog.set_response_appearance("do", look);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, move |_, response| {
        if response == "do" {
            then();
        }
    });
    dialog.present();
}

/// A window with a header bar over `content`, and room for short messages (toasts); one that
/// shows what the tray says (`from_tray`) says under its header bar when the tray doesn't run.
fn frame(
    app: &adw::Application,
    title: &str,
    size: (i32, i32),
    header: &adw::HeaderBar,
    content: &impl IsA<gtk::Widget>,
    from_tray: bool,
) -> (adw::ApplicationWindow, adw::ToastOverlay) {
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(content));
    let view = adw::ToolbarView::new();
    view.add_top_bar(header);
    if from_tray {
        view.add_top_bar(&not_running());
    }
    view.set_content(Some(&toasts));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .default_width(size.0)
        .default_height(size.1)
        .content(&view)
        .build();
    (window, toasts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_for_markup_shows_as_it_is() {
        assert_eq!(plain("R&D <old> \"x\""), "R&amp;D &lt;old&gt; &quot;x&quot;");
        assert_eq!(plain("~/.claude"), "~/.claude");
    }
}
