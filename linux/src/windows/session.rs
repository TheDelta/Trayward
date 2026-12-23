//! One session's page in the statistics: its numbers, when it ran, its context as it grew, what it
//! started with and loaded, its tools, its own lists of tool calls and files, its models and subagents, the space its files take, the command that resumes it in its folder, and
//! its live view while it runs.

use super::format::{self, count, duration};
use super::statistics::{self, TOP};
use crate::i18n::t;
use adw::prelude::*;
use gtk::{gdk, gio};
use trayward_core::stats::{self, SessionData};
use trayward_core::stats_text::{self, CallFilter};
use trayward_core::transcripts::tokens;

/// Pushes session `id`'s page (titled `title`), counted on a thread.
pub fn open_session(nav: &adw::NavigationView, id: &str, title: &str) {
    let id = id.to_string();
    // Whether it runs now: only then does it have a live view.
    let work = move || {
        let running =
            trayward_core::registry::list(&statistics::roots()[0]).is_some_and(|l| l.iter().any(|l| l.id == id));
        (stats::session(&statistics::roots(), &id), running)
    };
    statistics::push(nav, title, work, |(d, running), nav| match d {
        Some(d) => session_page(d, *running, nav),
        None => adw::StatusPage::builder()
            .icon_name("dialog-question-symbolic")
            .title(t("This session's transcript is gone"))
            .build()
            .upcast(),
    });
}

/// One session's page: its numbers, when it ran, what it started with, its tools and lists, its
/// models and subagents, the space its files take, the command that resumes it in its folder (not once its transcript is gone), and its
/// live view while it runs (`running`; Copilot's have none).
fn session_page(d: &SessionData, running: bool, nav: &adw::NavigationView) -> gtk::Widget {
    let content = statistics::content();
    let s = &d.summary;
    let about = statistics::group(t("This session"));
    if let Some(cwd) = &d.stats.cwd {
        about.add(&statistics::row(t("Project"), Some(cwd), &stats::project_name(cwd)));
    }
    if let (Some(first), Some(last)) = (d.stats.first_at, d.stats.last_at) {
        about.add(&statistics::row(t("Started"), None, &format::when(first)));
        about.add(&statistics::row(t("Last activity"), None, &format::when(last)));
    }
    about.add(&statistics::row(t("Prompts"), None, &count(u64::from(s.prompts))));
    about.add(&statistics::row(
        t("Tokens written"),
        Some(t("Claude's replies, subagents included")),
        &tokens(s.output()),
    ));
    about.add(&statistics::row(t("At API prices"), None, &stats::dollars(s.total_cost())));
    about.add(&statistics::row(t("Time working"), None, &duration(s.working_secs())));
    about.add(&statistics::row(t("Tool calls"), None, &count(u64::from(s.tool_calls))));
    about.add(&statistics::row(t("Errors"), None, &count(u64::from(s.errors))));
    if s.added + s.removed > 0 {
        about.add(&statistics::row(
            t("Lines added and removed"),
            None,
            &format!("+{} −{}", count(s.added), count(s.removed)),
        ));
    }
    if d.kept {
        about.set_description(Some(t("Its transcript is gone: these are the numbers Trayward kept.")));
    }
    content.append(&about);
    if d.context.len() >= 2 {
        let context = statistics::group(t("Context"));
        context.set_description(Some(t("How much Claude read with each reply, as the session went on")));
        let points = d.context.iter().map(|(at, n)| (*at as f64, *n as f64)).collect();
        let name = |p: Option<&(i64, u64)>| {
            p.map(|(at, n)| format!("{} · {}", format::when(*at), tokens(*n))).unwrap_or_default()
        };
        let line = super::charts::line(points, &name(d.context.first()), &name(d.context.last()));
        context.add(&statistics::card(&line));
        content.append(&context);
    }
    content.append(&starting(d));
    content.append(&setup(d));
    if !d.stats.calls.is_empty() {
        content.append(&tools(d, nav));
        content.append(&lists(d, nav));
    }

    if !d.models.is_empty() {
        let models = statistics::group(t("Models"));
        for m in &d.models {
            models.add(&statistics::row(&m.name, Some(&stats::dollars(m.cost)), &tokens(m.output)));
        }
        content.append(&models);
    }
    if !d.agents.is_empty() {
        let agents = statistics::group(t("Subagents"));
        for a in d.agents.iter().take(TOP) {
            let kind = match &a.model {
                Some(model) => format!("{} · {model}", a.kind),
                None => a.kind.clone(),
            };
            agents.add(&statistics::row(&a.description, Some(&kind), &tokens(a.output)));
        }
        content.append(&agents);
    }
    if !d.storage.is_empty() {
        let storage = statistics::group(t("Space on disk"));
        for u in &d.storage {
            storage.add(&statistics::row(
                &trayward_core::lists::session_file_label(u),
                None,
                &stats::bytes(u.size.bytes),
            ));
        }
        content.append(&storage);
    }

    let more = statistics::group(t("More"));
    let resume = d.stats.cwd.as_deref().filter(|_| !d.kept);
    let live = running && !d.kept && !d.id.starts_with(trayward_core::copilot::ID_PREFIX);
    if let Some(cwd) = resume {
        more.add(&resume_row(trayward_core::resume::command(&d.id, cwd, true)));
    }
    if live {
        let live = adw::ActionRow::builder()
            .title(t("Live view"))
            .subtitle(t("Its prompts, replies and tool calls as they come"))
            .build();
        let id = d.id.clone();
        let live = statistics::opens(live, move || {
            let app = gio::Application::default().and_downcast::<adw::Application>();
            if let Some(app) = app {
                super::show_live(&app, &id);
            }
        });
        more.add(&live);
    }
    if resume.is_some() || live {
        content.append(&more);
    }
    statistics::clamped(&content)
}

/// What a session's starting context is made of: estimates of what its transcript lists, and the
/// rest of its first reply's context.
fn starting(d: &SessionData) -> adw::PreferencesGroup {
    let group = statistics::group(t("Starting context"));
    let context = d.stats.starting_context();
    let parts = stats_text::start_parts(&d.stats.setup, context);
    if let Some(context) = context {
        group.set_description(Some(&stats_text::start_note(context)));
    }
    if parts.is_empty() {
        group.add(&statistics::row(t("Not in this transcript."), None, ""));
    } else {
        group.add(&statistics::card(&super::charts::parts(&parts)));
    }
    group
}

/// What a session loaded: skills, MCP servers, agent types, instructions, memory.
fn setup(d: &SessionData) -> adw::PreferencesGroup {
    let group = statistics::group(t("Setup"));
    let rows = stats_text::session_setup_rows(d);
    if rows.is_empty() {
        group.add(&statistics::row(t("Not in this transcript."), None, ""));
    }
    for (name, value) in &rows {
        group.add(&statistics::row(name, None, value));
    }
    group
}

/// The tools a session used most, each opening its calls.
fn tools(d: &SessionData, nav: &adw::NavigationView) -> adw::PreferencesGroup {
    let group = statistics::group(t("Tools"));
    for (tool, n) in stats_text::tool_counts(d.stats.calls.iter()).into_iter().take(TOP) {
        let row = statistics::row(&tool, None, &count(n));
        group.add(&opens_calls(row, d, CallFilter::Tool(tool), nav));
    }
    group
}

/// A session's own lists: its tool calls, and the files it read or changed (if any).
fn lists(d: &SessionData, nav: &adw::NavigationView) -> adw::PreferencesGroup {
    let group = statistics::group(t("Lists"));
    let calls = statistics::row(t("Tool calls"), Some(t("Each call, the newest first")), "");
    group.add(&opens_calls(calls, d, CallFilter::All, nav));
    if d.stats.calls.iter().any(|c| c.path.is_some() && c.error.is_none()) {
        let files = statistics::row(t("Files"), Some(t("Read or changed, the most changed first")), "");
        let (stats, distro, nav) = (d.stats.clone(), d.distro.clone(), nav.clone());
        group.add(&statistics::opens(files, move || {
            let (stats, distro) = (stats.clone(), distro.clone());
            let work = move || stats::session_files(&stats, distro.as_ref());
            statistics::push(&nav, t("Files"), work, |f: &Vec<stats::FileRow>, _| super::lists::files_page(f.clone()));
        }));
    }
    group
}

/// `row`, opening the session's tool calls that `filter` takes.
fn opens_calls(row: adw::ActionRow, d: &SessionData, filter: CallFilter, nav: &adw::NavigationView) -> adw::ActionRow {
    let (stats, nav) = (d.stats.clone(), nav.clone());
    statistics::opens(row, move || {
        let (stats, taken) = (stats.clone(), filter.clone());
        let title = stats.display_title();
        let work = move || {
            let mut calls = stats::session_calls(&stats);
            calls.retain(|c| taken.takes(&c.call));
            calls
        };
        statistics::push(&nav, &filter.title(), work, move |c: &Vec<stats::CallRow>, _| {
            super::lists::calls_page(c.clone(), &title)
        });
    })
}

/// The command that resumes a session, to copy.
fn resume_row(resume: String) -> adw::ActionRow {
    let command = adw::ActionRow::builder().title(t("Resume it")).subtitle(&resume).use_markup(false).build();
    command.set_subtitle_selectable(true);
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(t("Copy"))
        .valign(gtk::Align::Center)
        .build();
    copy.connect_clicked(move |button| {
        if let Some(display) = gdk::Display::default() {
            display.clipboard().set_text(&resume);
        }
        button.set_icon_name("object-select-symbolic");
    });
    command.add_suffix(&copy);
    command
}
