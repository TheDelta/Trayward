//! The statistics window: what Claude Code did in a period (today, the last 7 or 30 days, all
//! time), from its transcripts as the core counts them (`trayward_core::stats::overview`):
//! the totals, the projects, the models, the tools and commands, the sessions that wrote the
//! most. Counting can take seconds: it runs on a thread, with a spinner meanwhile.

use super::format::{count, duration};
use super::frame;
use crate::i18n::{f, t};
use adw::prelude::*;
use gtk::{gio, glib};
use std::collections::HashSet;
use trayward_core::registry::Source;
use trayward_core::stats::{self, Overview, Period};
use trayward_core::transcripts::tokens;
use trayward_core::{os, timefmt, usage, vscode_state};

/// How many of a list are shown.
const TOP: usize = 10;

/// The statistics window.
pub fn window(app: &adw::Application) -> adw::ApplicationWindow {
    let header = adw::HeaderBar::new();
    let periods = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    periods.add_css_class("linked");
    header.set_title_widget(Some(&periods));
    let stack = gtk::Stack::new();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build();
    let waiting = gtk::Box::new(gtk::Orientation::Vertical, 0);
    waiting.set_valign(gtk::Align::Center);
    waiting.append(&spinner);
    stack.add_named(&waiting, Some("waiting"));
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).build();
    stack.add_named(&scroll, Some("shown"));
    let (window, _toasts) = frame(app, t("Trayward statistics"), (720, 760), &header, &stack);

    let mut first: Option<gtk::ToggleButton> = None;
    for period in Period::ALL {
        let button = gtk::ToggleButton::with_label(t(period.label()));
        button.set_group(first.as_ref());
        let (stack, scroll) = (stack.clone(), scroll.clone());
        button.connect_toggled(move |b| {
            if b.is_active() {
                load(period, &stack, &scroll);
            }
        });
        periods.append(&button);
        first.get_or_insert(button);
    }
    // The last 7 days first, as on Windows.
    if let Some(week) = periods.first_child().and_then(|c| c.next_sibling()).and_downcast::<gtk::ToggleButton>() {
        week.set_active(true);
    }
    window
}

thread_local! {
    /// Which count was asked for last: an earlier one that ends after it isn't shown.
    static ASKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts `period` on a thread and shows it, unless another period was asked for meanwhile.
fn load(period: Period, stack: &gtk::Stack, scroll: &gtk::ScrolledWindow) {
    stack.set_visible_child_name("waiting");
    let asked = ASKED.with(|a| {
        a.set(a.get() + 1);
        a.get()
    });
    let (stack, scroll) = (stack.clone(), scroll.clone());
    glib::spawn_future_local(async move {
        let Ok(o) = gio::spawn_blocking(move || count_period(period)).await else { return };
        if ASKED.with(std::cell::Cell::get) != asked {
            return;
        }
        scroll.set_child(Some(&page(&o)));
        stack.set_visible_child_name("shown");
    });
}

/// Everything in `period`, over this PC's Claude Code.
fn count_period(period: Period) -> Overview {
    let roots = [Source { distro: None, config_dir: usage::config_dir() }];
    let now = os::now_ms() / 1000;
    let offset = timefmt::offsets();
    let from = period.start(stats::day_start_at(now, &offset), &offset);
    let archived: HashSet<String> = vscode_state::archived_sessions().unwrap_or_default();
    stats::overview(&roots, from, now + 1, &offset, &archived)
}

/// A row: a title, what it's about and its number, all shown as text (never as markup: names
/// come from the user's projects).
fn row(title: &str, subtitle: Option<&str>, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).use_markup(false).build();
    if let Some(s) = subtitle {
        row.set_subtitle(s);
    }
    let label = gtk::Label::new(Some(value));
    label.add_css_class("numeric");
    row.add_suffix(&label);
    row
}

fn group(title: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder().title(title).build()
}

/// The page of an overview.
fn page(o: &Overview) -> gtk::Widget {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
    content.set_margin_top(24);
    content.set_margin_bottom(24);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let s = &o.summary;
    if o.sessions == 0 && s.prompts == 0 {
        let empty = adw::StatusPage::builder()
            .icon_name("document-open-recent-symbolic")
            .title(t("Nothing in this period"))
            .description(t("Claude Code's sessions show here once there are some."))
            .build();
        return empty.upcast();
    }

    let totals = group(t("Totals"));
    totals.add(&row(t("Sessions"), None, &count(u64::from(o.sessions))));
    totals.add(&row(t("Prompts"), None, &count(u64::from(s.prompts))));
    totals.add(&row(t("Tokens written"), Some(t("Claude's replies, subagents included")), &tokens(s.output())));
    totals.add(&row(
        t("At API prices"),
        Some(t("What it would have cost without a subscription")),
        &stats::dollars(s.total_cost()),
    ));
    totals.add(&row(t("Time working"), None, &duration(s.working_secs())));
    totals.add(&row(t("Tool calls"), None, &count(u64::from(s.tool_calls))));
    totals.add(&row(t("Errors"), None, &count(u64::from(s.errors))));
    content.append(&totals);

    if !o.projects.is_empty() {
        let projects = group(t("Projects"));
        for p in o.projects.iter().take(TOP) {
            let sessions =
                if p.sessions == 1 { f("{0} session", &[&p.sessions]) } else { f("{0} sessions", &[&p.sessions]) };
            projects.add(&row(&p.name, Some(&sessions), &tokens(p.output)));
        }
        content.append(&projects);
    }
    if !o.models.is_empty() {
        let models = group(t("Models"));
        for m in o.models.iter().take(TOP) {
            models.add(&row(&m.name, Some(&stats::dollars(m.cost)), &tokens(m.output)));
        }
        content.append(&models);
    }
    for (title, list) in [(t("Tools"), &o.tools), (t("Commands"), &o.commands)] {
        if list.is_empty() {
            continue;
        }
        let g = group(title);
        for (name, n) in list.iter().take(TOP) {
            g.add(&row(name, None, &count(u64::from(*n))));
        }
        content.append(&g);
    }
    if !o.top.is_empty() {
        let top = group(t("Sessions that wrote the most"));
        for session in o.top.iter().take(TOP) {
            top.add(&row(&session.title, Some(&session.project), &tokens(session.output)));
        }
        content.append(&top);
    }
    adw::Clamp::builder().maximum_size(720).child(&content).build().upcast()
}
