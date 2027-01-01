//! One session's page in the statistics: its numbers, when it ran, its context as it grew, what it
//! started with and loaded, its tools, its own lists of tool calls and files, its models and subagents, the space its files take, the command that resumes it in its folder, and
//! its live view while it runs.

use super::format::{self, count, duration};
use super::statistics::{self, TOP};
use crate::i18n::{f, t};
use adw::prelude::*;
use gtk::{gdk, gio};
use trayward_core::codex;
use trayward_core::provider::Provider;
use trayward_core::stats::{self, SessionData};
use trayward_core::stats_text::{self, CallFilter};
use trayward_core::transcripts::tokens;

/// Pushes session `id`'s page (titled `title`), counted on a thread.
pub fn open_session(nav: &adw::NavigationView, id: &str, title: &str) {
    let id = id.to_string();
    // Whether it runs now: only then does it have a live view.
    let work = move || {
        let running = trayward_core::registry::list(&statistics::roots()[0])
            .is_some_and(|l| l.iter().any(|l| l.id == id))
            || codex::home().is_some_and(|home| codex::process_of(&home, &id).is_some());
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
/// models and subagents, the space its files take, the command that resumes it in its folder (not
/// once its transcript is gone), and its live view while it runs (`running`; Copilot's have none).
fn session_page(d: &SessionData, running: bool, nav: &adw::NavigationView) -> gtk::Widget {
    let content = statistics::content();
    let s = &d.summary;
    let about = statistics::group(t("This session"));
    let who = Provider::of(&d.id);
    let agent = statistics::row(t("Agent"), Some(who.name()), "");
    agent.add_suffix(&super::signs::sign(who));
    about.add(&agent);
    if let Some(cwd) = &d.stats.cwd {
        about.add(&statistics::row(t("Project"), Some(cwd), &stats::project_name(cwd)));
    }
    if let (Some(first), Some(last)) = (d.stats.first_at, d.stats.last_at) {
        about.add(&statistics::row(t("Started"), None, &format::when(first)));
        about.add(&statistics::row(t("Last activity"), None, &format::when(last)));
    }
    about.add(&statistics::row(t("Prompts"), None, &count(u64::from(s.prompts))));
    about.add(&statistics::row(t("Replies"), None, &count(u64::from(s.replies))));
    let turns = Some(t("Prompts that were worked on."));
    about.add(&statistics::row(t("Turns"), turns, &count(s.turns.len() as u64)));
    statistics::turn_times(&about, s);
    let written = statistics::row(t("Tokens written"), Some(t("Replies, subagents included")), &tokens(s.output()));
    written.set_tooltip_text(Some(&stats_text::written_tip(s)));
    about.add(&written);
    about.add(&statistics::from_cache(s));
    let price = statistics::row(t("At API prices"), None, &stats::dollars(s.total_cost()));
    price.set_tooltip_text(Some(&stats_text::price_tip(s)));
    about.add(&price);
    let worked = statistics::row(t("Time working"), None, &duration(s.working_secs()));
    worked.set_tooltip_text(Some(t(statistics::TIME_WORKING)));
    about.add(&worked);
    let compactions = statistics::row(t("Compactions"), None, &count(u64::from(s.compactions)));
    compactions.set_tooltip_text(Some(t("Times the conversation was summarised to make room in the context.")));
    about.add(&compactions);
    about.add(&statistics::row(t("Tool calls"), None, &count(u64::from(s.tool_calls))));
    let errors = statistics::row(t("Errors"), None, &count(u64::from(s.errors)));
    about.add(&if s.errors > 0 { opens_calls(errors, d, CallFilter::Failed, nav) } else { errors });
    if d.kept {
        about.set_description(Some(t("Its transcript is gone: these are the numbers Trayward kept.")));
    }
    content.append(&about);
    content.append(&statistics::did(s, |files| if s.files_changed > 0 { opens_files(files, d, nav) } else { files }));
    if d.context.len() >= 2 {
        let context = statistics::group(t("Context"));
        let about = t("How much was read with each reply, as the session went on");
        context.set_description(Some(&format!("{about} · {}", stats_text::context_note(d))));
        let points = d.context.iter().map(|(at, n)| (*at as f64, *n as f64)).collect();
        let name = |p: Option<&(i64, u64)>| {
            p.map(|(at, n)| format!("{} · {}", format::when(*at), tokens(*n))).unwrap_or_default()
        };
        let read = d.context.clone();
        let tip = move |i: usize| {
            let (at, n) = read.get(i)?;
            Some(format!("{}\n{}", format::when(*at), f("{0} tokens of context", &[&tokens(*n)])))
        };
        let line = super::charts::line(points, tip, &name(d.context.first()), &name(d.context.last()));
        context.add(&statistics::card(&line));
        content.append(&context);
    }
    let by_kind = statistics::group(t("Tokens"));
    by_kind.set_description(Some(&stats_text::thinking_note(s)));
    by_kind.add(&statistics::card(&super::charts::token_parts(&stats_text::token_parts(s))));
    content.append(&by_kind);
    if let Some(hours) = hours(d) {
        content.append(&hours);
    }
    content.append(&starting(d));
    content.append(&statistics::setup("", &stats_text::session_setup_rows(d)));
    if !d.stats.calls.is_empty() {
        content.append(&tools(d, nav));
        content.append(&lists(d, nav));
    }
    turns_and_failures(d, nav, &content);

    if !d.models.is_empty() {
        content.append(&statistics::models(&d.models));
    }
    // A kept session has its subagents' numbers, not the subagents themselves.
    let agents = stats_text::agent_rows(d);
    if !agents.is_empty() {
        let group = statistics::group(t("Subagents"));
        for (name, value) in &agents {
            group.add(&statistics::row(name, None, value));
        }
        content.append(&group);
    }
    if !d.agents.is_empty() {
        content.append(&super::agents::map(d));
    }
    if !d.storage.is_empty() {
        let storage = statistics::group(t("Space on disk"));
        let total = d.storage.iter().map(|u| u.size.bytes).sum();
        storage.set_description(Some(&f("{0} on disk", &[&stats::bytes(total)])));
        for u in &d.storage {
            let label = trayward_core::lists::session_file_label(u);
            let row = statistics::row(&label, None, &stats::bytes(u.size.bytes));
            storage.add(&super::reveal::shows(row, &u.path));
        }
        content.append(&storage);
    }

    let more = statistics::group(t("More"));
    let resume = d.stats.cwd.as_deref().filter(|_| !d.kept);
    let live = running && !d.kept && who.has_live_view();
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
        group.add(&statistics::card(&super::charts::start_parts(&parts)));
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
        group.add(&opens_files(files, d, nav));
    }
    group
}

/// `row`, opening the files the session read or changed.
fn opens_files(row: adw::ActionRow, d: &SessionData, nav: &adw::NavigationView) -> adw::ActionRow {
    let (stats, distro, nav) = (d.stats.clone(), d.distro.clone(), nav.clone());
    statistics::opens(row, move || {
        let (stats, distro) = (stats.clone(), distro.clone());
        let work = move || stats::session_files(&stats, distro.as_ref());
        statistics::push(&nav, t("Files"), work, |f: &Vec<stats::FileRow>, _| super::lists::files_page(f.clone()));
    })
}

/// How many of a session's active hours its chart shows, the latest.
const HOURS: usize = 36;

/// What the session itself wrote per hour, its active hours only.
fn hours(d: &SessionData) -> Option<adw::PreferencesGroup> {
    let all: Vec<_> = stats::hourly(&d.stats, &trayward_core::timefmt::offsets()).into_iter().collect();
    let shown = all.get(all.len().saturating_sub(HOURS)..)?;
    let (first, last) = (shown.first()?, shown.last()?);
    let group = statistics::group(t("Tokens written per hour"));
    group.set_description(Some(&stats_text::plural(all.len() as u64, "{0} active hour", "{0} active hours")));
    let tips = shown.iter().map(|(at, a)| {
        format!("{}\n{}", stats_text::bucket_title(*at, stats::HOUR), stats_text::activity_lines(a).join("\n"))
    });
    let values = shown.iter().map(|(_, a)| a.output as f64).collect();
    let bars = super::charts::bars(values, tips.collect(), &format::when(first.0), &format::when(last.0));
    group.add(&statistics::card(&bars));
    Some(group)
}

/// How many of the longest turns and common failures a session's page shows.
const MOST: usize = 5;

/// The session's longest turns, and its most frequent failures, each opening the calls that
/// failed alike.
fn turns_and_failures(d: &SessionData, nav: &adw::NavigationView, content: &gtk::Box) {
    let longest = stats::longest_turns(&d.stats, MOST);
    if !longest.is_empty() {
        let turns = statistics::group(t("Longest turns"));
        turns.set_description(Some(t("From a prompt to its last step")));
        for turn in &longest {
            turns.add(&super::lists::turn_row(turn, None));
        }
        content.append(&turns);
    }
    let failures = stats::failures(d.stats.calls.iter());
    if !failures.is_empty() {
        let common = statistics::group(t("Common failures"));
        common.set_description(Some(t("Alike errors grouped")));
        for failure in failures.iter().take(MOST) {
            let row = super::lists::failure_row(failure);
            common.add(&opens_calls(row, d, CallFilter::Error(failure.signature.clone()), nav));
        }
        content.append(&common);
    }
}

/// `row`, opening the session's tool calls, those `filter` takes shown first.
fn opens_calls(row: adw::ActionRow, d: &SessionData, filter: CallFilter, nav: &adw::NavigationView) -> adw::ActionRow {
    let (stats, nav) = (d.stats.clone(), nav.clone());
    statistics::opens(row, move || {
        let (stats, filter) = (stats.clone(), filter.clone());
        let title = stats.display_title();
        let work = move || stats::session_calls(&stats);
        statistics::push(&nav, &filter.title(), work, move |c: &Vec<stats::CallRow>, nav| {
            super::lists::calls_page(c.clone(), &title, &filter, nav)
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
