//! The settings window: a sidebar of pages, as on Windows (`pages.rs`). General has the Linux
//! app's own settings (`prefs.rs`), Claude Code hooks (Trayward's hooks in Claude Code's
//! settings) and starting at login; Extensions switches each optional feature on and off, and
//! only while one is on does its page show in the sidebar: GitLab and GitHub (`forge.rs`), the
//! system monitor (`monitor.rs`), away mode (`away.rs`), MQTT (`mqtt.rs`), the session mailbox
//! and the user's own extensions (`extensions.rs`), the web companion (`web.rs`). Each page has
//! a "?" to its help. Each change is saved at once and the tray told; one that couldn't be saved
//! is said, and its switch or choice goes back. The demo changes nothing of the user's.

use super::pages::{self, PAGES, Which};
use super::{frame, tell_tray, toast};
use crate::i18n::{f, t, tr};
use crate::prefs::{INTERVALS, Language, Prefs, SESSION_POLLS};
use crate::{autostart, hooks};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use trayward_core::{demo, keep, tracking, usage};

/// Puts a switch as the settings say.
type ShowSwitch = Box<dyn Fn(&Prefs)>;

/// What the settings' pages change, and where they say what went wrong (held weakly: a page's
/// rows hold this, and the window holds them).
#[derive(Clone)]
pub struct Settings {
    prefs: Rc<RefCell<Prefs>>,
    /// Puts each switch as the settings say (its row held weakly), for a change another control made.
    switches: Rc<RefCell<Vec<ShowSwitch>>>,
    toasts: glib::WeakRef<adw::ToastOverlay>,
}

impl Settings {
    pub(super) fn new(toasts: &adw::ToastOverlay) -> Settings {
        Settings { prefs: Rc::new(RefCell::new(Prefs::load())), switches: Rc::default(), toasts: toasts.downgrade() }
    }

    /// The settings as they are.
    pub fn get(&self) -> Prefs {
        self.prefs.borrow().clone()
    }

    /// Says `text` in a toast.
    pub fn toast(&self, text: &str) {
        if let Some(toasts) = self.toasts.upgrade() {
            toast(&toasts, text);
        }
    }

    /// Changes the settings with `change`, saves that change and tells the tray. Saved on a
    /// thread into the file as it is then, so what the menu changed meanwhile stays
    /// (`Prefs::save_change`). When it couldn't be saved, a toast says why, the settings are as
    /// they were, and `undo` puts the control that changed them back.
    pub fn change(&self, change: impl FnOnce(&mut Prefs), undo: impl FnOnce() + 'static) {
        let before = self.get();
        change(&mut self.prefs.borrow_mut());
        let after = self.get();
        // Nothing changed (a switch set to what the tray said, or put back): nothing to save.
        if demo::active() || after == before {
            return;
        }
        let me = self.clone();
        let hold = hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let kept = before.clone();
            let saved = gio::spawn_blocking(move || Prefs::save_change(&kept, &after))
                .await
                .unwrap_or_else(|_| Err(t("Failed").to_string()));
            match saved {
                Ok(saved) => {
                    *me.prefs.borrow_mut() = saved;
                    tell_tray();
                }
                Err(e) => {
                    me.toast(&f("The settings couldn't be saved: {0}", &[&e]));
                    *me.prefs.borrow_mut() = before;
                    undo();
                }
            }
        });
    }

    /// [`Settings::change`] for a control that changes what other switches show: they follow, also
    /// back when it couldn't be saved.
    pub fn change_all(&self, change: impl FnOnce(&mut Prefs)) {
        let me = self.clone();
        self.change(change, move || me.show_switches());
        self.show_switches();
    }

    pub(super) fn show_switches(&self) {
        let p = self.get();
        for show in self.switches.borrow().iter() {
            show(&p);
        }
    }

    /// Shows `widget` only while the settings are as `when` says: now, and as an agent's switch
    /// changes ([`Settings::agent`]).
    pub fn visible_while(&self, widget: &impl IsA<gtk::Widget>, when: impl Fn(&Prefs) -> bool + 'static) {
        widget.set_visible(when(&self.prefs.borrow()));
        let shown = widget.clone().upcast::<gtk::Widget>().downgrade();
        self.switches.borrow_mut().push(Box::new(move |p| {
            if let Some(widget) = shown.upgrade() {
                widget.set_visible(when(p));
            }
        }));
    }

    /// An agent's switch: what shows only with it follows at once, and so does what the statistics
    /// count.
    fn agent(
        &self,
        title: &str,
        subtitle: &str,
        get: impl Fn(&Prefs) -> bool + 'static,
        set: impl Fn(&mut Prefs, bool) + 'static,
    ) -> adw::SwitchRow {
        let row = self.switch(title, subtitle, get, set);
        let me = self.clone();
        row.connect_active_notify(move |_| {
            super::agents_switched(&me.get());
            me.show_switches();
        });
        row
    }

    /// A switch for the setting `get` reads and `set` changes; put back when its change couldn't
    /// be saved.
    pub fn switch(
        &self,
        title: &str,
        subtitle: &str,
        get: impl Fn(&Prefs) -> bool + 'static,
        set: impl Fn(&mut Prefs, bool) + 'static,
    ) -> adw::SwitchRow {
        self.switch_asking(title, subtitle, get, set, |_, agreed| agreed())
    }

    /// A [`Settings::switch`] for something with a risk: switched on by the user, it goes back and
    /// `ask` asks over it; it's on once `ask` runs what it's given (the user agreed). Switching it
    /// off isn't asked.
    pub fn switch_asking(
        &self,
        title: &str,
        subtitle: &str,
        get: impl Fn(&Prefs) -> bool + 'static,
        set: impl Fn(&mut Prefs, bool) + 'static,
        ask: impl Fn(&adw::SwitchRow, Box<dyn Fn()>) + 'static,
    ) -> adw::SwitchRow {
        self.switch_guarded(title, subtitle, get, set, (true, ask))
    }

    /// The same for something whose switching off can't be undone: that's asked, switching it on
    /// isn't.
    pub fn switch_off_asking(
        &self,
        title: &str,
        subtitle: &str,
        get: impl Fn(&Prefs) -> bool + 'static,
        set: impl Fn(&mut Prefs, bool) + 'static,
        ask: impl Fn(&adw::SwitchRow, Box<dyn Fn()>) + 'static,
    ) -> adw::SwitchRow {
        self.switch_guarded(title, subtitle, get, set, (false, ask))
    }

    /// A switch that `ask`s before it's put to `guarded` (on or off).
    fn switch_guarded(
        &self,
        title: &str,
        subtitle: &str,
        get: impl Fn(&Prefs) -> bool + 'static,
        set: impl Fn(&mut Prefs, bool) + 'static,
        (guarded, ask): (bool, impl Fn(&adw::SwitchRow, Box<dyn Fn()>) + 'static),
    ) -> adw::SwitchRow {
        let row = switch(title, subtitle, get(&self.prefs.borrow()));
        let (shown, get) = (row.downgrade(), Rc::new(get));
        let now = get.clone();
        self.switches.borrow_mut().push(Box::new(move |p| {
            if let Some(row) = shown.upgrade() {
                row.set_active(now(p));
            }
        }));
        let (me, set, agreed) = (self.clone(), Rc::new(set), Rc::new(Cell::new(false)));
        row.connect_active_notify(move |row| {
            // So already in the settings: put back after a failed save, not the user's.
            let asked = row.is_active() != guarded || get(&me.prefs.borrow()) == guarded;
            if !asked && !agreed.take() {
                row.set_active(!guarded);
                let (agreed, again) = (agreed.clone(), row.downgrade());
                let go = move || {
                    if let Some(row) = again.upgrade() {
                        agreed.set(true);
                        row.set_active(guarded);
                    }
                };
                ask(row, Box::new(go));
                return;
            }
            let (on, set, back) = (row.is_active(), set.clone(), row.downgrade());
            me.change(
                move |p| set(p, on),
                move || {
                    if let Some(row) = back.upgrade() {
                        row.set_active(!on);
                    }
                },
            );
        });
        row
    }

    /// A row that picks one of `choices`, shown by `name`, for the setting `get` reads and `set`
    /// changes; put back when its change couldn't be saved.
    pub fn choice<T: Copy + PartialEq + 'static>(
        &self,
        title: &str,
        subtitle: &str,
        choices: &'static [T],
        get: impl Fn(&Prefs) -> T + 'static,
        name: impl Fn(T) -> String,
        set: impl Fn(&mut Prefs, T) + 'static,
    ) -> adw::ComboRow {
        let at = move |v: T| choices.iter().position(|&c| c == v).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
        let names: Vec<String> = choices.iter().map(|&c| name(c)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let row = adw::ComboRow::builder()
            .title(title)
            .subtitle(subtitle)
            .model(&gtk::StringList::new(&refs))
            .selected(at(get(&self.prefs.borrow())))
            .build();
        let (me, set) = (self.clone(), Rc::new(set));
        row.connect_selected_notify(move |row| {
            let Some(&value) = usize::try_from(row.selected()).ok().and_then(|i| choices.get(i)) else { return };
            let was = at(get(&me.prefs.borrow()));
            let (set, back) = (set.clone(), row.downgrade());
            me.change(
                move |p| set(p, value),
                move || {
                    if let Some(row) = back.upgrade() {
                        row.set_selected(was);
                    }
                },
            );
        });
        row
    }

    /// Runs `op` on the keyring, on a thread (a locked one asks for its password first, and the
    /// window goes on meanwhile); `done` once it worked. When it didn't, a toast says why, as
    /// `failed` words the reason.
    pub fn keyring(
        &self,
        op: impl FnOnce() -> Result<(), String> + Send + 'static,
        failed: fn(&str) -> String,
        done: impl FnOnce() + 'static,
    ) {
        let me = self.clone();
        let hold = hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            match gio::spawn_blocking(op).await {
                Ok(Ok(())) => done(),
                Ok(Err(e)) => me.toast(&failed(&e)),
                Err(_) => me.toast(t("The keyring couldn't be reached")),
            }
        });
    }
}

/// Keeps the program running while it's held, also once its last window closed: a change under way
/// is saved first.
pub fn hold() -> Option<gio::ApplicationHoldGuard> {
    gio::Application::default().map(|app| app.hold())
}

/// The settings window's pages (its stack), to show another.
pub fn pages_of(window: &impl IsA<gtk::Widget>) -> Option<gtk::Stack> {
    let mut stack = vec![window.clone().upcast::<gtk::Widget>()];
    while let Some(w) = stack.pop() {
        if let Ok(pages) = w.clone().downcast::<gtk::Stack>() {
            return Some(pages);
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push(c);
        }
    }
    None
}

/// Shows page `asked` of the settings window's `pages` (one that's off: the Extensions page).
pub fn show_page(pages: &gtk::Stack, asked: &str) {
    pages.set_visible_child_name(pages::opens_on(asked, &Prefs::load()));
}

/// A page in the sidebar: its icon and title, there while the page is.
fn sidebar_row(page: &pages::Page, added: &gtk::StackPage) -> gtk::ListBoxRow {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    line.append(&gtk::Image::from_icon_name(page.icon));
    line.append(&gtk::Label::builder().label(tr(page.title)).xalign(0.0).build());
    let row = gtk::ListBoxRow::builder().child(&line).name(page.name).build();
    added.bind_property("visible", &row, "visible").sync_create().build();
    row
}

/// The sidebar `list` shows and picks the page of `stack`; the extensions' pages come under a
/// line, as on Windows.
fn sidebar(list: &gtk::ListBox, stack: &gtk::Stack) {
    list.set_header_func(|row, before| {
        let under = |row: &gtk::ListBoxRow| pages::of_extension(&row.widget_name());
        let first = under(row) && before.is_some_and(|b| !under(b));
        row.set_header(first.then(|| gtk::Separator::new(gtk::Orientation::Horizontal)).as_ref());
    });
    let pages = stack.downgrade();
    list.connect_row_selected(move |_, row| {
        if let (Some(pages), Some(row)) = (pages.upgrade(), row) {
            pages.set_visible_child_name(&row.widget_name());
        }
    });
    let rows = list.downgrade();
    stack.connect_visible_child_name_notify(move |stack| {
        let (Some(rows), Some(name)) = (rows.upgrade(), stack.visible_child_name()) else { return };
        let mut at = 0;
        while let Some(row) = rows.row_at_index(at) {
            if row.widget_name() == name {
                rows.select_row(Some(&row));
                return;
            }
            at += 1;
        }
    });
}

/// The settings window, on the page `on` (one of [`PAGES`]).
pub fn window(app: &adw::Application, on: &str) -> adw::ApplicationWindow {
    let header = adw::HeaderBar::new();
    let title = adw::WindowTitle::new(t("Trayward settings"), "");
    header.set_title_widget(Some(&title));
    let help = gtk::Button::builder().icon_name("help-about-symbolic").tooltip_text(t("Help")).build();
    header.pack_end(&help);
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).width_request(200).build();
    let scrolled = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build();
    let split = adw::OverlaySplitView::builder().sidebar(&scrolled).content(&stack).build();
    let (window, toasts) = frame(app, t("Trayward settings"), (920, 720), &header, &split, true);
    let settings = Settings::new(&toasts);

    let mut built: Vec<(&pages::Page, gtk::Widget)> = Vec::new();
    for page in &PAGES {
        let content: gtk::Widget = match page.which {
            Which::General => {
                let general = adw::PreferencesPage::new();
                fill(&general, &settings);
                general.upcast()
            }
            Which::Notifications => super::notifications::page(&settings).upcast(),
            Which::Limits => super::limits::page(&settings).upcast(),
            Which::Extensions => extensions_page(&settings, &stack).upcast(),
            Which::Monitor => one(super::monitor::group(&settings)).upcast(),
            Which::Forge => super::forge::page(&settings).upcast(),
            Which::Away => one(super::away::group(&settings)).upcast(),
            Which::Mqtt => one(super::mqtt::group(&settings)).upcast(),
            Which::Mailbox => super::extensions::mailbox_page(&settings).upcast(),
            Which::Web => one(super::web::group(&settings)).upcast(),
            Which::Custom => super::extensions::custom_page(&settings).upcast(),
        };
        built.push((page, content));
    }
    let p = settings.get();
    for (page, content) in built {
        let added = stack.add_titled(&content, Some(page.name), &tr(page.title));
        added.set_visible(pages::shown(page.name, &p));
        list.append(&sidebar_row(page, &added));
    }
    sidebar(&list, &stack);
    // The page shown: its title above, its help behind the "?".
    let shown_title = title.downgrade();
    stack.connect_visible_child_name_notify(move |stack| {
        let name = stack.visible_child_name().map(|n| n.to_string()).unwrap_or_default();
        if let (Some(title), Some(page)) = (shown_title.upgrade(), pages::page(&name)) {
            title.set_subtitle(&tr(page.title));
        }
    });
    let pages_shown = stack.downgrade();
    help.connect_clicked(move |button| {
        let name = pages_shown.upgrade().and_then(|s| s.visible_child_name()).map(|n| n.to_string());
        if let Some(url) = name.as_deref().and_then(pages::help_url) {
            super::open_link(button, &url);
        }
    });
    let first = pages::opens_on(on, &p);
    stack.set_visible_child_name(first);
    title.set_subtitle(&pages::page(first).map(|p| tr(p.title)).unwrap_or_default());
    window
}

/// A page of one group.
fn one(group: adw::PreferencesGroup) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.add(&group);
    page
}

/// The Extensions page: each optional feature's switch, as on Windows; switched on, its page
/// shows in the sidebar (`pages`), switched off it goes.
fn extensions_page(settings: &Settings, pages: &gtk::Stack) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .title(t("Extensions"))
        .description(t("Switched on, an extension adds its page to the list on the left, or its part of the menu."))
        .build();
    // A feature's switch, added, with the page it shows.
    let add = |row: adw::SwitchRow, name: &'static str| {
        let pages = pages.downgrade();
        row.connect_active_notify(move |row| {
            if let Some(page) = pages.upgrade().and_then(|p| p.child_by_name(name).map(|c| p.page(&c))) {
                page.set_visible(row.is_active());
            }
        });
        group.add(&row);
        row
    };
    let feature =
        |title: &str, subtitle: &str, name: &'static str, get: fn(&Prefs) -> bool, set: fn(&mut Prefs, bool)| {
            add(settings.switch(title, subtitle, get, set), name)
        };
    feature(
        t("System monitor"),
        t("Your PC's load next to the limits"),
        "monitor",
        |p| p.monitor.on,
        |p, v| {
            p.monitor.on = v;
        },
    );
    // How glab and gh stand: there or not, and (switched on) logged in or not.
    let forge = feature(t("Merge and pull requests"), "", "forge", |p| p.forge, |p, v| p.forge = v);
    let icon = gtk::Image::new();
    forge.add_suffix(&icon);
    let shown = forge.clone();
    super::follow_state(&forge, move |state| super::show_status(&shown, &icon, &state.forge.line));
    group.add(&gpg_timer(settings));
    feature(
        t("Away mode"),
        t("While you're away, notifications go to your phone too"),
        "away",
        |p| p.away,
        |p, v| {
            p.away = v;
        },
    );
    feature("MQTT", t("Limits, sessions and events to your broker"), "mqtt", |p| p.mqtt, |p, v| p.mqtt = v);
    feature(
        t("Mailbox"),
        t("Mail between Claude sessions in a shared folder"),
        "mailbox",
        |p| p.mailbox,
        |p, v| {
            p.mailbox = v;
        },
    );
    // Switching it on opens a page on the network: asked first, with what it shows.
    let web = settings.switch_asking(
        t("Web companion (experimental)"),
        "",
        |p| p.web,
        |p, v| p.web = v,
        |row, on| {
            super::agree(
                row,
                t("Switch on the web companion?"),
                t(
                    "Paired phones see your limits, your sessions' names and states, and their live views: what the agents write, which can hold your code, file paths and secrets an agent printed.\n\nIt's an early, experimental feature: it may have security flaws or other bugs. On Linux it can't tell a home network from a café's: use it only on a network you trust and that's secured, and only with your own phones.",
                ),
                on,
            );
        },
    );
    let web = add(web, "web");
    // Off: what it is. On: what the phones see.
    let says = |on: bool| {
        if on {
            t("On: your paired phones see your sessions and what agents write")
        } else {
            t("Limits, sessions and live views on your phone; early, for a secured network only")
        }
    };
    web.set_subtitle(says(web.is_active()));
    web.connect_active_notify(move |row| row.set_subtitle(says(row.is_active())));
    feature(
        t("Your custom extensions"),
        t("What your own programs report, through JSON files"),
        "custom",
        |p| p.own_extensions,
        |p, v| p.own_extensions = v,
    );
    page.add(&group);
    page
}

/// A refresh interval as a choice.
fn interval(secs: u32) -> String {
    match secs / 60 {
        1 => t("1 minute").to_string(),
        m => f("{0} minutes", &[&m]),
    }
}

/// The languages, as the choice offers them.
const LANGUAGES: [Language; 3] = [Language::System, Language::English, Language::German];

fn language(l: Language) -> &'static str {
    match l {
        Language::System => t("As the system"),
        Language::English => "English",
        Language::German => "Deutsch",
    }
}

/// A switch row, on or off.
pub(super) fn switch(title: &str, subtitle: &str, on: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(on).build()
}

/// The switch for notifications: the menu has it too.
pub(super) fn notifications(s: &Settings) -> adw::SwitchRow {
    let on = s.switch(
        t("Notifications"),
        t("When a session needs you or is done, and the limit warnings"),
        |p| p.notifications,
        |p, v| p.notifications = v,
    );
    // The menu switches it too: shown as the tray has it (and then nothing to save).
    let (shown, me) = (on.downgrade(), s.clone());
    super::follow_state(&on, move |state| {
        let (Some(now), Some(row)) = (state.menu.notifications, shown.upgrade()) else { return };
        if row.is_active() != now {
            me.prefs.borrow_mut().notifications = now;
            row.set_active(now);
        }
    });
    on
}

/// The switch for the desktop's sounds.
pub(super) fn sounds(s: &Settings) -> adw::SwitchRow {
    s.switch(
        t("Sounds"),
        t("When a session needs you, is done or its cache runs out"),
        |p| p.sounds,
        |p, v| p.sounds = v,
    )
}

/// The choice of the language.
pub(super) fn language_choice(s: &Settings) -> adw::ComboRow {
    s.choice(
        t("Language"),
        t("Takes effect in a window opened after the change"),
        &LANGUAGES,
        |p| p.language,
        |l| language(l).to_string(),
        |p, v| {
            p.language = v;
            trayward_core::i18n::set(v.choice());
        },
    )
}

/// The General page's groups and rows, from the settings as they are.
fn fill(page: &adw::PreferencesPage, s: &Settings) {
    let sessions = adw::PreferencesGroup::builder().title(t("Sessions")).build();
    // Only where the tray can listen for them (the login's runtime folder).
    if hooks::socket().is_some() {
        sessions.add(&claude_code_hooks(s));
    }
    sessions.add(&s.switch(
        t("Hide archived sessions"),
        t("Sessions you archived in VS Code stay out of the menu"),
        |p| p.hide_archived,
        |p, v| p.hide_archived = v,
    ));
    sessions.add(&keep_statistics(s));
    sessions.add(&s.choice(
        t("Check sessions every"),
        t("Less often uses less power"),
        &SESSION_POLLS,
        |p| p.session_poll_secs,
        |secs| f("{0} seconds", &[&secs]),
        |p, v| p.session_poll_secs = v,
    ));
    page.add(&sessions);

    let agents = adw::PreferencesGroup::builder()
        .title(t("Agents"))
        .description(t("Read from their own files, without signing in."))
        .build();
    agents.add(&claude_code(s));
    let codex = codex(s);
    agents.add(&codex);
    let ask = s.switch(
        t("Current Codex limits"),
        t("Asked through Codex, with its own login; off: as of its last use"),
        |p| p.codex_ask,
        |p, v| p.codex_ask = v,
    );
    codex.bind_property("active", &ask, "sensitive").sync_create().build();
    agents.add(&ask);
    let hooks = codex_hooks(s);
    codex.bind_property("active", &hooks, "visible").sync_create().build();
    agents.add(&hooks);
    let copilot = copilot(s);
    agents.add(&copilot);
    let limit = s.switch(
        t("Copilot's monthly limit"),
        t("Asked through gh, with its own login"),
        |p| p.copilot_limit,
        |p, v| p.copilot_limit = v,
    );
    copilot.bind_property("active", &limit, "sensitive").sync_create().build();
    agents.add(&limit);
    page.add(&agents);

    let general = adw::PreferencesGroup::builder().title(t("General")).build();
    general.add(&s.choice(
        t("Refresh usage every"),
        t("The usage API is rate-limited"),
        &INTERVALS,
        |p| p.interval_secs,
        interval,
        |p, v| p.interval_secs = v,
    ));
    general.add(&start_at_login(s));
    general.add(&update_check(s));
    general.add(&language_choice(s));
    // What the first start showed; the window takes this one's place (`show`).
    let again = adw::ActionRow::builder()
        .title(t("Welcome"))
        .subtitle(t("What Trayward does, and the settings to start with"))
        .build();
    let button = gtk::Button::builder().label(t("Show")).valign(gtk::Align::Center).build();
    button.connect_clicked(|_| {
        if let Some(app) = gio::Application::default().and_downcast::<adw::Application>() {
            super::show(&app, super::WELCOME, None);
        }
    });
    again.add_suffix(&button);
    again.set_activatable_widget(Some(&button));
    general.add(&again);
    page.add(&general);
}

/// Keeping the statistics after Claude Code deletes a transcript. Switching it off deletes what was
/// kept, so that's asked first.
fn keep_statistics(s: &Settings) -> adw::SwitchRow {
    s.switch_off_asking(
        t("Keep statistics"),
        t("Even after Claude Code deletes old transcripts"),
        |p| p.keep_stats,
        |p, v| {
            p.keep_stats = v;
            keep::set_enabled(v);
        },
        |row, off| {
            super::question(
                row,
                (
                    t("Delete the kept statistics?"),
                    t(
                        "Trayward deletes what it kept. The numbers of sessions whose transcripts Claude Code has deleted are then gone for good.",
                    ),
                ),
                t("Switch off and delete"),
                adw::ResponseAppearance::Destructive,
                off,
            );
        },
    )
}

/// The GPG key timer: in the menu, how long the key that signs commits stays unlocked; how its
/// setup stands as the tray last looked. An extension without a page of its own, as on Windows.
fn gpg_timer(s: &Settings) -> adw::SwitchRow {
    let row = s.switch(
        t("GPG key timer"),
        t("How long your key stays unlocked"),
        |p| p.gpg_timer,
        |p, v| {
            p.gpg_timer = v;
        },
    );
    let icon = gtk::Image::new();
    row.add_suffix(&icon);
    let shown = row.clone();
    super::follow_state(&row, move |state| super::show_status(&shown, &icon, &state.gpg));
    row
}

/// Claude Code's switch.
pub(super) fn claude_code(s: &Settings) -> adw::SwitchRow {
    s.agent("Claude Code", t("Anthropic's Claude Code: its limits and sessions"), |p| p.claude, |p, v| p.claude = v)
}

/// Codex's switch.
pub(super) fn codex(s: &Settings) -> adw::SwitchRow {
    s.agent("Codex", t("OpenAI's Codex CLI: its limits and sessions"), |p| p.codex, |p, v| p.codex = v)
}

/// Copilot's switch.
pub(super) fn copilot(s: &Settings) -> adw::SwitchRow {
    s.agent("Copilot", t("GitHub Copilot's agent: its sessions"), |p| p.copilot, |p, v| p.copilot = v)
}

/// Claude Code hooks: Trayward's hooks in Claude Code's settings, added or removed.
pub(super) fn claude_code_hooks(s: &Settings) -> adw::SwitchRow {
    outside_switch(
        s,
        t("Claude Code hooks"),
        t("Sessions show as working, needing you or done the moment they are, through hooks in Claude Code's settings"),
        Outside {
            read: || hooks::state(&usage::config_dir()) == tracking::State::On,
            set: |on| crate::program::tray().and_then(|tray| tracking::set_for(&usage::config_dir(), on, &tray)),
            failed: |e| f("Couldn't change the Claude Code hooks: {0}", &[&e]),
            menu: |menu| menu.hooks,
        },
    )
}

/// Codex hooks: Trayward's hooks in Codex's hooks file, added or removed.
pub(super) fn codex_hooks(s: &Settings) -> adw::SwitchRow {
    fn home() -> Result<std::path::PathBuf, String> {
        trayward_core::codex::home().ok_or_else(|| t("Codex isn't used on this PC yet").to_string())
    }
    outside_switch(
        s,
        t("Codex hooks"),
        t(
            "Sessions show the moment they change, and when they need your approval, through hooks in Codex's hooks file; Codex runs them once you trust them there: enter /hooks",
        ),
        Outside {
            read: || {
                let (Ok(home), Ok(tray)) = (home(), crate::program::tray()) else { return false };
                tracking::codex::current(&home, &tray).state == tracking::State::On
            },
            set: |on| crate::program::tray().and_then(|tray| tracking::codex::set(&home()?, on, &tray)),
            failed: |e| f("Couldn't change the Codex hooks: {0}", &[&e]),
            menu: |_| None,
        },
    )
}

/// A switch kept elsewhere than in Trayward's settings: how it's read and set (both on a thread:
/// its file can be on a slow drive), what's said when that failed, and how the tray's menu has it.
struct Outside {
    read: fn() -> bool,
    set: fn(bool) -> Result<(), String>,
    failed: fn(&str) -> String,
    menu: fn(&crate::state::Menu) -> Option<bool>,
}

/// The row of a switch kept elsewhere: off until it's read. The demo reads and changes nothing of
/// the user's.
fn outside_switch(s: &Settings, title: &str, subtitle: &str, kept: Outside) -> adw::SwitchRow {
    let row = switch(title, subtitle, false);
    let quiet = Rc::new(Cell::new(false));
    if !demo::active() {
        // Not to be switched before it says how it stands.
        row.set_sensitive(false);
        let (shown, still) = (row.downgrade(), quiet.clone());
        glib::spawn_future_local(async move {
            let on = gio::spawn_blocking(kept.read).await.unwrap_or(false);
            if let Some(row) = shown.upgrade() {
                show_quietly(&row, &still, on);
                row.set_sensitive(true);
            }
        });
    }
    let (me, back) = (s.clone(), quiet.clone());
    row.connect_active_notify(move |row| {
        if demo::active() || back.get() {
            return;
        }
        let (on, row, me, back) = (row.is_active(), row.downgrade(), me.clone(), back.clone());
        glib::spawn_future_local(async move {
            let set =
                gio::spawn_blocking(move || (kept.set)(on)).await.unwrap_or_else(|_| Err(t("Failed").to_string()));
            if let Err(e) = set {
                me.toast(&(kept.failed)(&e));
                if let Some(row) = row.upgrade() {
                    show_quietly(&row, &back, !on);
                }
            }
            tell_tray();
        });
    });
    follow_menu(&row, &quiet, kept.menu);
    row
}

/// Shows `row` as the tray has its switch in the menu (`of`), without acting on that (`quiet`):
/// switched in the menu, it doesn't stay as it was here.
fn follow_menu(row: &adw::SwitchRow, quiet: &Rc<Cell<bool>>, of: fn(&crate::state::Menu) -> Option<bool>) {
    let (shown, quiet) = (row.downgrade(), quiet.clone());
    super::follow_state(row, move |state| {
        let (Some(now), Some(row)) = (of(&state.menu), shown.upgrade()) else { return };
        if row.is_active() != now && !quiet.get() {
            show_quietly(&row, &quiet, now);
        }
    });
}

/// Puts a switch to `on` without acting on that (`quiet`): as it's kept, or back after a change
/// that failed.
fn show_quietly(row: &adw::SwitchRow, quiet: &Rc<Cell<bool>>, on: bool) {
    quiet.set(true);
    row.set_active(on);
    quiet.set(false);
}

/// The update check: once a day, and now with its button; how it stands as the tray last looked.
fn update_check(s: &Settings) -> adw::SwitchRow {
    let row = s.switch(t("Check for updates"), "", |p| p.update_check, |p, v| p.update_check = v);
    let button = gtk::Button::builder().label(t("Check now")).valign(gtk::Align::Center).build();
    button.connect_clicked(|_| super::tray_call(super::TRAY_APP, "CheckUpdate", None));
    let icon = gtk::Image::new();
    row.add_suffix(&icon);
    row.add_suffix(&button);
    let shown = row.clone();
    super::follow_state(&row, move |state| super::show_status(&shown, &icon, &state.update));
    row
}

/// Start at login: the XDG autostart entry.
pub(super) fn start_at_login(s: &Settings) -> adw::SwitchRow {
    outside_switch(
        s,
        t("Start at login"),
        t("Starts Trayward when you log in"),
        Outside {
            read: autostart::enabled,
            set: autostart::set,
            failed: |e| f("Start at login couldn't be changed: {0}", &[&e]),
            menu: |menu| menu.autostart,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::{self, Choice};

    #[test]
    fn names_the_choices() {
        i18n::set(Choice::English);
        assert_eq!(interval(60), "1 minute");
        assert_eq!(interval(900), "15 minutes");
        assert_eq!(language(Language::System), "As the system");
        // A language's own name, in any language.
        i18n::set(Choice::German);
        assert_eq!(language(Language::English), "English");
        assert_eq!(interval(120), "2 Minuten");
        i18n::set(Choice::English);
    }
}
