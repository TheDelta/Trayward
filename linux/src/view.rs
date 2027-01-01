//! What the tray shows, made from the app's state: the bars of the icon, the short label
//! next to it, the tooltip and the menu. A plain value, so the tray can tell what changed
//! (and tell the desktop only that), and the tests can read it.

use crate::i18n::{f, t, tr};
use crate::prefs::Monitor;
use std::path::PathBuf;
use trayward_core::extensions::{Extension, Position, Row as ExtensionRow, Value as ExtensionValue};
use trayward_core::gpg::Countdown;
use trayward_core::mailbox;
use trayward_core::sessions::Status;
use trayward_core::snooze;
use trayward_core::sysmon::{self, Part, Sample};
use trayward_core::timefmt;
use trayward_core::update::{self, Release};
use trayward_core::usage::{Limit, Usage};

/// What the tray shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// How much of the 5-hour and of the weekly limit is used (percent); `None` when it's
    /// not known (yet) or the plan has no such limit.
    pub bars: [Option<f64>; 2],
    /// The short text next to the icon, where the tray shows one (GNOME's AppIndicator
    /// extension): `42% 60%`.
    pub label: String,
    /// The tooltip's lines.
    pub tooltip: Vec<String>,
    /// The tooltip's lines the menu doesn't have (the extensions' tooltip rows, the system
    /// monitor's detail): an extension from before the flyout
    /// (`flyout`) shows them at the menu's top.
    pub details: Vec<String>,
    /// A session needs the user: the tray may make the icon stand out.
    pub attention: bool,
    pub menu: Vec<Entry>,
    /// The same as Trayward's GNOME Shell extension draws it, in place of the menu.
    pub flyout: crate::flyout::Flyout,
}

/// A line of the menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// Text to read, not to click.
    Info(String),
    Separator,
    Action(String, Action),
    /// A setting that is on or off.
    Toggle(String, Action, bool),
    /// A submenu, with its entries.
    Submenu(String, Vec<Entry>),
}

/// What a click in the menu does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Refresh,
    /// Switches to the session: its window to the front (its folder in VS Code for one there).
    Open(String),
    Notifications,
    Autostart,
    /// Claude Code's hooks on or off ("Claude Code hooks").
    Hooks,
    /// Opens the settings window.
    Settings,
    /// Opens the statistics window.
    Statistics,
    /// Opens the window that pairs a phone with the web companion.
    Pair,
    /// Opens a Claude Code session's live view.
    Live(String),
    Quit,
    /// Not a click: the menu was opened, so what's done counts as seen.
    Opened,
    /// Opens a page in the browser: a merge or pull request's, a newer release's.
    Link(String),
    /// Doesn't point at this newer version again.
    SkipUpdate(String),
    /// Puts the flyout's line about Codex's hooks away, for good.
    HideCodexHint,
    /// Holds notifications back for so many minutes (0: until the morning).
    Snooze(i64),
    /// Ends a snooze.
    Resume,
    /// Opens a folder of the session mailbox (an inbox, or the mailbox) in the file manager.
    Folder(PathBuf),
    /// Not the menu's: the bubble with this number was clicked.
    Popup(u32),
}

/// What Trayward's own windows ask of the tray (`App1`, `Web1`), apart from the menu's clicks:
/// only the calls that pass the windows' check become one, and no menu entry can hold one.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// The settings window saved: its settings are read again.
    Reload,
    /// The live view of a session is open and asks about its dialog.
    LiveLook(String),
    /// An option of a session's dialog, picked in its live view under the dialog keyed as it says
    /// (none: an older window that doesn't say).
    LiveAnswer(String, u32, Option<String>),
    /// The settings window asks the web companion something.
    Web(crate::web::Ask),
    /// The settings window kept or removed a token, or asks again: GitLab and GitHub are asked
    /// again, and a locked keyring to unlock.
    Recheck,
    /// The settings window lets the user hear and see a notification of this kind, with this title.
    Try(trayward_core::sounds::Kind, String),
    /// The settings window asks GitHub for a newer version now.
    CheckUpdate,
}

/// A session as the menu lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub status: Status,
    /// What it's about (its title or last prompt), if known.
    pub about: Option<String>,
    /// It can be switched to: its window comes to the front.
    pub can_open: bool,
    /// What its branch has on GitLab or GitHub: `!42 Pipeline failed`.
    pub change: Option<String>,
    /// It has a live view (Claude Code's sessions).
    pub live: bool,
    /// Unread messages in the inbox of its project, while the mailbox is on.
    pub mail: usize,
    /// Since when it's in the state shown (unix seconds): `Done · 3m`.
    pub since: Option<i64>,
}

/// One of the user's own merge or pull requests, as the menu lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// `!42 Fix the login · Pipeline failed`.
    pub line: String,
    pub url: String,
}

impl Change {
    pub fn of(c: &trayward_core::forge::Change) -> Change {
        Change { line: trayward_core::forge::mine_line(c), url: c.url.clone() }
    }
}

/// An agent's limits as the icon and the label next to it show them.
#[derive(Clone, Debug, PartialEq)]
pub struct Top {
    /// Whose: said in the label when it shows more than one.
    pub name: &'static str,
    pub usage: Usage,
    /// The time until the 5-hour and the weekly limit reset, for one used up to the countdown's level.
    pub countdowns: [Option<String>; 2],
}

impl Top {
    fn bars(&self, now: i64) -> [Option<f64>; 2] {
        [self.usage.five_hour, self.usage.weekly].map(|l| l.map(|l| l.used_at(now)))
    }

    /// `42% 60%`, or the time left in place of a number.
    fn numbers(&self, now: i64) -> String {
        let short = |(used, left): (Option<f64>, &Option<String>)| {
            let used = used?;
            Some(left.clone().unwrap_or_else(|| format!("{used:.0}%")))
        };
        self.bars(now).into_iter().zip(&self.countdowns).filter_map(short).collect::<Vec<_>>().join(" ")
    }
}

/// The label: one agent's numbers, or each one's with its name: `Claude 42% 60% │ Codex 18% 41%`.
fn limits_label(top: &[Top], now: i64) -> String {
    match top {
        [one] => one.numbers(now),
        _ => top.iter().map(|one| format!("{} {}", one.name, one.numbers(now))).collect::<Vec<_>>().join(" │ "),
    }
}

/// What the view is made from.
pub struct State<'a> {
    /// Claude's.
    pub usage: Option<&'a Usage>,
    /// Whose limits the icon (the first one's) and the label show.
    pub top: &'a [Top],
    /// No agent with such limits is switched on.
    pub off: bool,
    /// Why there are no numbers (no login, the network), as the user reads it.
    pub problem: Option<String>,
    pub rows: &'a [Row],
    pub now: i64,
    pub notifications: bool,
    pub autostart: bool,
    /// Whether Claude Code's hooks report sessions as they change; `None` where they can't.
    pub hooks: Option<bool>,
    /// The settings and statistics windows can be opened (`trayward-gtk` is installed).
    pub windows: bool,
    /// The web companion listens: a phone can be paired.
    pub pairing: bool,
    /// Other agents' limits as shown, by name: `Codex weekly`, `Copilot monthly`.
    pub others: &'a [(String, Limit)],
    /// The GPG signing key's timer, while it's switched on and has looked.
    pub gpg: Option<Countdown>,
    /// The user's own open merge and pull requests in the sessions' projects, while shown.
    pub mine: &'a [Change],
    /// The system monitor's last second, while it's on, and how it shows.
    pub monitor: Option<(Monitor, Sample)>,
    /// The session mailbox, while it's on and its folder is known.
    pub mailbox: Option<&'a mailbox::Snapshot>,
    /// The user's own extensions that are switched on: only ever read, never clicked.
    pub extensions: &'a [&'a Extension],
    /// The newer release found, and whether the user skipped it.
    pub update: Option<(&'a Release, bool)>,
    /// Until when notifications are snoozed, while they are.
    pub snoozed_until: Option<i64>,
    /// Claude's 5-hour limit is a simulated one.
    pub simulated: bool,
}

/// The view of `s`.
pub fn build(s: &State) -> View {
    let bars = s.top.first().map(|top| top.bars(s.now)).unwrap_or_default();
    // With everything off, still something to see and to click.
    let mut label = if s.off { "–".to_string() } else { limits_label(s.top, s.now) };
    if let Some((m, sample)) = &s.monitor {
        let load = monitor_label(m, sample);
        if !load.is_empty() {
            label = [label, load].into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" │ ");
        }
    }
    let limits = limit_lines(s);
    let mut menu: Vec<Entry> = limits.iter().cloned().map(Entry::Info).collect();
    menu.push(Entry::Separator);
    if s.rows.is_empty() {
        menu.push(Entry::Info(t("No sessions right now").to_string()));
    }
    for row in s.rows {
        let line = session_line(row, s.now);
        menu.push(if row.can_open { Entry::Action(line, Action::Open(row.id.clone())) } else { Entry::Info(line) });
    }
    if !s.mine.is_empty() {
        menu.push(Entry::Separator);
        menu.push(Entry::Info(t("Your merge and pull requests").to_string()));
        menu.extend(s.mine.iter().map(|c| Entry::Action(c.line.clone(), Action::Link(c.url.clone()))));
    }
    menu.extend(extension_entries(s, Position::AfterChanges));
    if let Some(mail) = s.mailbox {
        menu.push(Entry::Separator);
        menu.extend(mailbox_entries(mail, s.now));
    }
    menu.extend(extension_entries(s, Position::Last));
    if let Some(key) = &s.gpg {
        menu.push(Entry::Separator);
        menu.push(Entry::Info(gpg_line(key)));
    }
    let live = live_views(s);
    if !live.is_empty() {
        menu.push(Entry::Submenu(t("Live view").to_string(), live));
    }
    menu.push(Entry::Separator);
    menu.push(Entry::Action(t("Refresh now").to_string(), Action::Refresh));
    menu.push(Entry::Toggle(t("Notifications").to_string(), Action::Notifications, s.notifications));
    menu.push(match s.snoozed_until {
        Some(until) => Entry::Action(snooze::resume_line(until), Action::Resume),
        None => {
            let choice = |&(label, minutes): &(&str, i64)| Entry::Action(tr(label), Action::Snooze(minutes));
            Entry::Submenu(snooze::title().to_string(), snooze::CHOICES.iter().map(choice).collect())
        }
    });
    if let Some(on) = s.hooks {
        menu.push(Entry::Toggle(t("Claude Code hooks").to_string(), Action::Hooks, on));
    }
    menu.push(Entry::Toggle(t("Start at login").to_string(), Action::Autostart, s.autostart));
    if s.windows {
        menu.push(Entry::Separator);
        if s.pairing {
            menu.push(Entry::Action(t("Pair a phone…").to_string(), Action::Pair));
        }
        menu.push(Entry::Action(t("Statistics…").to_string(), Action::Statistics));
        menu.push(Entry::Action(t("Settings…").to_string(), Action::Settings));
    }
    // A skipped one can still be downloaded from here, as on Windows.
    if let Some((release, skipped)) = s.update {
        menu.push(Entry::Separator);
        menu.push(Entry::Action(release.menu_line(), Action::Link(release.url.clone())));
        if !skipped {
            menu.push(Entry::Action(update::skip().to_string(), Action::SkipUpdate(release.version.clone())));
        }
    }
    menu.push(Entry::Separator);
    menu.push(Entry::Action(t("Quit").to_string(), Action::Quit));

    let mut tooltip = tooltip_lines(s, limits);
    // The extensions' tooltip rows, each under its label; out of date, the label says so and the
    // rows are left out, as on Windows.
    let mut details = Vec::new();
    for e in s.extensions.iter().filter(|e| !e.tooltip.is_empty()) {
        details.push(extension_heading(e, s.now));
        if e.stale(s.now).is_none() {
            details.extend(e.tooltip.iter().map(|row| format!("  {}", extension_line(row, s.now))));
        }
    }
    if let Some((m, sample)) = &s.monitor {
        details.extend(sysmon::rows(m.values(), sample).into_iter().map(|(name, what)| format!("{name}: {what}")));
    }
    tooltip.extend(details.iter().cloned());
    View {
        bars,
        label,
        tooltip,
        details,
        attention: sessions_that(s, Status::NeedsInput) > 0,
        menu,
        flyout: crate::flyout::Flyout::default(),
    }
}

/// The limits' lines, and what's wrong with reading them.
fn limit_lines(s: &State) -> Vec<String> {
    let five = s.usage.and_then(|u| u.five_hour);
    let weekly = s.usage.and_then(|u| u.weekly);
    let mut limits: Vec<String> =
        [(if s.simulated { t("5-hour (simulated)") } else { t("5-hour") }, five), (t("Weekly"), weekly)]
            .into_iter()
            .filter_map(|(name, l)| Some(limit_line(name, l?, s.now)))
            .collect();
    if let Some(fable) = s.usage.and_then(|u| u.fable) {
        limits.push(limit_line("Fable", fable.limit, s.now));
    }
    limits.extend(s.others.iter().map(|(name, l)| limit_line(name, *l, s.now)));
    if limits.is_empty() && s.problem.is_none() {
        limits.push(t("No data yet").to_string());
    }
    limits.extend(s.problem.clone());
    limits
}

/// Each session's live view.
fn live_views(s: &State) -> Vec<Entry> {
    // A session's live view, from a submenu: a click on the session itself switches to it.
    s.rows
        .iter()
        .filter(|r| r.live && s.windows)
        .map(|r| {
            let line = [Some(r.name.clone()), r.about.as_deref().map(|a| short(a, 40))].into_iter().flatten();
            Entry::Action(line.collect::<Vec<_>>().join(" · "), Action::Live(r.id.clone()))
        })
        .collect()
}

/// How many sessions stand so.
fn sessions_that(s: &State, status: Status) -> usize {
    s.rows.iter().filter(|r| r.status == status).count()
}

/// The tooltip's lines: the limits', the sessions counted, what else is on.
fn tooltip_lines(s: &State, limits: Vec<String>) -> Vec<String> {
    let mut tooltip = limits;
    let (needs, working) = (sessions_that(s, Status::NeedsInput), sessions_that(s, Status::Working));
    if needs > 0 {
        tooltip.push(f("Sessions that need you: {0}", &[&needs]));
    }
    if working > 0 {
        tooltip.push(f("Sessions working: {0}", &[&working]));
    }
    if let Some(mail) = s.mailbox {
        tooltip.push(format!("{}: {}", t("Mailbox"), mail.summary()));
    }
    tooltip.extend(s.gpg.as_ref().filter(|k| k.unlocked).map(gpg_line));
    if let Some(until) = s.snoozed_until {
        let (label, line) = snooze::row(until);
        tooltip.push(format!("{label}: {line}"));
    }
    if let Some((release, false)) = s.update {
        tooltip.push(format!("Trayward: {}", release.line()));
    }
    tooltip
}

/// `5-hour: 42 % · resets 14:10`: the time alone within a day, with the weekday after.
fn limit_line(name: &str, l: Limit, now: i64) -> String {
    let used = format!("{:.0}", l.used_at(now));
    match l.resets_at.filter(|&r| r > now) {
        Some(r) => f("{0}: {1} % · resets {2}", &[&name, &used, &timefmt::local_time(r, r - now >= 86_400)]),
        None => f("{0}: {1} %", &[&name, &used]),
    }
}

/// The system monitor next to the limits, short: `CPU 24% RAM 58% ↑820 KB/s ↓1.2 MB/s`, each
/// value as chosen (memory in GB, the GPU's video memory, the disks' rates); `–` for one that
/// was never read, `~` before one whose newer readings fail or are late. Each value keeps its width as it changes ([`pad`]), so the top bar doesn't
/// shift every second.
fn monitor_label(m: &Monitor, s: &Sample) -> String {
    let said = |v: Option<String>, part: Part, width: usize| {
        let mark = if s.old(part).is_some() { "~" } else { "" };
        pad(&v.map_or_else(|| "–".to_string(), |v| format!("{mark}{v}")), width)
    };
    let pct = |v: Option<f32>, part| said(v.map(|v| format!("{v:.0}%")), part, 4);
    let gb = |v: Option<f64>, part| said(v.map(sysmon::gb), part, 7);
    let rate = |v: Option<f64>, part| said(v.map(sysmon::rate), part, 8);
    let mut parts = Vec::new();
    if m.cpu {
        parts.push(format!("CPU {}", pct(s.cpu, Part::Cpu)));
    }
    if m.ram {
        parts.push(format!(
            "RAM {}",
            if m.ram_gb { gb(s.ram_bytes.map(|(used, _)| used), Part::Ram) } else { pct(s.ram, Part::Ram) }
        ));
    }
    if m.gpu {
        parts.push(format!(
            "GPU {}",
            if m.gpu_memory { gb(s.vram.map(|(used, _)| used), Part::Vram) } else { pct(s.gpu, Part::Gpu) }
        ));
    }
    if m.net {
        parts.push(format!("↑{} ↓{}", rate(s.up, Part::Net), rate(s.down, Part::Net)));
    }
    if m.disk {
        parts.push(if m.disk_rates {
            format!("R {} W {}", rate(s.disk_read, Part::DiskRates), rate(s.disk_write, Part::DiskRates))
        } else {
            format!("{} {}", t("Disk"), pct(s.disk, Part::Disk))
        });
    }
    parts.join("  ")
}

/// `text` widened to `width` characters with figure spaces before it (as wide as a digit where
/// digits are all as wide, as in the top bar).
fn pad(text: &str, width: usize) -> String {
    let short = width.saturating_sub(text.chars().count());
    format!("{}{text}", "\u{2007}".repeat(short))
}

/// The session mailbox in the menu, as in the flyout (the core's words): a heading with what's
/// unread, a line per inbox with unread messages (how many, how long the oldest has waited, the
/// newest's sender and topic), or one line for all once everything was handled. A click opens
/// the inbox's folder.
fn mailbox_entries(mail: &mailbox::Snapshot, now: i64) -> Vec<Entry> {
    let mut entries = vec![Entry::Info(format!("{} · {}", t("Mailbox"), mail.heading()))];
    for inbox in mail.listed() {
        let mut line = format!("{} · {}", inbox.name, inbox.unread_line(now));
        if let Some(newest) = inbox.newest() {
            line = format!("{line} · {}", short(&newest, 48));
        }
        entries.push(Entry::Action(line, Action::Folder(inbox.path.clone())));
    }
    if let (Some(line), Some(root)) = (mail.all_handled(), &mail.root) {
        entries.push(Entry::Action(line, Action::Folder(root.clone())));
    }
    entries
}

/// The user's own extensions that show at `position`, each under a line and its label, as in
/// the flyout: text to read, nothing that opens, runs or sends.
fn extension_entries(s: &State, position: Position) -> Vec<Entry> {
    let mut entries = Vec::new();
    for e in s.extensions.iter().filter(|e| e.position == position && !e.flyout.is_empty()) {
        entries.push(Entry::Separator);
        entries.push(Entry::Info(extension_heading(e, s.now)));
        entries.extend(e.flyout.iter().map(|row| Entry::Info(extension_line(row, s.now))));
    }
    entries
}

/// An extension's label, with how long its file hasn't changed when that's longer than it said
/// is fine: `Backup · Not updated for 2h`.
fn extension_heading(e: &Extension, now: i64) -> String {
    match e.stale_note(now) {
        Some(note) => format!("{} · {note}", e.label),
        None => e.label.clone(),
    }
}

/// An extension's row: `Photos: 412 of 640 GB`; a heading of its own as `Runners · 4 active`.
fn extension_line(row: &ExtensionRow, now: i64) -> String {
    match &row.value {
        ExtensionValue::Group(value) if value.is_empty() => row.label.clone(),
        ExtensionValue::Group(value) => format!("{} · {value}", row.label),
        _ => format!("{}: {}", row.label, row.text_by_minute(now)),
    }
}

/// `GPG key unlocked · locks in about 23m`.
fn gpg_line(key: &Countdown) -> String {
    format!("{} · {}", key.label(), key.note())
}

/// `shop · Needs you · 3m · ✉ 2 · !42 Pipeline failed · Fix the login` (at `now`, unix seconds).
fn session_line(row: &Row, now: i64) -> String {
    let label = row.status.label();
    let state = match row.since {
        Some(since) => format!("{label} · {}", trayward_core::timefmt::ago(now - since)),
        None => label.to_string(),
    };
    let state = state.as_str();
    let about = row.about.as_deref().map(|a| short(a, 48));
    let mail = (row.mail > 0).then(|| mailbox::mark("", row.mail));
    [Some(row.name.as_str()), Some(state), mail.as_deref(), row.change.as_deref(), about.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `text` on one line, cut to `max` characters with `…`.
fn short(text: &str, max: usize) -> String {
    trayward_core::live::clip(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::{self, Choice};

    fn usage(now: i64) -> Usage {
        Usage {
            five_hour: Some(Limit { used: 42.4, resets_at: Some(now + 3600) }),
            weekly: Some(Limit { used: 60.0, resets_at: Some(now + 3 * 86_400) }),
            fable: None,
        }
    }

    fn top(name: &'static str, usage: Usage) -> Top {
        Top { name, usage, countdowns: [None, None] }
    }

    fn row(name: &str, status: Status, can_open: bool) -> Row {
        Row {
            id: format!("id-{name}"),
            name: name.into(),
            status,
            about: Some("Fix the login".into()),
            can_open,
            change: None,
            live: true,
            mail: 0,
            since: None,
        }
    }

    /// A session's state with how long it's been in it, as on Windows: `Done · 3m`.
    #[test]
    fn a_session_says_since_when() {
        let now = 1_794_398_400;
        let rows = [Row { since: Some(now - 180), ..row("shop", Status::Done, false) }];
        let v = build(&State { rows: &rows, now, ..empty() });
        assert!(v.menu.contains(&Entry::Info("shop · Done · 3m · Fix the login".into())), "{:?}", v.menu);
    }

    #[test]
    fn shows_the_limits_as_bars_label_and_lines() {
        let now = 1_794_398_400;
        let u = usage(now);
        let rows = [row("shop", Status::NeedsInput, true), row("api", Status::Working, false)];
        let v =
            build(&State { usage: Some(&u), top: &[top("Claude", u)], rows: &rows, now, autostart: false, ..empty() });
        assert_eq!(v.bars, [Some(42.4), Some(60.0)]);
        assert_eq!(v.label, "42% 60%");
        assert!(v.attention);
        let Entry::Info(five) = &v.menu[0] else { panic!("{:?}", v.menu) };
        assert!(five.starts_with("5-hour: 42 % · resets "), "{five}");
        let Entry::Info(week) = &v.menu[1] else { panic!("{:?}", v.menu) };
        // More than a day away: with its weekday.
        assert!(week.starts_with("Weekly: 60 % · resets ") && week.split(' ').count() > 6, "{week}");
        assert_eq!(v.menu[2], Entry::Separator);
        assert_eq!(v.menu[3], Entry::Action("shop · Needs you · Fix the login".into(), Action::Open("id-shop".into())));
        assert_eq!(v.menu[4], Entry::Info("api · Working · Fix the login".into()));
        assert!(v.menu.contains(&Entry::Toggle("Notifications".into(), Action::Notifications, true)));
        assert!(v.menu.contains(&Entry::Toggle("Start at login".into(), Action::Autostart, false)));
        assert_eq!(v.menu.last(), Some(&Entry::Action("Quit".into(), Action::Quit)));
        assert_eq!(v.tooltip.len(), 4, "{:?}", v.tooltip);
        assert_eq!(v.tooltip[2..], ["Sessions that need you: 1".to_string(), "Sessions working: 1".to_string()]);
    }

    #[test]
    fn other_agents_limits_come_after_claude_codes() {
        let now = 1_794_398_400;
        let u = usage(now);
        let others = [("Codex weekly".to_string(), Limit { used: 12.0, resets_at: None })];
        let v = build(&State { usage: Some(&u), now, autostart: false, others: &others, ..empty() });
        assert_eq!(v.menu[2], Entry::Info("Codex weekly: 12 %".into()));
        assert_eq!(v.menu[3], Entry::Separator);
    }

    #[test]
    fn the_top_bar_shows_whose_limits_it_is_given() {
        let now = 1_794_398_400;
        let codex = Usage { five_hour: None, ..usage(now) };
        let both = [top("Claude", usage(now)), top("Codex", codex)];
        let v = build(&State { top: &both, now, ..empty() });
        assert_eq!((v.label.as_str(), v.bars), ("Claude 42% 60% │ Codex 60%", [Some(42.4), Some(60.0)]));
        let v = build(&State { top: &both[1..], now, ..empty() });
        assert_eq!((v.label.as_str(), v.bars), ("60%", [None, Some(60.0)]), "alone, without its name");
        // Everything off: a placeholder, so there's still something to click.
        let v = build(&State { off: true, now, ..empty() });
        assert_eq!((v.label.as_str(), v.bars), ("–", [None, None]));
    }

    #[test]
    fn says_why_there_are_no_numbers() {
        let v = build(&State { problem: Some("No login".into()), notifications: false, ..empty() });
        assert_eq!(v.bars, [None, None]);
        assert!(v.label.is_empty() && !v.attention);
        assert_eq!(v.menu[0], Entry::Info("No login".into()));
        assert_eq!(v.menu[2], Entry::Info("No sessions right now".into()));
        let nothing = build(&empty());
        assert_eq!(nothing.menu[0], Entry::Info("No data yet".into()));
    }

    #[test]
    fn a_reset_that_passed_shows_no_time() {
        let now = 1_794_398_400;
        let u = Usage { five_hour: Some(Limit { used: 80.0, resets_at: Some(now - 1) }), ..Default::default() };
        let v = build(&State { usage: Some(&u), top: &[top("Claude", u)], now, ..empty() });
        // Reset: nothing used until the next use.
        assert_eq!(v.menu[0], Entry::Info("5-hour: 0 %".into()));
        assert_eq!(v.label, "0%");
    }

    #[test]
    fn instant_updates_show_where_they_can_be_had() {
        let state = |hooks| State { hooks, ..empty() };
        let toggle = |v: &View| v.menu.iter().find(|e| matches!(e, Entry::Toggle(_, Action::Hooks, _))).cloned();
        assert_eq!(toggle(&build(&state(None))), None);
        assert_eq!(
            toggle(&build(&state(Some(false)))),
            Some(Entry::Toggle("Claude Code hooks".into(), Action::Hooks, false))
        );
        assert_eq!(
            toggle(&build(&state(Some(true)))),
            Some(Entry::Toggle("Claude Code hooks".into(), Action::Hooks, true))
        );
    }

    #[test]
    fn the_windows_open_from_the_menu_where_they_are_installed() {
        let state = |windows| State { windows, ..empty() };
        let has = |v: &View, a: Action| v.menu.iter().any(|e| matches!(e, Entry::Action(_, b) if *b == a));
        let without = build(&state(false));
        assert!(!has(&without, Action::Settings) && !has(&without, Action::Statistics));
        let with = build(&state(true));
        assert!(has(&with, Action::Settings) && has(&with, Action::Statistics));
        assert_eq!(with.menu.last(), Some(&Entry::Action("Quit".into(), Action::Quit)));
    }

    #[test]
    fn says_how_long_the_gpg_key_stays_unlocked() {
        i18n::set(Choice::English);
        let key = |unlocked, left| Countdown { unlocked, left, total: 600, at_least: false };
        let state = |gpg| State { gpg, ..empty() };
        let line = |v: &View| {
            v.menu.iter().find_map(|e| matches!(e, Entry::Info(l) if l.starts_with("GPG")).then(|| e.clone()))
        };
        assert_eq!(line(&build(&state(None))), None);
        let unlocked = build(&state(Some(key(true, Some(1380)))));
        assert_eq!(line(&unlocked), Some(Entry::Info("GPG key unlocked · locks in about 23m".into())));
        assert_eq!(unlocked.tooltip.last().map(String::as_str), Some("GPG key unlocked · locks in about 23m"));
        let locked = build(&state(Some(key(false, None))));
        assert_eq!(
            line(&locked),
            Some(Entry::Info("GPG key locked · asks for the passphrase on the next commit".into()))
        );
        // Locked, the tooltip has nothing to say about it.
        assert!(!locked.tooltip.iter().any(|l| l.starts_with("GPG")));
    }

    #[test]
    fn lists_the_users_requests_and_a_sessions_branch() {
        use trayward_core::forge::{Change as Request, Checks, Forge, State as Open};
        i18n::set(Choice::English);
        let request = Request {
            forge: Forge::GitLab,
            number: 42,
            title: "Fix the login".into(),
            url: "https://gitlab.example.com/group/shop/-/merge_requests/42".into(),
            project: "group/shop".into(),
            state: Open::Open,
            draft: false,
            checks: Some(Checks::Failed),
            checks_at: 0,
            updated: 0,
            branch: "login".into(),
        };
        let mine = [Change::of(&request), Change::of(&Request { draft: true, checks: None, ..request.clone() })];
        let mut row = row("shop", Status::Working, false);
        row.change = Some("!42 Pipeline failed".into());
        let rows = [row];
        let v = build(&State { rows: &rows, mine: &mine, ..empty() });
        assert_eq!(v.menu[2], Entry::Info("shop · Working · !42 Pipeline failed · Fix the login".into()));
        let at = v.menu.iter().position(|e| *e == Entry::Info("Your merge and pull requests".into())).unwrap();
        assert_eq!(
            v.menu[at + 1],
            Entry::Action("!42 Fix the login · Pipeline failed".into(), Action::Link(request.url.clone()))
        );
        assert_eq!(v.menu[at + 2], Entry::Action("!42 Fix the login · Draft".into(), Action::Link(request.url)));
        // None of the user's: no heading either.
        let none = build(&State { rows: &rows, ..empty() });
        assert!(!none.menu.contains(&Entry::Info("Your merge and pull requests".into())));
    }

    /// A state with nothing to show: each test sets what it's about.
    fn empty() -> State<'static> {
        State {
            usage: None,
            problem: None,
            rows: &[],
            now: 0,
            notifications: true,
            autostart: true,
            hooks: None,
            windows: false,
            others: &[],
            pairing: false,
            gpg: None,
            mine: &[],
            monitor: None,
            mailbox: None,
            extensions: &[],
            update: None,
            snoozed_until: None,
            simulated: false,
            top: &[],
            off: false,
        }
    }

    #[test]
    fn a_limit_nearly_used_up_counts_down() {
        trayward_core::i18n::set(trayward_core::i18n::Choice::English);
        let limit = |used| Some(Limit { used, resets_at: Some(3600) });
        let u = Usage { five_hour: limit(97.0), weekly: limit(60.0), ..Usage::default() };
        let near = [Top { countdowns: [Some("1h 0m".into()), None], ..top("Claude", u) }];
        let v = build(&State { usage: Some(&u), top: &near, simulated: true, ..empty() });
        assert_eq!(v.label, "1h 0m 60%");
        assert!(v.tooltip.iter().any(|l| l.starts_with("5-hour (simulated): 97 %")));
        // Only for a limit that's known.
        let unknown = [Top { countdowns: [Some("1h 0m".into()), None], ..top("Claude", Usage::default()) }];
        let v = build(&State { top: &unknown, ..empty() });
        assert_eq!(v.label, "");
    }

    #[test]
    fn offers_a_newer_release_and_snoozing() {
        trayward_core::i18n::set(trayward_core::i18n::Choice::English);
        let release = Release { version: "0.5.0".into(), url: "https://github.com/x".into() };
        let get = Entry::Action("Version 0.5.0 is out: download".into(), Action::Link(release.url.clone()));
        let skip = Entry::Action("Skip this version".into(), Action::SkipUpdate("0.5.0".into()));
        let v = build(&State { update: Some((&release, false)), ..empty() });
        assert!(v.menu.contains(&get) && v.menu.contains(&skip));
        assert!(v.tooltip.contains(&"Trayward: Version 0.5.0 is out".to_string()));
        // Skipped: still to be had, and nothing points at it.
        let v = build(&State { update: Some((&release, true)), ..empty() });
        assert!(v.menu.contains(&get) && !v.menu.contains(&skip));
        assert!(!v.tooltip.iter().any(|l| l.contains("0.5.0")));
        // Snoozing: its choices, or its end while it lasts.
        let snooze = |v: &View| {
            v.menu.iter().find_map(|e| match e {
                Entry::Submenu(title, inner) if title == "Snooze notifications" => Some(inner.len()),
                _ => None,
            })
        };
        assert_eq!(snooze(&v), Some(4));
        let v = build(&State { snoozed_until: Some(3600), ..empty() });
        assert_eq!(snooze(&v), None);
        assert!(v.menu.iter().any(|e| matches!(e, Entry::Action(_, Action::Resume))));
        assert!(v.tooltip.iter().any(|l| l.starts_with("Snoozed: until")));
    }

    /// A mailbox with `shop`'s two unread messages (the oldest an hour old) and `api`'s handled ones.
    fn mail(now: i64) -> mailbox::Snapshot {
        use trayward_core::mailbox::{Inbox, Message};
        let message = |at, from: Option<&str>| Message {
            path: PathBuf::new(),
            from: from.map(str::to_string),
            topic: "dns change".into(),
            at,
            reply: false,
        };
        let inbox = |name: &str| Inbox {
            name: name.into(),
            path: PathBuf::from(format!("/m/{name}")),
            unread: Vec::new(),
            unread_count: 0,
            done: 2,
            last_done: None,
        };
        mailbox::Snapshot {
            root: Some(PathBuf::from("/m")),
            inboxes: vec![
                inbox("api"),
                mailbox::Inbox {
                    unread: vec![message(now - 3600, None), message(now - 60, Some("ops"))],
                    unread_count: 2,
                    ..inbox("shop")
                },
            ],
        }
    }

    #[test]
    fn the_mailbox_says_whats_unread_and_opens_its_inboxes() {
        i18n::set(Choice::English);
        let now = 1_794_398_400;
        let m = mail(now);
        let rows = [Row { mail: 2, ..row("shop", Status::NeedsInput, false) }];
        let v = build(&State { mailbox: Some(&m), rows: &rows, now, ..empty() });
        let at = v.menu.iter().position(|e| *e == Entry::Info("Mailbox · 2 unread".into())).unwrap();
        assert_eq!(v.menu[at - 1], Entry::Separator);
        assert_eq!(
            v.menu[at + 1],
            Entry::Action("shop · 2 unread · 1h · ops: dns change".into(), Action::Folder(PathBuf::from("/m/shop")))
        );
        // Handled inboxes aren't listed while something waits.
        assert_eq!(v.menu[at + 2], Entry::Separator);
        // The session whose inbox it is says so.
        assert!(v.menu.contains(&Entry::Info("shop · Needs you · ✉ 2 · Fix the login".into())), "{:?}", v.menu);
        assert!(v.tooltip.contains(&"Mailbox: 2 unread · shop".to_string()), "{:?}", v.tooltip);

        // All handled: one line for all of them, opening the mailbox.
        let handled = mailbox::Snapshot { inboxes: vec![m.inboxes[0].clone()], ..m.clone() };
        let v = build(&State { mailbox: Some(&handled), now, ..empty() });
        let at = v.menu.iter().position(|e| *e == Entry::Info("Mailbox · All handled".into())).unwrap();
        assert_eq!(v.menu[at + 1], Entry::Action("1 inboxes · 2 done".into(), Action::Folder(PathBuf::from("/m"))));
        assert!(v.tooltip.contains(&"Mailbox: All handled".to_string()));
        // One unread message, and a mailbox without inboxes: its heading alone.
        let one = mailbox::Snapshot {
            inboxes: vec![mailbox::Inbox {
                unread: m.inboxes[1].unread[..1].to_vec(),
                unread_count: 1,
                ..m.inboxes[1].clone()
            }],
            ..m.clone()
        };
        let v = build(&State { mailbox: Some(&one), now, ..empty() });
        assert!(v.menu.contains(&Entry::Info("Mailbox · 1 unread".into())));
        assert!(
            v.menu
                .contains(&Entry::Action("shop · 1 unread · 1h · dns change".into(), Action::Folder("/m/shop".into())))
        );
        let none = mailbox::Snapshot { inboxes: Vec::new(), ..m };
        let v = build(&State { mailbox: Some(&none), now, ..empty() });
        let at = v.menu.iter().position(|e| *e == Entry::Info("Mailbox · All handled".into())).unwrap();
        assert_eq!(v.menu[at + 1], Entry::Separator);
        // Off (or its folder not known): nothing of it.
        let v = build(&State { now, ..empty() });
        assert!(!v.menu.iter().any(|e| matches!(e, Entry::Action(_, Action::Folder(_)))));
        assert!(!v.tooltip.iter().any(|l| l.starts_with("Mailbox")));
    }

    #[test]
    fn extensions_show_their_rows_with_nothing_to_click() {
        i18n::set(Choice::English);
        let now = 1_794_398_400;
        // Everything a file can say, a link and a command too: only text comes of it.
        let file = r#"{"version": 1, "id": "nas-backup", "label": "Backup", "stale_after": 600,
            "tooltip": [{"label": "Backup", "type": "progress", "value": 64}],
            "flyout": [
                {"label": "Photos", "type": "progress", "value": 64, "text": "412 of 640 GB", "link": "https://x"},
                {"label": "Documents", "type": "text", "value": "Done", "state": "ok", "command": "rm -rf ~"}
            ]}"#;
        let fresh = trayward_core::extensions::parse(file, now - 60).unwrap();
        let old = Extension { changed: now - 7200, ..fresh.clone() };
        let quiet = Extension { flyout: Vec::new(), tooltip: Vec::new(), ..fresh.clone() };
        let shown = [&fresh, &old, &quiet];
        let v = build(&State { extensions: &shown, now, windows: true, ..empty() });
        let at = v.menu.iter().position(|e| *e == Entry::Info("Backup".into())).unwrap();
        assert_eq!(v.menu[at - 1], Entry::Separator);
        assert_eq!(v.menu[at + 1], Entry::Info("Photos: 412 of 640 GB".into()));
        assert_eq!(v.menu[at + 2], Entry::Info("Documents: Done".into()));
        assert_eq!(v.menu[at + 3], Entry::Separator);
        assert_eq!(v.menu[at + 4], Entry::Info("Backup · Not updated for 2h".into()));
        // Nothing of theirs can be clicked: the actions are the menu's own.
        let actions: Vec<&Action> =
            v.menu.iter().filter_map(|e| if let Entry::Action(_, a) = e { Some(a) } else { None }).collect();
        assert_eq!(actions, [&Action::Refresh, &Action::Statistics, &Action::Settings, &Action::Quit]);
        // The tooltip: each under its label; out of date, without its rows.
        assert_eq!(
            v.tooltip[1..],
            ["Backup".to_string(), "  Backup: 64 %".into(), "Backup · Not updated for 2h".into()]
        );
    }

    /// Right after the requests when it says so, before the mailbox; its headings and numbers
    /// as lines.
    #[test]
    fn an_extension_shows_where_it_says() {
        i18n::set(Choice::English);
        let file = r#"{"version": 1, "id": "ci", "label": "GitLab", "position": "after-changes", "flyout": [
            {"type": "counts", "label": "Pipelines", "value": [{"label": "pending", "value": 3}, {"label": "running", "value": 5}]},
            {"type": "group", "label": "Runners", "value": "1 active"},
            {"type": "status", "label": "build-1", "value": "active", "detail": "2 jobs"},
            {"type": "group", "label": "Projects"}]}"#;
        let ci = trayward_core::extensions::parse(file, 0).unwrap();
        let last = Extension { label: "Backup".into(), position: Position::Last, ..ci.clone() };
        let mail = trayward_core::mailbox::Snapshot { root: Some("/x/mail".into()), ..Default::default() };
        let v = build(&State { extensions: &[&last, &ci], mailbox: Some(&mail), ..empty() });
        let at = |label: &str| v.menu.iter().position(|e| matches!(e, Entry::Info(l) if l == label)).unwrap();
        let lines = ["Pipelines: 3 pending · 5 running", "Runners · 1 active", "build-1: active · 2 jobs", "Projects"];
        for (i, line) in lines.iter().enumerate() {
            assert_eq!(v.menu[at("GitLab") + 1 + i], Entry::Info(line.to_string()));
        }
        let mailbox =
            v.menu.iter().position(|e| matches!(e, Entry::Info(l) | Entry::Action(l, _) if l.starts_with("Mailbox")));
        assert!(mailbox.is_some_and(|m| at("GitLab") < m && m < at("Backup")), "{mailbox:?}");
    }

    #[test]
    fn shows_the_pcs_load_next_to_the_limits() {
        i18n::set(Choice::English);
        let now = 1_794_398_400;
        let u = usage(now);
        let all = Monitor { on: true, cpu: true, ram: true, gpu: true, net: true, disk: true, ..Monitor::default() };
        let sample = Sample {
            cpu: Some(24.4),
            ram: Some(58.0),
            ram_bytes: Some((18.6 * sysmon::GIB, 32.0 * sysmon::GIB)),
            up: Some(820_000.0),
            down: Some(1_234_000.0),
            disk_read: Some(2_000_000.0),
            ..Sample::default()
        };
        let v = build(&State { top: &[top("Claude", u)], monitor: Some((all, sample)), ..empty() });
        let f = '\u{2007}';
        assert_eq!(
            v.label,
            format!("42% 60% │ CPU {f}24%  RAM {f}58%  GPU {f}{f}{f}–  ↑820 KB/s ↓1.2 MB/s  Disk {f}{f}{f}–")
        );
        assert!(v.tooltip.contains(&"CPU: 24 %".to_string()), "{:?}", v.tooltip);
        assert!(v.tooltip.contains(&"RAM: 18.6 GB of 32.0 GB · 58 %".to_string()), "{:?}", v.tooltip);
        // For an extension without the flyout, the detail goes atop the menu: only it.
        assert!(v.details.contains(&"CPU: 24 %".to_string()) && v.details.iter().all(|d| v.tooltip.contains(d)));
        assert!(!v.details.iter().any(|d| d.starts_with("5-hour")), "the limits are in the menu already");
        // Shown the other ways: memory in GB, the disks' rates.
        let other = Monitor { ram_gb: true, disk_rates: true, cpu: false, gpu: false, net: false, ..all };
        let v = build(&State { monitor: Some((other, sample)), ..empty() });
        assert_eq!(v.label, format!("RAM 18.6 GB  R 2.0 MB/s W {f}{f}{f}{f}{f}{f}{f}–"));
        // A value whose newer readings fail: marked, and how old it is in the tooltip.
        if let Some(then) = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(42)) {
            let old = Sample { cpu: sample.cpu, read_at: [Some(then); 7], ..Sample::default() };
            let cpu = Monitor { on: true, cpu: true, ..Monitor::default() };
            let v = build(&State { monitor: Some((cpu, old)), ..empty() });
            assert_eq!(v.label, "CPU ~24%");
            assert!(
                v.tooltip.iter().any(|l| l.starts_with("CPU: 24 % · 4") && l.ends_with("s ago")),
                "{:?}",
                v.tooltip
            );
        }
        // Nothing chosen: the label is the limits'.
        let none = Monitor { on: true, ..Monitor::default() };
        assert_eq!(
            build(&State { top: &[top("Claude", u)], monitor: Some((none, sample)), ..empty() }).label,
            "42% 60%"
        );
    }

    #[test]
    fn opens_a_sessions_live_view_from_a_submenu() {
        i18n::set(Choice::English);
        let mut codex = row("api", Status::Working, false);
        codex.live = false;
        let rows = [row("shop", Status::NeedsInput, true), codex];
        let with = build(&State { rows: &rows, windows: true, ..empty() });
        let live = with.menu.iter().find_map(|e| match e {
            Entry::Submenu(label, entries) if label == "Live view" => Some(entries.clone()),
            _ => None,
        });
        // Only those with a live view.
        assert_eq!(live, Some(vec![Entry::Action("shop · Fix the login".into(), Action::Live("id-shop".into()))]));
        // Without the windows' program there's no live view to open.
        let without = build(&State { rows: &rows, windows: false, ..empty() });
        assert!(!without.menu.iter().any(|e| matches!(e, Entry::Submenu(label, _) if label == "Live view")));
    }

    #[test]
    fn long_titles_are_cut() {
        assert_eq!(short("one\n two", 48), "one two");
        assert_eq!(short(&"x".repeat(60), 10).chars().count(), 10);
        assert!(short(&"x".repeat(60), 10).ends_with('…'));
    }

    #[test]
    fn speaks_german() {
        i18n::set(Choice::German);
        let rows = [row("shop", Status::Done, false)];
        let v = build(&State { rows: &rows, ..empty() });
        assert_eq!(v.menu[0], Entry::Info("Noch keine Daten".into()));
        assert_eq!(v.menu[2], Entry::Info("shop · Fertig · Fix the login".into()));
        assert_eq!(v.menu.last(), Some(&Entry::Action("Beenden".into(), Action::Quit)));
        i18n::set(Choice::English);
    }
}
