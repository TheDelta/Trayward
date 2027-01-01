//! The statistics window: what Claude Code did in a period (today, the last 7 or 30 days, all
//! time), from its transcripts as the core counts them (`trayward_core::stats::overview`):
//! the totals, against the period before, the weekly limit over its week, a chart of when Claude wrote and the week's busy hours (`charts.rs`), the
//! projects, the models, the tools and commands, the sessions that wrote the most, and the lists
//! of tool calls, files, sessions and projects (`lists.rs`). A project or a session opens a page
//! of its own, and so do the weeks (Monday to Sunday, or the weekly limit's from reset to reset);
//! a session's page opens its live view (`live.rs`). Each list and overview can be saved as CSV
//! (`export.rs`), as on Windows. Counting can take seconds: it runs on a thread, with a spinner
//! meanwhile.

use super::format::{count, duration};
use super::signs;
use crate::i18n::{f, t};
use crate::prefs::Prefs;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use trayward_core::export::{self as csv, kind_of};
use trayward_core::lists::ProjectSort;
use trayward_core::provider::Provider;
use trayward_core::registry::Source;
use trayward_core::stats::{self, Overview, Period, SessionInfo, Summary};
use trayward_core::stats_text::{self, CallFilter, Change};
use trayward_core::transcripts::tokens;
use trayward_core::week_chart::WeekChart;
use trayward_core::{os, projects, store, timefmt, usage, vscode_state};

/// How many of a list are shown.
pub(super) const TOP: usize = 10;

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
    let overview = adw::NavigationPage::builder().title(t("Statistics")).child(&view).build();
    nav.add(&overview);
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(t("Trayward statistics"))
        .default_width(720)
        .default_height(760)
        .content(&nav)
        .build();

    // The period shown, to count it again.
    let shown: Rc<Cell<Option<Period>>> = Rc::default();
    let again = gio::SimpleAction::new(COUNT_AGAIN, None);
    {
        let (stack, scroll, nav, now) = (stack.clone(), scroll.clone(), nav.downgrade(), shown.clone());
        again.connect_activate(move |_, _| {
            if let (Some(period), Some(nav)) = (now.get(), nav.upgrade()) {
                load(period, &stack, &scroll, &nav);
            }
        });
    }
    window.add_action(&again);
    // The pages over it show what an agent that's off now did, too: they go.
    let afresh = gio::SimpleAction::new(AFRESH, None);
    {
        let (nav, root, again) = (nav.downgrade(), overview.downgrade(), again.clone());
        afresh.connect_activate(move |_, _| {
            if let (Some(nav), Some(root)) = (nav.upgrade(), root.upgrade()) {
                nav.pop_to_page(&root);
            }
            again.activate(None);
        });
    }
    window.add_action(&afresh);
    // Gone back to, and projects were combined meanwhile.
    let counted = Cell::new(projects::changes());
    overview.connect_showing(move |_| {
        if counted.replace(projects::changes()) != projects::changes() {
            again.activate(None);
        }
    });

    let mut first: Option<gtk::ToggleButton> = None;
    for period in Period::ALL {
        let button = gtk::ToggleButton::with_label(t(period.label()));
        button.set_group(first.as_ref());
        let (stack, scroll, nav, now) = (stack.clone(), scroll.clone(), nav.downgrade(), shown.clone());
        button.connect_toggled(move |b| {
            if let Some(nav) = nav.upgrade().filter(|_| b.is_active()) {
                now.set(Some(period));
                load(period, &stack, &scroll, &nav);
            }
        });
        periods.append(&button);
        first.get_or_insert(button);
    }
    let to = nav.downgrade();
    weeks.connect_clicked(move |_| {
        if let Some(nav) = to.upgrade() {
            push(&nav, t("Weeks"), super::weeks::count_weeks, |w, _| super::weeks::weeks_page(w));
        }
    });
    // The last 7 days first, as on Windows.
    if let Some(week) = periods.first_child().and_then(|c| c.next_sibling()).and_downcast::<gtk::ToggleButton>() {
        week.set_active(true);
    }
    window
}

/// The window's action that counts the period shown again.
const COUNT_AGAIN: &str = "count-again";

/// The window's action that goes back to the overview and counts it again.
const AFRESH: &str = "afresh";

/// An agent was switched on or off: the open statistics `window` goes back to its overview, which is
/// counted again with the agents that are on.
pub fn start_afresh(window: &gtk::Window) {
    if let Some(window) = window.downcast_ref::<adw::ApplicationWindow>() {
        gio::prelude::ActionGroupExt::activate_action(window, AFRESH, None);
    }
}

/// Counts the period the open statistics `window` shows again.
pub fn count_again(window: &gtk::Window) {
    if let Some(window) = window.downcast_ref::<adw::ApplicationWindow>() {
        gio::prelude::ActionGroupExt::activate_action(window, COUNT_AGAIN, None);
    }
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
    scroll.set_child(gtk::Widget::NONE);
    let asked = ASKED.with(|a| {
        a.set(a.get() + 1);
        a.get()
    });
    let (stack, scroll, nav) = (stack.clone(), scroll.clone(), nav.clone());
    glib::spawn_future_local(async move {
        let work = move || (count_period(period, None), count_week());
        let Ok((o, weeks)) = gio::spawn_blocking(work).await else { return };
        if ASKED.with(std::cell::Cell::get) != asked {
            return;
        }
        let kind = format!("overview-{}", kind_of(period.label()));
        scroll.set_child(Some(&page(&o, period, Of::All(&weeks), kind, &nav)));
        stack.set_visible_child_name("shown");
    });
}

/// Pushes a page titled `title` over the others: a spinner while `work` runs on a thread, then
/// what `build` makes of its answer (it can push more pages on `nav`).
pub(super) fn push<T: Send + 'static>(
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

/// [`push`], and counted again when the page is gone back to and projects were combined meanwhile.
pub(super) fn push_current<T: Send + 'static>(
    nav: &adw::NavigationView,
    title: &str,
    work: impl Fn() -> T + Send + Sync + 'static,
    build: impl Fn(&T, &adw::NavigationView) -> gtk::Widget + 'static,
) {
    let (stack, scroll) = loading();
    let (work, build) = (std::sync::Arc::new(work), Rc::new(build));
    let counted: Cell<Option<u64>> = Cell::default();
    // (Weak: `nav` keeps the page, which keeps this.)
    let (to, shown) = (nav.downgrade(), stack.clone());
    let fill = move || {
        let changes = Some(projects::changes());
        let Some(nav) = to.upgrade().filter(|_| counted.replace(changes) != changes) else { return };
        shown.set_visible_child_name("waiting");
        let (stack, scroll, work, build) = (shown.clone(), scroll.clone(), work.clone(), build.clone());
        glib::spawn_future_local(async move {
            let Ok(found) = gio::spawn_blocking(move || work()).await else { return };
            scroll.set_child(Some(&build(&found, &nav)));
            stack.set_visible_child_name("shown");
        });
    };
    fill();
    show(nav, title, &stack).connect_showing(move |_| fill());
}

/// Pushes a page titled `title` with `content` over the others.
pub(super) fn show(nav: &adw::NavigationView, title: &str, content: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(content));
    let page = adw::NavigationPage::builder().title(title).child(&view).build();
    nav.push(&page);
    page
}

/// A page of what's already counted (no thread to wait for), scrolled.
pub(super) fn scrolled(content: &gtk::Widget) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    scroll.set_child(Some(content));
    scroll
}

/// This PC's Claude Code.
pub(super) fn roots() -> [Source; 1] {
    [Source { distro: None, config_dir: usage::config_dir() }]
}

/// Everything in `period`, over this PC's Claude Code (or `project`'s sessions), and the sums of
/// the time before it.
fn count_period(period: Period, project: Option<&str>) -> Overview {
    stats::overview_compared(&roots(), period, os::now_ms() / 1000, &timefmt::offsets(), &archived(), project)
}

/// Each agent's weekly limit over its week (of those switched on), from the readings the tray kept.
/// A week that's over (the tray hasn't run since) isn't shown as the one under way.
fn count_week() -> Vec<(Provider, WeekChart)> {
    weeks_under_way(&store::read(), &Prefs::load(), os::now_ms() / 1000)
}

pub(super) fn weeks_under_way(saved: &store::Saved, prefs: &Prefs, now: i64) -> Vec<(Provider, WeekChart)> {
    let codex = saved.codex_limits.latest();
    let claude = saved.usage.and_then(|u| u.weekly);
    [(Provider::Claude, claude, &saved.history), (Provider::Codex, codex, &saved.codex_limits.history)]
        .into_iter()
        .filter(|(who, _, _)| prefs.reads(*who))
        .filter_map(|(who, weekly, readings)| {
            let reset = weekly?.resets_at.filter(|r| *r > now)?;
            Some((who, WeekChart::of(readings, Some(reset))))
        })
        .collect()
}

/// The sessions archived in VS Code.
pub(super) fn archived() -> HashSet<String> {
    vscode_state::archived_sessions().unwrap_or_default()
}

/// A row: a title, what it's about and its number, all shown as text (never as markup: names
/// come from the user's projects).
pub(super) fn row(title: &str, subtitle: Option<&str>, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle.unwrap_or_default()).use_markup(false).build();
    row.set_title_lines(2);
    if !value.is_empty() {
        row.add_suffix(&number(value));
    }
    row
}

/// A row's number, its digits all as wide.
pub(super) fn number(value: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(value).xalign(1.0).build();
    label.add_css_class("numeric");
    label
}

/// [`row`] of a number with its `change` against the period before under it, if there is one: how
/// much, and what it's compared with when pointed at.
fn compared(title: &str, subtitle: Option<&str>, value: &str, change: Option<Change>) -> adw::ActionRow {
    let Some(change) = change else { return row(title, subtitle, value) };
    let row = row(title, subtitle, "");
    let under = gtk::Label::builder().label(change.short()).xalign(1.0).tooltip_text(change.line()).build();
    // Neither good nor bad by itself: no colour, as on Windows.
    under.add_css_class("caption");
    under.add_css_class("dim-label");
    let both = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
    both.append(&number(value));
    both.append(&under);
    row.add_suffix(&both);
    row
}

/// [`row`] that opens a page: `open` when it's activated.
pub(super) fn opens(row: adw::ActionRow, open: impl Fn() + 'static) -> adw::ActionRow {
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row.connect_activated(move |_| open());
    row
}

/// A group titled `title`: a group's title is markup, and a title can be a project's or a tool's
/// name.
pub(super) fn group(title: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder().title(super::plain(title)).build()
}

/// A page's content, clamped to a readable width.
pub(super) fn content() -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
    content.set_margin_top(24);
    content.set_margin_bottom(24);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content
}

pub(super) fn clamped(content: &gtk::Box) -> gtk::Widget {
    adw::Clamp::builder().maximum_size(720).child(content).build().upcast()
}

/// Whose overview a page is.
#[derive(Clone, Copy)]
enum Of<'a> {
    /// All projects', with each agent's weekly limit's week (the limit isn't a project's).
    All(&'a [(Provider, WeekChart)]),
    /// The one in this folder.
    Project(&'a str),
}

/// The projects of an overview, each opening its page.
fn project_list(o: &Overview, period: Period, nav: &adw::NavigationView) -> adw::PreferencesGroup {
    let projects = group(t("Projects"));
    for p in o.projects.iter().take(TOP) {
        let sessions = super::format::sessions(p.sessions);
        let (path, nav) = (p.path.clone(), nav.clone());
        let open = move || open_project(&nav, &path, period);
        projects.add(&opens(row(&p.name, Some(&sessions), &tokens(p.output)), open));
    }
    projects
}

/// A project's folder with what's combined with it, and the way to combine more.
fn folders(path: &str, o: &Overview, nav: &adw::NavigationView) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let with = o.combined.iter().map(|p| stats::project_name(p)).collect::<Vec<_>>().join(", ");
    let with = (!with.is_empty()).then(|| f("with {0}", &[&with]));
    group.add(&row(path, with.as_deref(), ""));
    if path != projects::UNKNOWN {
        let (path, nav) = (path.to_string(), nav.downgrade());
        group.add(&opens(row(t("Combine…"), Some(t("Count other projects as part of this one")), ""), move || {
            if let Some(nav) = nav.upgrade() {
                super::combine::open(&nav, &path);
            }
        }));
    }
    group
}

/// The page of the overview of `period`: of all projects, or of one's sessions (whose
/// projects aren't listed), saved as CSV named for `kind`. A project and a session open their pages
/// over it.
fn page(o: &Overview, period: Period, of: Of, kind: String, nav: &adw::NavigationView) -> gtk::Widget {
    let project = match of {
        Of::All(_) => None,
        Of::Project(path) => Some(path),
    };
    let content = content();
    let s = &o.summary;
    if o.sessions == 0 && s.prompts == 0 {
        let empty = adw::StatusPage::builder()
            .icon_name("document-open-recent-symbolic")
            .title(t("Nothing in this period"))
            .description(t("Sessions show here once there are some."))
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
    if let Some(path) = project {
        content.append(&folders(path, o, nav));
    }
    // A number against the period before, where Windows compares it too.
    let before = o.previous.as_ref().zip(stats_text::before(period));
    let versus =
        |number: &dyn Fn(&Summary) -> f64| before.and_then(|(b, what)| Change::new(number(s), number(b), what));
    let totals = group(t("Totals"));
    let hours = stats_text::plural(o.active_hours.into(), "{0} active hour", "{0} active hours");
    totals.set_description(Some(&hours));
    totals.add(&row(t("Sessions"), None, &count(u64::from(o.sessions))));
    totals.add(&compared(t("Prompts"), None, &count(u64::from(s.prompts)), versus(&|s| f64::from(s.prompts))));
    totals.add(&compared(t("Replies"), None, &count(u64::from(s.replies)), versus(&|s| f64::from(s.replies))));
    totals.add(&compared(
        t("Turns"),
        Some(t("Prompts that were worked on.")),
        &count(s.turns.len() as u64),
        versus(&|s| s.turns.len() as f64),
    ));
    turn_times(&totals, s);
    let written = compared(
        t("Tokens written"),
        Some(t("Replies, subagents included")),
        &tokens(s.output()),
        versus(&|s| s.output() as f64),
    );
    written.set_tooltip_text(Some(&stats_text::written_tip(s)));
    totals.add(&written);
    totals.add(&from_cache(s));
    let price = compared(
        t("At API prices"),
        Some(t("What it would have cost without a subscription")),
        &stats::dollars(s.total_cost()),
        versus(&Summary::total_cost),
    );
    price.set_tooltip_text(Some(&stats_text::price_tip(s)));
    totals.add(&price);
    let worked = compared(t("Time working"), None, &duration(s.working_secs()), versus(&|s| s.working_secs() as f64));
    worked.set_tooltip_text(Some(t(TIME_WORKING)));
    totals.add(&worked);
    totals.add(&compared(t("Tool calls"), None, &count(u64::from(s.tool_calls)), versus(&|s| f64::from(s.tool_calls))));
    let errors = row(t("Errors"), None, &count(u64::from(s.errors)));
    // A project's page would list every project's: those are the period's.
    totals.add(&if project.is_none() && s.errors > 0 {
        let (from, to, nav) = (o.from, o.to, nav.clone());
        opens(errors, move || open_calls(&nav, CallFilter::Failed, from, to))
    } else {
        errors
    });
    content.append(&totals);
    // Which agent did how much of it, once there's more than one.
    if o.agents.len() > 1 {
        content.append(&by_agent(&o.agents));
    }
    content.append(&did(s, |files| {
        if project.is_some() || s.files_changed == 0 {
            return files;
        }
        let (from, to, nav) = (o.from, o.to, nav.clone());
        opens(files, move || open_files(&nav, from, to))
    }));
    if let Of::All(weeks) = of {
        content.append(&weekly(weeks));
    }
    content.append(&activity(o));
    if o.heat.iter().flatten().any(|n| *n > 0) {
        let busy = group(t("Busiest hours"));
        busy.set_description(Some(t("Prompts and replies by weekday and hour")));
        busy.add(&card(&super::charts::heat(&o.heat)));
        content.append(&busy);
    }
    content.append(&starting(o));
    content.append(&setup(t("As of the latest session"), &stats_text::overview_setup_rows(o)));
    content.append(&lists(o, project, nav));

    if project.is_none() && !o.projects.is_empty() {
        content.append(&project_list(o, period, nav));
    }
    if !o.models.is_empty() {
        content.append(&models(&o.models));
    }
    if !o.tools.is_empty() {
        let tools = group(t("Tools"));
        for (name, n) in o.tools.iter().take(TOP) {
            let tool = row(name, None, &count(u64::from(*n)));
            // A project's page would list every project's calls: those are the period's.
            if project.is_some() {
                tools.add(&tool);
                continue;
            }
            let (filter, from, to, nav) = (CallFilter::Tool(name.clone()), o.from, o.to, nav.clone());
            tools.add(&opens(tool, move || open_calls(&nav, filter.clone(), from, to)));
        }
        content.append(&tools);
    }
    if !o.commands.is_empty() {
        let commands = group(t("Commands"));
        for (name, n) in o.commands.iter().take(TOP) {
            commands.add(&row(name, None, &count(u64::from(*n))));
        }
        content.append(&commands);
    }
    if !o.top.is_empty() {
        let top = group(t("Sessions that wrote the most"));
        for session in o.top.iter().take(TOP) {
            let (id, title, nav) = (session.id.clone(), session.title.clone(), nav.clone());
            let open = move || super::session::open_session(&nav, &id, &title);
            let row = row(&session.title, Some(&session.project), &tokens(session.output));
            row.add_prefix(&signs::sign(Provider::of(&session.id)));
            top.add(&opens(row, open));
        }
        content.append(&top);
    }
    clamped(&content)
}

/// What each agent (Claude Code, Codex, Copilot) did.
fn by_agent(agents: &[stats::AgentUse]) -> adw::PreferencesGroup {
    let list = group(t("By agent"));
    for a in agents {
        let about = [
            super::format::sessions(a.sessions),
            stats_text::plural(a.prompts.into(), "{0} prompt", "{0} prompts"),
            stats::dollars(a.cost),
        ];
        let row = row(a.agent.name(), Some(&about.join(" · ")), &tokens(a.output));
        row.add_prefix(&signs::sign(a.agent));
        list.add(&row);
    }
    list
}

/// A chart in a group's frame.
pub(super) fn card(chart: &gtk::Widget) -> gtk::Widget {
    let frame = gtk::Frame::builder().child(chart).build();
    frame.add_css_class("view");
    frame.upcast()
}

/// The period's chart: what Claude wrote per hour, day or week.
fn activity(o: &Overview) -> gtk::Widget {
    let chart = group(t("When it was written"));
    let values = o.buckets.iter().map(|(_, a)| (a.output + a.agent_output) as f64).collect();
    let tips = o
        .buckets
        .iter()
        .map(|(at, a)| {
            let lines = stats_text::activity_lines(a).join("\n");
            format!("{}\n{lines}", stats_text::bucket_title(*at, o.bucket))
        })
        .collect();
    let name = |b: Option<&(i64, stats::Activity)>| {
        b.map(|(at, _)| super::format::bucket_name(*at, o.bucket)).unwrap_or_default()
    };
    let bars = super::charts::bars(values, tips, &name(o.buckets.first()), &name(o.buckets.last()));
    chart.add(&card(&bars));
    chart.upcast()
}

/// What the time working counts.
pub(super) const TIME_WORKING: &str =
    "From each prompt to its last step, added up. Includes time spent waiting for your answers.";

/// Adds how long the turns took to a page's totals.
pub(super) fn turn_times(totals: &adw::PreferencesGroup, s: &Summary) {
    let time = |secs: Option<i64>| secs.map_or("–".to_string(), stats_text::turn_time);
    let median = row(t("Median turn"), None, &time(s.median_turn()));
    median.set_tooltip_text(Some(t("Half of the turns were shorter than this.")));
    totals.add(&median);
    totals.add(&row(t("Longest turn"), None, &time(s.longest_turn())));
}

/// The row of how much of what Claude read came from the prompt cache.
pub(super) fn from_cache(s: &Summary) -> adw::ActionRow {
    let row = row(t("From the cache"), None, &stats_text::percent(s.tokens.cache_hit()));
    row.set_tooltip_text(Some(&stats_text::cache_tip(s)));
    row
}

/// What was done besides writing: subagents, files (whose row `files` may make open their list),
/// lines, commits and web lookups.
pub(super) fn did(s: &Summary, files: impl FnOnce(adw::ActionRow) -> adw::ActionRow) -> adw::PreferencesGroup {
    let group = group(t("What was done"));
    let tipped = |row: adw::ActionRow, tip: &str| {
        row.set_tooltip_text(Some(tip));
        row
    };
    let number = |title: &str, n: u32| row(title, None, &count(n.into()));
    group.add(&tipped(number(t("Subagents started"), s.agents), t("Subagents the sessions started.")));
    group.add(&files(number(t("Files changed"), s.files_changed)));
    let lines = row(t("Lines written"), None, &format!("+{} −{}", count(s.added), count(s.removed)));
    group.add(&tipped(lines, &stats_text::lines_tip(s)));
    group.add(&tipped(number(t("Commits"), s.commits), t("Successful git commit commands.")));
    group.add(&tipped(number(t("Web lookups"), s.web), t("Web searches and page fetches.")));
    group
}

/// The models: each one's share of the tokens written, what it read, its replies and API value.
pub(super) fn models(models: &[stats::ModelUse]) -> adw::PreferencesGroup {
    let group = group(t("Models"));
    group.set_description(Some(t(
        "Each one's share of the tokens written, what it read, its replies and its price at the API",
    )));
    let total = models.iter().map(|m| m.output).sum::<u64>().max(1) as f64;
    for m in models.iter().take(TOP) {
        let about = [
            stats_text::percent(Some(m.output as f64 / total)),
            f("{0} tokens read", &[&tokens(m.input)]),
            stats_text::plural(m.replies.into(), "{0} reply", "{0} replies"),
            stats::dollars(m.cost),
        ];
        group.add(&row(&m.name, Some(&about.join(" · ")), &tokens(m.output)));
    }
    group
}

/// The weekly limits drawn over their weeks: each agent's under its sign, in its colour when there's
/// more than one's.
fn weekly(weeks: &[(Provider, WeekChart)]) -> adw::PreferencesGroup {
    let several = weeks.len() > 1;
    let group = group(if several { t("Weekly limits") } else { t("Weekly limit") });
    if weeks.is_empty() {
        group.add(&row(t("No weekly limit data yet."), None, ""));
        return group;
    }
    let charts = gtk::Box::new(gtk::Orientation::Vertical, 18);
    for (who, week) in weeks {
        let Some(reset) = week.reset else { continue };
        let name = gtk::Label::new(Some(who.short_name()));
        name.add_css_class("heading");
        let note = gtk::Label::builder().label(week.note()).wrap(true).xalign(1.0).hexpand(true).build();
        note.add_css_class("dim-label");
        let over = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        over.append(&signs::sign(*who));
        over.append(&name);
        over.append(&note);
        let one = gtk::Box::new(gtk::Orientation::Vertical, 6);
        one.append(&over);
        one.append(&card(&super::charts::week(week, reset, os::now_ms() / 1000, several.then_some(*who))));
        charts.append(&one);
    }
    group.add(&charts);
    group
}

/// What a period's sessions started with: each one's context before its first reply, over time.
fn starting(o: &Overview) -> adw::PreferencesGroup {
    let group = group(t("Starting context"));
    let Some(median) = stats_text::median_start(o) else {
        group.add(&row(t("Not in the transcripts of this period."), None, ""));
        return group;
    };
    let about = f("How much was read before each session's first reply; median {0}", &[&tokens(median)]);
    group.set_description(Some(&about));
    let name = |s: Option<&(i64, u64)>| {
        s.map(|(at, n)| format!("{} · {}", super::format::when(*at), tokens(*n))).unwrap_or_default()
    };
    // One session makes no line.
    if let [only] = o.starts.as_slice() {
        group.add(&row(&super::format::when(only.0), None, &tokens(only.1)));
        return group;
    }
    let points = o.starts.iter().map(|(at, n)| (*at as f64, *n as f64)).collect();
    let starts = o.starts.clone();
    let tip = move |i: usize| {
        let (at, n) = starts.get(i)?;
        Some(format!("{}\n{}", super::format::when(*at), f("{0} tokens before the first reply", &[&tokens(*n)])))
    };
    group.add(&card(&super::charts::line(points, tip, &name(o.starts.first()), &name(o.starts.last()))));
    group
}

/// What a session loaded (`rows`): skills, MCP servers, agent types, instructions, memory.
pub(super) fn setup(about: &str, rows: &[(&'static str, String)]) -> adw::PreferencesGroup {
    let group = group(t("Setup"));
    if !about.is_empty() {
        group.set_description(Some(about));
    }
    if rows.is_empty() {
        group.add(&row(t("Not in this transcript."), None, ""));
    }
    for (name, value) in rows {
        group.add(&row(name, None, value));
    }
    group
}

/// The lists: the longest turns and common failures, and, on the overview of all projects only
/// (as on Windows), the period's tool calls and files and every session and project.
fn lists(o: &Overview, project: Option<&str>, nav: &adw::NavigationView) -> gtk::Widget {
    use super::lists;
    use trayward_core::lists as found;
    let all = group(t("Lists"));
    let (from, to) = (o.from, o.to);
    // A project's page would list every project's calls and files: those are the period's.
    if project.is_none() {
        all.add(&calls_row(from, to, nav));
        all.add(&files_row(from, to, nav));
    }
    if !o.longest.is_empty() {
        let longest = o.longest.clone();
        let turns = opens(row(t("Longest turns"), Some(t("From a prompt to its last step")), ""), {
            let nav = nav.clone();
            move || {
                let over = nav.clone();
                let list = lists::page(longest.clone(), lists::List::searched(found::turn_matches), move |r| {
                    let (id, title, nav) = (r.id.clone(), r.title.clone(), over.clone());
                    let row = lists::turn_row(&r.turn, Some(&r.title));
                    row.add_prefix(&signs::sign(Provider::of(&r.id)));
                    opens(row, move || super::session::open_session(&nav, &id, &title))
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
                let list = lists::page(failures.clone(), lists::List::searched(found::failure_matches), move |f| {
                    let (signature, nav) = (f.signature.clone(), over.clone());
                    opens(lists::failure_row(f), move || {
                        open_calls(&nav, CallFilter::Error(signature.clone()), from, to);
                    })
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
            push(&nav, t("All sessions"), work, |list: &Vec<SessionInfo>, nav| lists::sessions_page(list.clone(), nav));
        }
    });
    all.add(&sessions);
    let projects = opens(row(t("All projects"), Some(t("The latest worked in first")), ""), {
        let nav = nav.clone();
        move || {
            let work = || stats::projects(&stats::sessions(&roots(), &archived()));
            push_current(&nav, t("All projects"), work, |list: &Vec<stats::ProjectInfo>, nav| {
                let nav = nav.downgrade();
                let offers = lists::List::searched(found::project_matches)
                    .sorted(ProjectSort::Recent, found::sort_projects)
                    .saved("projects", csv::projects);
                lists::page(list.clone(), offers, move |p| {
                    let (path, nav) = (p.path.clone(), nav.clone());
                    opens(lists::project_row(p), move || {
                        if let Some(nav) = nav.upgrade() {
                            open_project(&nav, &path, Period::All);
                        }
                    })
                })
            });
        }
    });
    all.add(&projects);
    let storage = opens(row(t("Storage"), Some(t("The space the agents' own folders take")), ""), {
        let nav = nav.clone();
        move || push(&nav, t("Storage"), || stats::storage(&roots()), |s: &Vec<stats::Storage>, _| storage_page(s))
    });
    all.add(&storage);
    all.upcast()
}

/// The row that opens the period's tool calls, the newest first.
fn calls_row(from: i64, to: i64, nav: &adw::NavigationView) -> adw::ActionRow {
    let nav = nav.clone();
    opens(row(t("Tool calls"), Some(t("Each call, the newest first")), ""), move || {
        open_calls(&nav, CallFilter::All, from, to);
    })
}

/// The row that opens the period's files, read or changed, the most changed first.
fn files_row(from: i64, to: i64, nav: &adw::NavigationView) -> adw::ActionRow {
    let nav = nav.clone();
    opens(row(t("Files"), Some(t("Read or changed, the most changed first")), ""), move || {
        open_files(&nav, from, to);
    })
}

/// Pushes the files read or changed in `from..to`, counted on a thread.
fn open_files(nav: &adw::NavigationView, from: i64, to: i64) {
    let work = move || stats::files(&roots(), from, to);
    push(nav, t("Files"), work, |f: &Vec<stats::FileRow>, _| super::lists::files_page(f.clone()));
}

/// Pushes the tool calls of `from..to`, counted on a thread, showing those `filter` takes (one
/// tool's, those that failed, those that failed alike) until another is picked.
fn open_calls(nav: &adw::NavigationView, filter: CallFilter, from: i64, to: i64) {
    let work = move || stats::calls(&roots(), from, to);
    push(nav, &filter.title(), work, move |c: &Vec<stats::CallRow>, nav| {
        super::lists::calls_page(c.clone(), "", &filter, nav)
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
        let about = format!("{} · {}", stats::bytes(s.total.bytes), trayward_core::demo::shown_path(&s.dir));
        folders.set_description(Some(&super::plain(&about)));
        for u in &s.entries {
            // A known one by what it's for, its name under it.
            let (title, name) = match trayward_core::lists::storage_label(&u.label) {
                Some(label) => (label.to_string(), Some(u.label.as_str())),
                None => (u.label.clone(), None),
            };
            folders.add(&super::reveal::shows(row(&title, name, &stats::bytes(u.size.bytes)), &u.path));
        }
        content.append(&folders);
        if !s.projects.is_empty() {
            let projects = group(&f("Transcripts per project · {0}", &[&s.label]));
            projects.set_description(Some(t("Largest first")));
            for u in s.projects.iter().take(super::lists::SHOWN) {
                projects.add(&super::reveal::shows(row(&u.label, None, &stats::bytes(u.size.bytes)), &u.path));
            }
            content.append(&projects);
        }
    }
    clamped(&content)
}

/// Pushes the page for `period` of the project in the folder `path`, counted on a thread.
fn open_project(nav: &adw::NavigationView, path: &str, period: Period) {
    let (name, project, path) = (stats::project_name(path), path.to_string(), path.to_string());
    let kind = format!("project-{}", kind_of(&name));
    push_current(
        nav,
        &name,
        move || count_period(period, Some(&project)),
        move |o, nav| page(o, period, Of::Project(&path), kind.clone(), nav),
    );
}
