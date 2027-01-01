//! The Welcome window: what Trayward opens on its first start (and again from General →
//! Welcome), as on Windows: a few words on what Trayward does, which agents it found, each
//! agent's switch and hooks, and the settings worth a look on day one. They're the same rows as on the General page
//! (`settings.rs` makes both); nothing is switched on here that the user didn't click.

use super::settings::{self, Settings};
use super::{WELCOME, frame, pages, show};
use crate::hooks;
use crate::i18n::t;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;
use trayward_core::demo;
use trayward_core::status::Tone;
use trayward_core::welcome::{Agents, agents_line};

/// The Welcome window.
pub fn window(app: &adw::Application) -> adw::ApplicationWindow {
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new("Trayward", "")));
    let help = gtk::Button::builder().icon_name("help-about-symbolic").tooltip_text(t("Help")).build();
    help.connect_clicked(|button| {
        if let Some(url) = pages::help_url(WELCOME) {
            super::open_link(button, &url);
        }
    });
    header.pack_end(&help);

    let page = adw::PreferencesPage::builder().vexpand(true).build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&page);
    let (window, toasts) = frame(app, t("Welcome to Trayward"), (640, 720), &header, &content, true);
    window.set_widget_name(WELCOME);
    let s = Settings::new(&toasts);

    let words = adw::PreferencesGroup::new();
    let says = gtk::Box::new(gtk::Orientation::Vertical, 8);
    says.append(&line(t("Welcome to Trayward"), "title-1"));
    says.append(&line(
        t(
            "Trayward keeps watch over your AI coding agents from the top bar or the tray: your usage limits at a glance, your sessions one click away, and a notification or a sound when a session needs you or is done. Click it for the details and the settings.",
        ),
        "",
    ));
    let found = line("", "");
    says.append(&found);
    says.append(&line(t("All of this can be changed later in the settings."), "dim-label"));
    words.add(&says);
    page.add(&words);

    // Each agent's switch, and its hooks: they only mean something where it's used and switched on,
    // and where the tray can listen for them.
    let used = Rc::new(Cell::new(Agents::default()));
    let listens = hooks::socket().is_some();
    let agents = adw::PreferencesGroup::new();
    agents.add(&settings::claude_code(&s));
    let claude_hooks = settings::claude_code_hooks(&s);
    let of = used.clone();
    s.visible_while(&claude_hooks, move |p| p.claude && of.get().claude && listens);
    agents.add(&claude_hooks);
    agents.add(&settings::codex(&s));
    let codex_hooks = settings::codex_hooks(&s);
    let of = used.clone();
    s.visible_while(&codex_hooks, move |p| p.codex && of.get().codex && listens);
    agents.add(&codex_hooks);
    agents.add(&settings::copilot(&s));
    page.add(&agents);

    let first = adw::PreferencesGroup::new();
    first.add(&settings::start_at_login(&s));
    first.add(&settings::notifications(&s));
    first.add(&settings::sounds(&s));
    first.add(&settings::language_choice(&s));
    page.add(&first);
    look_for_agents(&found, &s, used);

    // Done: on to the rest of the settings, or straight to work.
    let buttons = gtk::Box::builder().spacing(12).halign(gtk::Align::End).build();
    for margin in [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_end] {
        margin(&buttons, 18);
    }
    let all = gtk::Button::with_label(t("All settings"));
    let start = gtk::Button::with_label(t("Get started"));
    start.add_css_class("suggested-action");
    buttons.append(&all);
    buttons.append(&start);
    content.append(&buttons);
    let app = app.downgrade();
    all.connect_clicked(move |_| {
        // The settings take this window's place (`show`).
        if let Some(app) = app.upgrade() {
            show(&app, "general", None);
        }
    });
    let shown = window.downgrade();
    start.connect_clicked(move |_| {
        if let Some(window) = shown.upgrade() {
            window.close();
        }
    });
    window.set_default_widget(Some(&start));
    gtk::prelude::GtkWindowExt::set_focus(&window, Some(&start));
    window
}

/// A line of the page's words, in the style `class`.
fn line(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).wrap(true).xalign(0.0).build();
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

/// Says in `found` which agents are on this PC, and keeps them in `used`, for which hooks show:
/// looked up on a thread, the folders may be on a slow drive. The demo reads nothing of the user's: its
/// agents are the ones it shows.
fn look_for_agents(found: &gtk::Label, s: &Settings, used: Rc<Cell<Agents>>) {
    say(found, None);
    let (found, s) = (found.downgrade(), s.clone());
    glib::spawn_future_local(async move {
        let agents = match demo::active() {
            true => Agents { claude: true, codex: true, copilot: true },
            false => gio::spawn_blocking(Agents::find).await.unwrap_or_default(),
        };
        if let Some(found) = found.upgrade() {
            say(&found, Some(agents));
            used.set(agents);
            s.show_switches();
        }
    });
}

/// Puts what's known of the agents into `label`, in its tone's colour.
fn say(label: &gtk::Label, agents: Option<Agents>) {
    let line = agents_line(agents);
    label.set_label(&line.text);
    label.remove_css_class("accent");
    label.remove_css_class("success");
    label.add_css_class(if line.tone == Tone::Good { "success" } else { "accent" });
}
