//! One session's page in the statistics: its numbers, when it ran, its context as it grew, its
//! models and subagents, the space its files take, the command that resumes it in its folder, and
//! its live view while it runs.

use super::format::{self, count, duration};
use super::statistics;
use crate::i18n::t;
use adw::prelude::*;
use gtk::{gdk, gio};
use trayward_core::stats::{self, SessionData};
use trayward_core::transcripts::tokens;

/// How many of a list are shown.
const TOP: usize = 10;

/// Pushes session `id`'s page (titled `title`), counted on a thread.
pub fn open_session(nav: &adw::NavigationView, id: &str, title: &str) {
    let id = id.to_string();
    // Whether it runs now: only then does it have a live view.
    let work = move || {
        let running =
            trayward_core::registry::list(&statistics::roots()[0]).is_some_and(|l| l.iter().any(|l| l.id == id));
        (stats::session(&statistics::roots(), &id), running)
    };
    statistics::push(nav, title, work, |(d, running), _| match d {
        Some(d) => session_page(d, *running),
        None => adw::StatusPage::builder()
            .icon_name("dialog-question-symbolic")
            .title(t("This session's transcript is gone"))
            .build()
            .upcast(),
    });
}

/// One session's page: its numbers, when it ran, its models and subagents, the space its files
/// take, the command that resumes it in its folder (not once its transcript is gone), and its
/// live view while it runs (`running`; Copilot's have none).
fn session_page(d: &SessionData, running: bool) -> gtk::Widget {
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
