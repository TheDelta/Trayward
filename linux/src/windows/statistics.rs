//! The statistics window: what Claude Code did in a period (today, the last 7 or 30 days, all
//! time), from its transcripts as the core counts them (`trayward_core::stats::overview`):
//! the totals, a chart of when Claude wrote and the week's busy hours (`charts.rs`), the
//! projects, the models, the tools and commands, the sessions that wrote the most, and the lists
//! of tool calls, files, sessions and projects (`lists.rs`). A project or a session opens a page
//! of its own, and so do the weeks (Monday to Sunday, or the weekly limit's from reset to reset);
//! a session's page opens its live view (`live.rs`). Each list and overview can be saved as CSV
//! (`export.rs`), as on Windows. Counting can take seconds: it runs on a thread, with a spinner
//! meanwhile.

use super::format::{count, duration};
use crate::i18n::{f, t};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::collections::HashSet;
use trayward_core::alerts::{self, Week};
use trayward_core::export::{self as csv, kind_of};
use trayward_core::forecast::{self, LimitWeek};
use trayward_core::lists::{FileSort, LimitSort, ProjectSort, SessionSort, WeekSort};
use trayward_core::registry::Source;
use trayward_core::stats::{self, Overview, Period, SessionData, SessionInfo};
use trayward_core::transcripts::tokens;
use trayward_core::{os, store, timefmt, usage, vscode_state};

/// How many of a list are shown.
const TOP: usize = 10;

/// The statistics window: the period's overview, and the pages it opens over it.
pub fn window(app: &adw::Application) -> adw::ApplicationWindow {
    let nav = adw::NavigationView::new();
    let header = adw::HeaderBar::new();
    let periods = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    periods.add_css_class("linked");
    header.set_title_widget(Some(&periods));
    let weeks = gtk::Button::builder().icon_name("x-office-calendar-symbolic").tooltip_text(t("Weeks")).build();
    header.pack_end(&weeks);
    let (stack, scroll) = loading();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&stack));
    nav.add(&adw::NavigationPage::builder().title(t("Statistics")).child(&view).build());
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(t("Trayward statistics"))
        .default_width(720)
        .default_height(760)
        .content(&nav)
        .build();

    let mut first: Option<gtk::ToggleButton> = None;
    for period in Period::ALL {
        let button = gtk::ToggleButton::with_label(t(period.label()));
        button.set_group(first.as_ref());
        let (stack, scroll, nav) = (stack.clone(), scroll.clone(), nav.clone());
        button.connect_toggled(move |b| {
            if b.is_active() {
                load(period, &stack, &scroll, &nav);
            }
        });
        periods.append(&button);
        first.get_or_insert(button);
    }
    let to = nav.clone();
    weeks.connect_clicked(move |_| push(&to, t("Weeks"), count_weeks, |w, _| weeks_page(w)));
    // The last 7 days first, as on Windows.
    if let Some(week) = periods.first_child().and_then(|c| c.next_sibling()).and_downcast::<gtk::ToggleButton>() {
        week.set_active(true);
    }
    window
}

/// A spinner, and in its place once there's something to show, a scrolled page.
fn loading() -> (gtk::Stack, gtk::ScrolledWindow) {
    let stack = gtk::Stack::new();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build();
    let waiting = gtk::Box::new(gtk::Orientation::Vertical, 0);
    waiting.set_valign(gtk::Align::Center);
    waiting.append(&spinner);
    stack.add_named(&waiting, Some("waiting"));
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    stack.add_named(&scroll, Some("shown"));
    (stack, scroll)
}

thread_local! {
    /// Which count was asked for last: an earlier one that ends after it isn't shown.
    static ASKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts `period` on a thread and shows it, unless another period was asked for meanwhile.
fn load(period: Period, stack: &gtk::Stack, scroll: &gtk::ScrolledWindow, nav: &adw::NavigationView) {
    stack.set_visible_child_name("waiting");
    let asked = ASKED.with(|a| {
        a.set(a.get() + 1);
        a.get()
    });
    let (stack, scroll, nav) = (stack.clone(), scroll.clone(), nav.clone());
    glib::spawn_future_local(async move {
        let Ok(o) = gio::spawn_blocking(move || count_period(period)).await else { return };
        if ASKED.with(std::cell::Cell::get) != asked {
            return;
        }
        scroll.set_child(Some(&page(&o, None, format!("overview-{}", kind_of(period.label())), &nav)));
        stack.set_visible_child_name("shown");
    });
}

/// Pushes a page titled `title` over the others: a spinner while `work` runs on a thread, then
/// what `build` makes of its answer (it can push more pages on `nav`).
fn push<T: Send + 'static>(
    nav: &adw::NavigationView,
    title: &str,
    work: impl FnOnce() -> T + Send + 'static,
    build: impl FnOnce(&T, &adw::NavigationView) -> gtk::Widget + 'static,
) {
    let (stack, scroll) = loading();
    show(nav, title, &stack);
    let nav = nav.clone();
    glib::spawn_future_local(async move {
        let Ok(found) = gio::spawn_blocking(work).await else { return };
        scroll.set_child(Some(&build(&found, &nav)));
        stack.set_visible_child_name("shown");
    });
}

/// Pushes a page titled `title` with `content` over the others.
fn show(nav: &adw::NavigationView, title: &str, content: &impl IsA<gtk::Widget>) {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(content));
    nav.push(&adw::NavigationPage::builder().title(title).child(&view).build());
}

/// A page of what's already counted (no thread to wait for), scrolled.
fn scrolled(content: &gtk::Widget) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    scroll.set_child(Some(content));
    scroll
}

/// This PC's Claude Code.
fn roots() -> [Source; 1] {
    [Source { distro: None, config_dir: usage::config_dir() }]
}

/// Everything in `period`, over this PC's Claude Code.
fn count_period(period: Period) -> Overview {
    let now = os::now_ms() / 1000;
    let offset = timefmt::offsets();
    let from = period.start(stats::day_start_at(now, &offset), &offset);
    stats::overview(&roots(), from, now + 1, &offset, &archived())
}

/// The sessions archived in VS Code.
fn archived() -> HashSet<String> {
    vscode_state::archived_sessions().unwrap_or_default()
}

/// The weeks, Monday to Sunday and from reset to reset, as of `now`.
struct Weeks {
    /// As counted from the transcripts, and those the tray kept (whose transcripts may be gone).
    weeks: Vec<Week>,
    /// The weekly limit's: the current one as far as it is, those the tray kept, and those its
    /// readings still tell.
    limits: Vec<LimitWeek>,
    now: i64,
}

/// The weeks, newest first, both ways. The days of the limit's weeks are split as on Windows by
/// default (what's left spread over the days to come).
fn count_weeks() -> Weeks {
    let saved = store::read();
    let now = os::now_ms() / 1000;
    let split = (forecast::Budget::Adaptive, None);
    let weekly = saved.usage.and_then(|u| u.weekly);
    let current = forecast::current_limit_week(&saved.history, weekly, now, split, &timefmt::utc_offset);
    Weeks {
        weeks: alerts::all_weeks(&saved.weeks, stats::weeks(&roots(), &timefmt::offsets())),
        limits: forecast::all_limit_weeks(
            &saved.limit_weeks,
            current,
            &saved.history,
            now,
            split,
            &timefmt::utc_offset,
        ),
        now,
    }
}

/// A row: a title, what it's about and its number, all shown as text (never as markup: names
/// come from the user's projects).
fn row(title: &str, subtitle: Option<&str>, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).use_markup(false).build();
    if let Some(s) = subtitle {
        row.set_subtitle(s);
    }
    if !value.is_empty() {
        let label = gtk::Label::new(Some(value));
        label.add_css_class("numeric");
        row.add_suffix(&label);
    }
    row
}

/// [`row`] that opens a page: `open` when it's activated.
fn opens(row: adw::ActionRow, open: impl Fn() + 'static) -> adw::ActionRow {
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row.connect_activated(move |_| open());
    row
}

fn group(title: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder().title(title).build()
}

/// A page's content, clamped to a readable width.
fn content() -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
    content.set_margin_top(24);
    content.set_margin_bottom(24);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content
}

fn clamped(content: &gtk::Box) -> gtk::Widget {
    adw::Clamp::builder().maximum_size(720).child(content).build().upcast()
}

/// The page of an overview: of all projects, or of `project`'s sessions (whose projects aren't
/// listed). A project and a session open their pages over it.
fn page(o: &Overview, project: Option<&str>, kind: String, nav: &adw::NavigationView) -> gtk::Widget {
    let content = content();
    let s = &o.summary;
    if o.sessions == 0 && s.prompts == 0 {
        let empty = adw::StatusPage::builder()
            .icon_name("document-open-recent-symbolic")
            .title(t("Nothing in this period"))
            .description(t("Claude Code's sessions show here once there are some."))
            .build();
        return empty.upcast();
    }

    // As CSV, as on Windows: a period's chart, bucket by bucket; a project's models.
    let shown = std::rc::Rc::new(o.clone());
    let of_project = project.is_some();
    content.append(&super::export::bar(
        kind,
        move || {
            if of_project { csv::models(&shown) } else { csv::overview(&shown) }
        },
    ));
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
    content.append(&activity(o));
    if o.heat.iter().flatten().any(|n| *n > 0) {
        let busy = group(t("Busiest hours"));
        busy.set_description(Some(t("Prompts and replies by weekday and hour")));
        busy.add(&card(&super::charts::heat(&o.heat)));
        content.append(&busy);
    }
    content.append(&lists(o, project, nav));

    if project.is_none() && !o.projects.is_empty() {
        let projects = group(t("Projects"));
        for p in o.projects.iter().take(TOP) {
            let sessions =
                if p.sessions == 1 { f("{0} session", &[&p.sessions]) } else { f("{0} sessions", &[&p.sessions]) };
            let (name, from, to, nav) = (p.name.clone(), o.from, o.to, nav.clone());
            let open = move || open_project(&nav, &name, from, to);
            projects.add(&opens(row(&p.name, Some(&sessions), &tokens(p.output)), open));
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
            let (id, title, nav) = (session.id.clone(), session.title.clone(), nav.clone());
            let open = move || open_session(&nav, &id, &title);
            top.add(&opens(row(&session.title, Some(&session.project), &tokens(session.output)), open));
        }
        content.append(&top);
    }
    clamped(&content)
}

/// A chart in a group's frame.
fn card(chart: &gtk::Widget) -> gtk::Widget {
    let frame = gtk::Frame::builder().child(chart).build();
    frame.add_css_class("view");
    frame.upcast()
}

/// What a chart's bucket starting at `at` is called: its time within a day, else its day.
fn bucket_name(at: i64, bucket: i64) -> String {
    if bucket < 86_400 { os::local_time(at, false) } else { os::local_date(at) }
}

/// The period's chart: what Claude wrote per hour, day or week.
fn activity(o: &Overview) -> gtk::Widget {
    let chart = group(t("When Claude wrote"));
    let values = o.buckets.iter().map(|(_, a)| (a.output + a.agent_output) as f64).collect();
    let tips = o
        .buckets
        .iter()
        .map(|(at, a)| {
            let prompts = if a.prompts == 1 { t("1 prompt").to_string() } else { f("{0} prompts", &[&a.prompts]) };
            format!("{} · {} · {prompts}", bucket_name(*at, o.bucket), tokens(a.output + a.agent_output))
        })
        .collect();
    let name = |b: Option<&(i64, stats::Activity)>| b.map(|(at, _)| bucket_name(*at, o.bucket)).unwrap_or_default();
    let bars = super::charts::bars(values, tips, &name(o.buckets.first()), &name(o.buckets.last()));
    chart.add(&card(&bars));
    chart.upcast()
}

/// The lists: the period's tool calls and files, and every session and project (all of them
/// only on the overview of all projects).
fn lists(o: &Overview, project: Option<&str>, nav: &adw::NavigationView) -> gtk::Widget {
    use super::lists;
    use trayward_core::lists as found;
    let all = group(t("Lists"));
    let (from, to) = (o.from, o.to);
    let calls = opens(row(t("Tool calls"), Some(t("Each call, the newest first")), ""), {
        let nav = nav.clone();
        move || {
            let work = move || stats::calls(&roots(), from, to);
            push(&nav, t("Tool calls"), work, |c: &Vec<stats::CallRow>, _| {
                lists::unsorted(c.clone(), found::call_matches, Some(calls_csv()), lists::call_row)
            });
        }
    });
    all.add(&calls);
    let files = opens(row(t("Files"), Some(t("Read or changed, the most changed first")), ""), {
        let nav = nav.clone();
        move || {
            let work = move || stats::files(&roots(), from, to);
            push(&nav, t("Files"), work, |f: &Vec<stats::FileRow>, _| {
                let list = lists::List {
                    search: Some(found::file_matches as fn(&stats::FileRow, &str) -> bool),
                    sort: Some(lists::Sort { first: FileSort::Edits, sort: found::sort_files }),
                    export: Some(lists::Export { kind: "files", csv: csv::files }),
                };
                lists::page(f.clone(), list, lists::file_row)
            });
        }
    });
    all.add(&files);
    if !o.longest.is_empty() {
        let longest = o.longest.clone();
        let turns = opens(row(t("Longest turns"), Some(t("From a prompt to its last step")), ""), {
            let nav = nav.clone();
            move || {
                let over = nav.clone();
                let list = lists::unsorted(longest.clone(), found::turn_matches, None, move |r| {
                    let (id, title, nav) = (r.id.clone(), r.title.clone(), over.clone());
                    opens(lists::turn_row(r), move || open_session(&nav, &id, &title))
                });
                show(&nav, t("Longest turns"), &scrolled(&list));
            }
        });
        all.add(&turns);
    }
    if !o.failures.is_empty() {
        let failures = o.failures.clone();
        let failed = opens(row(t("Common failures"), Some(t("Alike errors grouped")), ""), {
            let nav = nav.clone();
            move || {
                let over = nav.clone();
                let list = lists::unsorted(failures.clone(), found::failure_matches, None, move |f| {
                    let (signature, nav) = (f.signature.clone(), over.clone());
                    opens(lists::failure_row(f), move || open_failure(&nav, &signature, from, to))
                });
                show(&nav, t("Common failures"), &scrolled(&list));
            }
        });
        all.add(&failed);
    }
    if project.is_some() {
        return all.upcast();
    }
    let sessions = opens(row(t("All sessions"), Some(t("The latest first")), ""), {
        let nav = nav.clone();
        move || {
            let work = || stats::sessions(&roots(), &archived());
            push(&nav, t("All sessions"), work, |list: &Vec<SessionInfo>, nav| {
                let nav = nav.clone();
                let offers = lists::List {
                    search: Some(found::session_matches as fn(&SessionInfo, &str) -> bool),
                    sort: Some(lists::Sort { first: SessionSort::Recent, sort: found::sort_sessions }),
                    export: Some(lists::Export { kind: "sessions", csv: csv::sessions }),
                };
                lists::page(list.clone(), offers, move |s| {
                    let (id, title, nav) = (s.id.clone(), s.title.clone(), nav.clone());
                    opens(lists::session_row(s), move || open_session(&nav, &id, &title))
                })
            });
        }
    });
    all.add(&sessions);
    let projects = opens(row(t("All projects"), Some(t("The latest worked in first")), ""), {
        let nav = nav.clone();
        move || {
            let work = || stats::projects(&stats::sessions(&roots(), &archived()));
            push(&nav, t("All projects"), work, |list: &Vec<stats::ProjectInfo>, nav| {
                let nav = nav.clone();
                let offers = lists::List {
                    search: Some(found::project_matches as fn(&stats::ProjectInfo, &str) -> bool),
                    sort: Some(lists::Sort { first: ProjectSort::Recent, sort: found::sort_projects }),
                    export: Some(lists::Export { kind: "projects", csv: csv::projects }),
                };
                lists::page(list.clone(), offers, move |p| {
                    let (name, nav) = (p.name.clone(), nav.clone());
                    opens(lists::project_row(p), move || open_project(&nav, &name, 0, os::now_ms() / 1000 + 1))
                })
            });
        }
    });
    all.add(&projects);
    let storage = opens(row(t("Storage"), Some(t("The space Claude Code's own folders take")), ""), {
        let nav = nav.clone();
        move || push(&nav, t("Storage"), || stats::storage(&roots()), |s: &Vec<stats::Storage>, _| storage_page(s))
    });
    all.add(&storage);
    all.upcast()
}

/// Saving a list of tool calls as CSV (each has its session).
fn calls_csv() -> super::lists::Export<stats::CallRow> {
    super::lists::Export { kind: "tool-calls", csv: |rows| csv::calls(rows, "") }
}

/// Pushes the tool calls of `from..to` that failed alike (`signature`), counted on a thread.
fn open_failure(nav: &adw::NavigationView, signature: &str, from: i64, to: i64) {
    let wanted = signature.to_string();
    let work = move || {
        let mut calls = stats::calls(&roots(), from, to);
        calls.retain(|c| c.call.signature().as_deref() == Some(wanted.as_str()));
        calls
    };
    push(nav, signature, work, |c: &Vec<stats::CallRow>, _| {
        super::lists::unsorted(c.clone(), trayward_core::lists::call_matches, Some(calls_csv()), super::lists::call_row)
    });
}

/// The space Claude Code's folders take: each folder of its own, largest first, and the
/// transcripts of each project.
fn storage_page(roots: &[stats::Storage]) -> gtk::Widget {
    let content = content();
    let all = roots.to_vec();
    content.append(&super::export::bar("storage".to_string(), move || csv::storage(&all)));
    for s in roots {
        let folders = group(&s.label);
        folders.set_description(Some(&format!("{} · {}", stats::bytes(s.total.bytes), s.dir.display())));
        for u in &s.entries {
            // A known one by what it's for, its name under it.
            let (title, name) = match trayward_core::lists::storage_label(&u.label) {
                Some(label) => (label.to_string(), Some(u.label.as_str())),
                None => (u.label.clone(), None),
            };
            folders.add(&row(&title, name, &stats::bytes(u.size.bytes)));
        }
        content.append(&folders);
        if !s.projects.is_empty() {
            let projects = group(&f("Transcripts per project · {0}", &[&s.label]));
            projects.set_description(Some(t("Largest first")));
            for u in s.projects.iter().take(super::lists::SHOWN) {
                projects.add(&row(&u.label, None, &stats::bytes(u.size.bytes)));
            }
            content.append(&projects);
        }
    }
    clamped(&content)
}

/// Pushes project `name`'s page for `from..to`, counted on a thread.
fn open_project(nav: &adw::NavigationView, name: &str, from: i64, to: i64) {
    let project = name.to_string();
    let work = move || {
        let offset = timefmt::offsets();
        stats::overview_of(&roots(), from, to, &offset, &archived(), Some(&project))
    };
    let name = name.to_string();
    push(nav, &name.clone(), work, move |o, nav| page(o, Some(&name), format!("project-{}", kind_of(&name)), nav));
}

/// Pushes session `id`'s page (titled `title`), counted on a thread.
fn open_session(nav: &adw::NavigationView, id: &str, title: &str) {
    let id = id.to_string();
    // Whether it runs now: only then does it have a live view.
    let work = move || {
        let running = trayward_core::registry::list(&roots()[0]).is_some_and(|l| l.iter().any(|l| l.id == id));
        (stats::session(&roots(), &id), running)
    };
    push(nav, title, work, |(d, running), _| match d {
        Some(d) => session_page(d, *running),
        None => adw::StatusPage::builder()
            .icon_name("dialog-question-symbolic")
            .title(t("This session's transcript is gone"))
            .build()
            .upcast(),
    });
}

/// When something was: its local day and time.
fn when(unix: i64) -> String {
    format!("{} {}", os::local_date(unix), os::local_time(unix, false))
}

/// One session's page: its numbers, when it ran, its models and subagents, the space its files
/// take, the command that resumes it in its folder (not once its transcript is gone), and its
/// live view while it runs (`running`; Copilot's have none).
fn session_page(d: &SessionData, running: bool) -> gtk::Widget {
    let content = content();
    let s = &d.summary;
    let about = group(t("This session"));
    if let Some(cwd) = &d.stats.cwd {
        about.add(&row(t("Project"), Some(cwd), &stats::project_name(cwd)));
    }
    if let (Some(first), Some(last)) = (d.stats.first_at, d.stats.last_at) {
        about.add(&row(t("Started"), None, &when(first)));
        about.add(&row(t("Last activity"), None, &when(last)));
    }
    about.add(&row(t("Prompts"), None, &count(u64::from(s.prompts))));
    about.add(&row(t("Tokens written"), Some(t("Claude's replies, subagents included")), &tokens(s.output())));
    about.add(&row(t("At API prices"), None, &stats::dollars(s.total_cost())));
    about.add(&row(t("Time working"), None, &duration(s.working_secs())));
    about.add(&row(t("Tool calls"), None, &count(u64::from(s.tool_calls))));
    about.add(&row(t("Errors"), None, &count(u64::from(s.errors))));
    if s.added + s.removed > 0 {
        about.add(&row(t("Lines added and removed"), None, &format!("+{} −{}", count(s.added), count(s.removed))));
    }
    if d.kept {
        about.set_description(Some(t("Its transcript is gone: these are the numbers Trayward kept.")));
    }
    content.append(&about);
    if d.context.len() >= 2 {
        let context = group(t("Context"));
        context.set_description(Some(t("How much Claude read with each reply, as the session went on")));
        let points = d.context.iter().map(|(at, n)| (*at as f64, *n as f64)).collect();
        let name =
            |p: Option<&(i64, u64)>| p.map(|(at, n)| format!("{} · {}", when(*at), tokens(*n))).unwrap_or_default();
        let line = super::charts::line(points, &name(d.context.first()), &name(d.context.last()));
        context.add(&card(&line));
        content.append(&context);
    }

    if !d.models.is_empty() {
        let models = group(t("Models"));
        for m in &d.models {
            models.add(&row(&m.name, Some(&stats::dollars(m.cost)), &tokens(m.output)));
        }
        content.append(&models);
    }
    if !d.agents.is_empty() {
        let agents = group(t("Subagents"));
        for a in d.agents.iter().take(TOP) {
            let kind = match &a.model {
                Some(model) => format!("{} · {model}", a.kind),
                None => a.kind.clone(),
            };
            agents.add(&row(&a.description, Some(&kind), &tokens(a.output)));
        }
        content.append(&agents);
    }
    if !d.storage.is_empty() {
        let storage = group(t("Space on disk"));
        for u in &d.storage {
            storage.add(&row(&trayward_core::lists::session_file_label(&u.label), None, &stats::bytes(u.size.bytes)));
        }
        content.append(&storage);
    }

    let more = group(t("More"));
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
        let live = opens(live, move || {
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
    clamped(&content)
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

/// The weeks, as on Windows: Monday to Sunday, each with what Claude did in it, or the weekly
/// limit's from reset to reset, each with what it used, day by day. Each way sorted and saved as
/// CSV on its own.
fn weeks_page(w: &Weeks) -> gtk::Widget {
    let stack = gtk::Stack::new();
    stack.add_named(&calendar_weeks(&w.weeks), Some("weeks"));
    stack.add_named(&limit_weeks(&w.limits, w.now), Some("limits"));
    let ways = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    ways.add_css_class("linked");
    ways.set_halign(gtk::Align::Center);
    ways.set_margin_top(18);
    let mut first: Option<gtk::ToggleButton> = None;
    for (name, label) in [("weeks", t("Monday to Sunday")), ("limits", t("Reset periods"))] {
        let button = gtk::ToggleButton::with_label(label);
        button.set_group(first.as_ref());
        let stack = stack.clone();
        button.connect_toggled(move |b| {
            if b.is_active() {
                stack.set_visible_child_name(name);
            }
        });
        ways.append(&button);
        first.get_or_insert(button);
    }
    if let Some(b) = &first {
        b.set_active(true);
    }
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.append(&ways);
    page.append(&stack);
    page.upcast()
}

/// What a way of counting the weeks says it is, over its list.
fn about(text: &str, list: gtk::Widget) -> gtk::Widget {
    let label = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build();
    label.add_css_class("dim-label");
    label.set_margin_top(12);
    let both = gtk::Box::new(gtk::Orientation::Vertical, 0);
    both.append(&label);
    both.append(&list);
    both.upcast()
}

/// Every week, Monday to Sunday, the latest first: what the weekly summary says of it.
fn calendar_weeks(weeks: &[Week]) -> gtk::Widget {
    let shown: Vec<Week> = weeks.iter().filter(|w| w.prompts > 0 || w.tokens > 0).cloned().collect();
    if shown.is_empty() {
        return adw::StatusPage::builder()
            .icon_name("x-office-calendar-symbolic")
            .title(t("No weeks yet"))
            .description(t("Claude Code's sessions show here once there are some."))
            .build()
            .upcast();
    }
    let offers = super::lists::List {
        search: None,
        sort: Some(super::lists::Sort { first: WeekSort::Recent, sort: trayward_core::lists::sort_weeks }),
        export: Some(super::lists::Export { kind: "weeks", csv: csv::weeks }),
    };
    let list = super::lists::page(shown, offers, |w| {
        let title = format!("{} – {}", os::local_date(w.start), os::local_date(w.start + 6 * 86_400));
        let prompts = if w.prompts == 1 { t("1 prompt").to_string() } else { f("{0} prompts", &[&w.prompts]) };
        let sessions =
            if w.sessions == 1 { f("{0} session", &[&w.sessions]) } else { f("{0} sessions", &[&w.sessions]) };
        let worked = f("Claude worked {0}", &[&duration(w.working)]);
        let about = [prompts, sessions, worked, stats::dollars(w.cost)].join(" · ");
        row(&title, Some(&about), &tokens(w.tokens))
    });
    about(t("Monday to Sunday; a week's numbers are saved once it's over"), list)
}

/// The weekly limit's weeks, from reset to reset, the latest first: what each used, its busiest
/// day, how many of its days went over their budgets, and its days as segments.
fn limit_weeks(limits: &[LimitWeek], now: i64) -> gtk::Widget {
    if limits.is_empty() {
        return adw::StatusPage::builder()
            .icon_name("x-office-calendar-symbolic")
            .title(t("No weekly limit data yet."))
            .description(t("They show once Trayward has read the weekly limit."))
            .build()
            .upcast();
    }
    let offers = super::lists::List {
        search: None,
        sort: Some(super::lists::Sort { first: LimitSort::Recent, sort: trayward_core::lists::sort_limit_weeks }),
        export: Some(super::lists::Export { kind: "limit-weeks", csv: csv::limit_weeks }),
    };
    let list = super::lists::page(limits.to_vec(), offers, move |w| {
        use trayward_core::lists::{busiest_day, limit_week_dates, limit_week_note};
        let days = f("busiest day {0} · days over {1}", &[&busiest_day(w), &w.days_over()]);
        let row = row(&limit_week_dates(w), Some(&format!("{}\n{days}", limit_week_note(w, now))), "");
        row.set_subtitle_lines(2);
        row.add_suffix(&super::charts::days(w, now));
        let used = gtk::Label::new(Some(&format!("{:.0}%", w.used)));
        used.add_css_class("numeric");
        used.set_width_chars(5);
        used.set_xalign(1.0);
        used.set_tooltip_text(Some(t("used")));
        row.add_suffix(&used);
        row
    });
    about(t("From reset to reset: the weekly limit's use, day by day"), list)
}
