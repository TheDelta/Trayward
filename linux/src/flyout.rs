//! The flyout of Trayward's GNOME Shell extension: what Windows' flyout shows (`src/flyout.rs`),
//! worded here and sent as JSON with the status (`tray.rs`, `panel_json`), so the extension only
//! draws it. A click names an entry of the menu ([`Action`]), as any click in the top bar does: the
//! flyout can do nothing the menu can't.

use crate::i18n::{f, t};
use crate::view::Action;
use serde_json::{Map, Value, json};
use trayward_core::extensions::{self, Extension};
use trayward_core::flyout_text::{self as text, Tone};
use trayward_core::forecast::{Pace, Plan};
use trayward_core::forge::{self, Checks};
use trayward_core::gpg::Countdown;
use trayward_core::provider::Provider;
use trayward_core::sessions::{self, Status};
use trayward_core::tracking::codex::Hint;
use trayward_core::transcripts::Fill;
use trayward_core::update::{self, Release};
use trayward_core::web::data;
use trayward_core::{mailbox, snooze, timefmt};

/// The rows shown of the user's own merge and pull requests, as on Windows.
const MAX_MINE: usize = 6;
/// Where a click goes in the flyout's JSON until the menu's ids are known: an index into its clicks.
const CLICK: &str = "click";

/// The flyout as it's shown: a plain value, so the tray can tell when it changed. What changes by
/// itself with the time is in it as worded (`3m`), so it changes only when a word does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flyout {
    body: Value,
    clicks: Vec<Action>,
}

/// A session, with what its row says beyond the phone page's.
pub struct Session {
    pub row: data::Session,
    /// Done, and looked at since: shown quieter.
    pub seen: bool,
    /// How long its prompt cache lasts (seconds; past: run out).
    pub cache_left: Option<i64>,
    pub context: Option<Fill>,
    pub vscode: bool,
    pub archived: bool,
    pub change: Option<Pill>,
    pub can_open: bool,
    /// It has a live view that can be opened.
    pub live: bool,
    /// Unread messages in its project's inbox.
    pub mail: usize,
}

/// A session's merge or pull request, or its branch's pipeline.
pub struct Pill {
    pub text: String,
    pub tone: &'static str,
    /// What a click opens, for a request in the menu's list.
    pub url: Option<String>,
}

impl Pill {
    /// Of what `b`'s branch has; `title` is the session's own, which isn't said twice.
    pub fn of(b: &forge::Branch, title: &str) -> Option<Pill> {
        let text = forge::branch_line(b, title)?;
        let merged = b.change.as_ref().is_some_and(|c| c.state == forge::State::Merged);
        let checks = b.change.as_ref().map_or(b.checks, |c| c.checks);
        Some(Pill { text, tone: checks_tone(checks, merged), url: b.change.as_ref().map(|c| c.url.clone()) })
    }
}

/// What the flyout is made from.
pub struct State<'a> {
    pub now: i64,
    pub updated_at: Option<i64>,
    pub busy: bool,
    pub error: Option<String>,
    pub limits: &'a [data::Limits],
    /// Each agent's weekly limit split into its days, when its reset is known.
    pub weeks: Vec<(Provider, Plan)>,
    pub sessions: &'a [Session],
    pub mine: &'a [forge::Change],
    pub mailbox: Option<&'a mailbox::Snapshot>,
    pub extensions: &'a [&'a Extension],
    /// The system monitor's values: name and value.
    pub monitor: Vec<(String, String)>,
    pub gpg: Option<Countdown>,
    /// Until when notifications are snoozed, while they are.
    pub snoozed_until: Option<i64>,
    /// What to say of Codex's hooks, if anything.
    pub codex_hint: Option<Hint>,
    /// A newer release to point at.
    pub update: Option<&'a Release>,
    /// The settings and statistics windows can be opened.
    pub windows: bool,
}

impl State<'_> {
    /// `who`'s weekly limit, day by day.
    fn week(&self, who: Provider) -> Option<Plan> {
        self.weeks.iter().find(|(w, _)| *w == who).map(|(_, plan)| *plan)
    }
}

/// The clicks while the flyout is put together.
#[derive(Default)]
struct Clicks(Vec<Action>);

impl Clicks {
    fn add(&mut self, action: Action) -> Value {
        self.0.push(action);
        (self.0.len() - 1).into()
    }
}

/// The tone's name in the JSON (a style class of the extension).
fn tone(t: Tone) -> &'static str {
    match t {
        Tone::Dim => "dim",
        Tone::Good => "good",
        Tone::Warn => "warn",
        Tone::Bad => "bad",
    }
}

/// A limit's colour by how much is used: plain below 80 %.
fn level_tone(used: f64) -> &'static str {
    match data::level(used) {
        "crit" => "bad",
        "warn" => "warn",
        _ => "plain",
    }
}

fn checks_tone(checks: Option<Checks>, merged: bool) -> &'static str {
    match checks {
        _ if merged => "merged",
        Some(Checks::Passed) => "good",
        Some(Checks::Failed) => "bad",
        Some(Checks::Running) => "accent",
        _ => "dim",
    }
}

/// A share of a bar, 0 to 1, to a half percent: it moves on only when that shows.
fn share(v: f64) -> f64 {
    if v.is_finite() { (v.clamp(0.0, 1.0) * 200.0).round() / 200.0 } else { 0.0 }
}

/// The flyout of `s`.
pub fn build(s: &State) -> Flyout {
    let mut clicks = Clicks::default();
    let updated = match s.updated_at {
        _ if s.busy => t("Updating usage and sessions…").to_string(),
        Some(at) => f("Updated {0}", &[&timefmt::local_time(at, false)]),
        None => t("Not updated yet").to_string(),
    };
    let mut buttons = vec![json!({
        "icon": "refresh", "name": t("Update usage and sessions now"), "stay": true, CLICK: clicks.add(Action::Refresh),
    })];
    if s.windows {
        buttons.push(json!({ "icon": "statistics", "name": t("Statistics"), CLICK: clicks.add(Action::Statistics) }));
        buttons.push(json!({ "icon": "settings", "name": t("Settings"), CLICK: clicks.add(Action::Settings) }));
    }
    let limits: Vec<Value> = s.limits.iter().map(|l| provider(l, s)).collect();
    let states = s.sessions.iter().map(|r| (r.row.state, r.row.agents));
    let sessions: Vec<Value> = s.sessions.iter().map(|r| session(r, s.now, &mut clicks)).collect();
    let mut sections = Vec::new();
    if let Some(until) = s.snoozed_until {
        let line = json!({ "label": snooze::resume_line(until), CLICK: clicks.add(Action::Resume) });
        sections.push(json!({ "rows": [line] }));
    }
    if !s.mine.is_empty() {
        sections.push(mine(s.mine, &mut clicks));
    }
    let own = |at| s.extensions.iter().filter(move |e| e.position == at && !e.flyout.is_empty());
    sections.extend(own(extensions::Position::AfterChanges).map(|e| extension(e, s.now)));
    sections.extend(s.mailbox.filter(|m| m.root.is_some()).map(|m| inboxes(m, s.now, &mut clicks)));
    sections.extend(own(extensions::Position::Last).map(|e| extension(e, s.now)));
    sections.extend(s.gpg.as_ref().map(gpg));
    // Only with the settings window there, where the switch is.
    if let Some(hint) = s.codex_hint.filter(|_| s.windows) {
        let mut rows = vec![json!({ "label": hint.text(), CLICK: clicks.add(Action::Settings) })];
        if hint == Hint::Off {
            rows.push(json!({ "about": t("Don't show again"), CLICK: clicks.add(Action::HideCodexHint) }));
        }
        sections.push(json!({ "rows": rows }));
    }
    // As on Windows a newer release comes last: what's new, and the way to pass it over.
    if let Some(release) = s.update {
        let new = json!({
            "label": release.flyout_line(), "strong": true, CLICK: clicks.add(Action::Link(release.url.clone())),
        });
        let skip = clicks.add(Action::SkipUpdate(release.version.clone()));
        sections.push(json!({ "rows": [new, { "about": update::skip(), CLICK: skip }] }));
    }
    let body = json!({
        "title": t("Usage"),
        "more": t("More"),
        "updated": updated,
        "busy": s.busy,
        "buttons": buttons,
        "limits": limits,
        "error": s.error,
        "sessions": {
            "title": t("Sessions"),
            "note": text::counts(states),
            "none": t("No agent sessions."),
            "recent": t("Recent"),
            "rows": sessions,
        },
        "sections": sections,
        "tip": tip(s),
    });
    Flyout { body, clicks: clicks.0 }
}

/// The top bar's tooltip, row by row, as Windows' widget has it: the limits, today's budget, the
/// plan, the sessions; then the user's own extensions and the system monitor, each under a line.
fn tip(s: &State) -> Vec<Value> {
    let row = |label: &str, value: String, tone: &str| json!({ "label": label, "value": value, "tone": tone });
    let limit = |used: f64, resets_at: Option<i64>| {
        let used = format!("{used:.0} %");
        match resets_at.filter(|r| *r > s.now) {
            Some(r) => f("{0} · resets {1}", &[&used, &timefmt::local_time(r, r - s.now >= 86_400)]),
            None => used,
        }
    };
    let mut rows = Vec::new();
    for l in s.limits {
        let week = s.week(l.provider);
        for (i, r) in l.rows.iter().enumerate() {
            let Some(used) = r.used else { continue };
            // The weekly one is yellow when the week (or today) is over its pace.
            let over = i == 0 && week.is_some_and(|p| p.standing() > Pace::Under);
            let label = tip_label(l.provider, i, r);
            rows.push(row(&label, limit(used, r.resets_at), if over { "warn" } else { level_tone(used) }));
        }
        if let Some(plan) = &week {
            let (line, over) = text::day_budget(plan);
            let today = if l.provider == Provider::Claude { t("Today") } else { t("Codex today") };
            rows.push(row(today, line, if over { "warn" } else { "plain" }));
        }
        if l.provider == Provider::Claude {
            rows.extend(l.plan.clone().map(|plan| row(t("Plan"), plan, "plain")));
        }
    }
    if let Some(mail) = s.mailbox {
        rows.push(row(t("Mailbox"), mail.summary(), if mail.unread() > 0 { "warn" } else { "plain" }));
    }
    rows.push(row(t("Sessions"), text::active(s.sessions.iter().map(|r| (r.row.state, r.row.agents))), "plain"));
    if let (Some(_), Some(at)) = (&s.error, s.updated_at) {
        let when = timefmt::local_time(at, true);
        rows.push(row(t("Updated"), f("{0} (refresh failed)", &[&when]), "warn"));
    }
    if let Some(until) = s.snoozed_until {
        let (label, line) = snooze::row(until);
        rows.push(row(label, line, "plain"));
    }
    if let Some(release) = s.update {
        rows.push(row("Trayward", release.line(), "plain"));
    }
    for e in s.extensions.iter().filter(|e| !e.tooltip.is_empty()) {
        rows.push(json!({ "rule": true }));
        let stale = e.stale_note(s.now);
        rows.push(json!({ "label": e.label, "heading": true, "value": stale, "tone": "warn" }));
        if stale.is_none() {
            rows.extend(e.tooltip.iter().map(|r| {
                let mut row = extension_row(r, false, s.now);
                if r.state == extensions::State::Plain {
                    row["tone"] = "plain".into();
                }
                row
            }));
        }
    }
    if !s.monitor.is_empty() {
        rows.push(json!({ "rule": true }));
        rows.extend(s.monitor.iter().map(|(name, value)| row(name, value.clone(), "plain")));
    }
    rows
}

/// A limit's name in the tooltip: with whose it is, unless it's Claude's.
fn tip_label(who: Provider, i: usize, r: &data::LimitRow) -> String {
    match who {
        Provider::Claude => r.label.clone(),
        Provider::Codex if i == 0 => t("Codex weekly").to_string(),
        Provider::Codex if r.simulated => t("Codex 5-hour (simulated)").to_string(),
        Provider::Codex => t("Codex 5-hour").to_string(),
        Provider::Copilot => t("Copilot monthly").to_string(),
    }
}

/// One provider's limits: Claude's under the flyout's own heading, the others' each under theirs.
fn provider(l: &data::Limits, s: &State) -> Value {
    let claude = l.provider == Provider::Claude;
    let rows: Vec<Value> = l
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            // The weekly limit is the first row (`web::rows`).
            let week = s.week(l.provider).filter(|_| i == 0 && r.used.is_some());
            // On plans without a 5-hour limit, the weekly one says so.
            let only = claude && i == 0 && s.updated_at.is_some() && l.rows.iter().all(|r| !is_five_hour(r));
            limit(r, week, only, s.now)
        })
        .collect();
    json!({
        "provider": l.provider.key(),
        "name": if claude { None } else { Some(l.provider.name()) },
        "plan": l.plan,
        "note": l.at.map(|at| f("As of {0}", &[&timefmt::local_time(at, s.now - at > 20 * 3600)])),
        "rows": rows,
    })
}

fn is_five_hour(r: &data::LimitRow) -> bool {
    r.simulated || r.label == t("5-hour")
}

fn limit(r: &data::LimitRow, week: Option<Plan>, only: bool, now: i64) -> Value {
    let used = r.used.unwrap_or(0.0);
    let reset = match r.resets_at {
        Some(at) if at > now => {
            f("Resets in {0} · {1}", &[&timefmt::countdown(at - now), &timefmt::local_time(at, at - now > 20 * 3600)])
        }
        Some(_) => t("Reset, nothing used since").to_string(),
        None if r.used.is_some() => t("No reset scheduled").to_string(),
        None => t("No data yet").to_string(),
    };
    let reset = r.note.iter().cloned().chain([reset]).collect::<Vec<_>>().join(" · ");
    let mut lines = vec![json!({ "text": reset, "tone": "dim" })];
    if only {
        lines.push(json!({ "text": t("No 5-hour limit on this plan"), "tone": "dim" }));
    }
    let mut row = json!({
        "label": r.label,
        "value": r.used.map_or_else(|| "–".to_string(), |u| format!("{u:.0}%")),
        "tone": level_tone(used),
        "fill": share(used / 100.0),
    });
    if let Some(plan) = week {
        row["value"] = format!("{}%", text::dec(used)).into();
        row["tone"] = tone(text::pace_tone(plan.standing())).into();
        row["after"] = f("of {0}% even pace", &[&text::dec(plan.elapsed * 100.0)]).into();
        if let Some(today) = plan.today_used {
            let said = f("(Today: {0})", &[&text::pct(today)]);
            row["today"] = json!({ "text": said, "tone": tone(text::today_tone(&plan)) });
        }
        row["days"] = days(&plan).into();
        let (line, pace) = text::prediction(&plan);
        lines.push(json!({ "text": line, "tone": pace.map_or("dim", |p| tone(text::pace_tone(p))) }));
    }
    row["lines"] = lines.into();
    row
}

/// The days of the weekly bar, as Windows draws them: how much of each day's budget is used, the
/// time that passed behind it, where its budget ends when it used more.
fn days(plan: &Plan) -> Vec<Value> {
    plan.days
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let name = timefmt::weekday(d.middle());
            let fill = match d.used {
                Some(u) if d.budget > 0.0 => u / d.budget,
                Some(u) if u > 0.0 => 1.0,
                _ => 0.0,
            };
            let passed = match i.cmp(&plan.today) {
                std::cmp::Ordering::Less => 1.0,
                std::cmp::Ordering::Equal => d.passed(plan.now),
                std::cmp::Ordering::Greater => 0.0,
            };
            let today = i == plan.today;
            let (title, note, lines) = text::day_tip(plan, i, &name);
            let lines: Vec<Value> =
                lines.into_iter().map(|(text, ink)| json!({ "text": text, "tone": tone(ink) })).collect();
            json!({
                "name": name,
                "today": today,
                "warn": d.over() || (today && plan.today_over_pace()),
                "fill": share(fill),
                "passed": share(passed),
                "over": text::over_from(d).map(|o| share(f64::from(o))),
                "tone": tone(text::day_tone(plan, i)),
                "tip": { "title": title, "note": note, "lines": lines },
            })
        })
        .collect()
}

fn session(s: &Session, now: i64, clicks: &mut Clicks) -> Value {
    let r = &s.row;
    let idle = r.state == Status::Idle;
    let state = match r.state {
        Status::NeedsInput if r.urgent => "urgent",
        Status::Done if s.seen => "seen",
        status => data::state_key(status),
    };
    let mut pills = Vec::new();
    if !idle {
        pills.extend(s.change.as_ref().map(|c| {
            let mut pill = json!({ "text": c.text, "tone": c.tone });
            if let Some(url) = &c.url {
                pill[CLICK] = clicks.add(Action::Link(url.clone()));
            }
            pill
        }));
        pills.extend(s.context.map(|fill| {
            let percent = format!("{:.0}", fill.share * 100.0);
            let said = if fill.soon { "Context {0}% full · compacts soon" } else { "Context {0}% full" };
            json!({ "text": f(said, &[&percent]), "tone": if fill.soon { "bad" } else { "warn" } })
        }));
        pills.extend(r.watching.as_ref().map(|w| json!({ "text": f("👀 Watching: {0}", &[w]), "tone": "accent" })));
    }
    // The prompt cache: dim while there's time, red near its end, then a quiet "expired".
    let warn = s.cache_left.is_some_and(|left| left > 0 && left <= sessions::CACHE_WARN_SECS);
    let cache = match s.cache_left {
        Some(left) if left > 0 => {
            Some(json!({ "text": text::cache_time(left), "tone": if warn { "bad" } else { "dim" } }))
        }
        Some(_) if !idle => Some(json!({ "text": t("expired"), "tone": "warn" })),
        _ => None,
    };
    // What the user missed: a waiting session whose cache runs out or ran out, one that's done.
    let waits = r.state == Status::NeedsInput || (r.state == Status::Done && !s.seen);
    let missed = match s.cache_left {
        Some(left) if waits && left <= sessions::CACHE_WARN_SECS => Some("cache"),
        _ if r.state == Status::Done && !s.seen => Some("done"),
        _ => None,
    };
    let tag = match r.provider {
        Provider::Claude => s.archived.then(|| t("archived")),
        other => Some(other.name()),
    };
    let mut row = json!({
        "key": r.id,
        "compact": idle,
        "title": r.title,
        "project": r.project,
        "state": state,
        "status": sessions::status_line(r.state, &timefmt::ago(now - r.since)),
        "details": mailbox::mark(&r.details, s.mail),
        "icon": if s.vscode { "vscode" } else { "terminal" },
        "tag": tag,
        "agents": (r.agents > 0).then(|| text::subagents_label(r.agents)),
        "cache": cache,
        "missed": missed,
        "faded": s.archived && r.state != Status::NeedsInput,
        "pills": pills,
    });
    if s.can_open {
        row[CLICK] = clicks.add(Action::Open(r.id.clone()));
    }
    if s.live {
        row["live"] =
            json!({ "name": f("Live view of {0}", &[&r.title]), CLICK: clicks.add(Action::Live(r.id.clone())) });
    }
    row
}

fn mine(list: &[forge::Change], clicks: &mut Clicks) -> Value {
    let rows: Vec<Value> = list
        .iter()
        .take(MAX_MINE)
        .map(|c| {
            let project = c.project.rsplit('/').next().unwrap_or(&c.project);
            json!({
                "label": c.reference(),
                "strong": true,
                "about": format!("{project} · {}", c.title),
                "value": forge::state_text(c),
                "tone": checks_tone(c.checks, false),
                CLICK: clicks.add(Action::Link(c.url.clone())),
            })
        })
        .collect();
    json!({ "title": t("Your MRs and PRs"), "rows": rows })
}

fn inboxes(mail: &mailbox::Snapshot, now: i64, clicks: &mut Clicks) -> Value {
    let mut rows: Vec<Value> = mail
        .listed()
        .map(|inbox| {
            json!({
                "dot": "warn",
                "label": inbox.name,
                "strong": true,
                "value": inbox.unread_line(now),
                "tone": "warn",
                "below": inbox.newest(),
                CLICK: clicks.add(Action::Folder(inbox.path.clone())),
            })
        })
        .collect();
    if let (Some(line), Some(root)) = (mail.all_handled(), &mail.root) {
        rows.push(json!({ "dot": "good", "about": line, CLICK: clicks.add(Action::Folder(root.clone())) }));
    }
    let ink = if mail.unread() > 0 { "warn" } else { "dim" };
    json!({ "title": t("Mailbox"), "note": mail.heading(), "note_tone": ink, "rows": rows })
}

/// One of the user's own extensions: only to read, nothing in it can be clicked.
fn extension(e: &Extension, now: i64) -> Value {
    let stale = e.stale_note(now);
    let rows: Vec<Value> = e.flyout.iter().map(|row| extension_row(row, stale.is_some(), now)).collect();
    json!({ "title": e.label, "note": stale, "note_tone": "warn", "rows": rows })
}

fn extension_row(row: &extensions::Row, stale: bool, now: i64) -> Value {
    use extensions::{State as S, Value as V};
    let tone = |state| match state {
        _ if stale => "dim",
        S::Plain | S::Off => "dim",
        S::Ok => "good",
        S::Warn => "warn",
        S::Bad => "bad",
        S::Busy => "accent",
    };
    let ink = tone(row.state);
    let bar = match row.value {
        V::Progress { fraction, .. } => {
            let ink = if row.state == S::Plain && !stale { "accent" } else { ink };
            Some(json!({ "fill": share(fraction), "tone": ink }))
        }
        _ => None,
    };
    let mut out = json!({ "label": row.label, "value": row.text_by_minute(now), "tone": ink, "bar": bar });
    match &row.value {
        V::Status { .. } => out["dot"] = ink.into(),
        V::Group(_) => out["strong"] = true.into(),
        // Each number in its own colour; `value` says them all in one.
        V::Counts(counts) => {
            let number = |c: &extensions::Count| {
                let state = c.shown_state();
                json!({ "text": c.text(), "tone": if state == S::Plain && !stale { "plain" } else { tone(state) } })
            };
            out["counts"] = counts.iter().map(number).collect();
        }
        V::Progress { .. } | V::Time(_) | V::Elapsed(_) | V::Text(_) => {}
    }
    // Shown while the row is pointed at, as text: a heading as it is, the rest under it. Not of a
    // file that's out of date: what goes on now is no longer known.
    if !row.details.is_empty() && !stale {
        let line = |d: &extensions::Row| {
            let heading = matches!(d.value, V::Group(_));
            let text = d.text(now);
            let text = match (heading, text.is_empty()) {
                (_, true) => d.label.clone(),
                (true, _) => format!("{} · {text}", d.label),
                (false, _) => format!("{}: {text}", d.label),
            };
            let plain = if heading { "plain" } else { "dim" };
            let mut line = json!({ "text": text, "tone": if d.state == S::Plain { plain } else { tone(d.state) } });
            // Counted by the extension while it shows: with the seconds in here, all of it would be
            // sent and made again every second, the tooltip with it.
            if let V::Elapsed(at) = d.value {
                if (0..86_400).contains(&(now - at)) {
                    line["text"] = format!("{}:", d.label).into();
                    line["since"] = at.into();
                }
            }
            line
        };
        out["tip"] = json!({ "title": row.label, "lines": row.details.iter().map(line).collect::<Vec<_>>() });
    }
    out
}

fn gpg(key: &Countdown) -> Value {
    let bar = key.left.filter(|_| key.unlocked).map(|left| {
        let ink = if key.ending() { "warn" } else { "accent" };
        json!({ "fill": share(left as f64 / key.total.max(1) as f64), "tone": ink })
    });
    let row = json!({
        "icon": if key.unlocked { "unlocked" } else { "locked" },
        "label": key.label(),
        "value": key.note(),
        "tone": "dim",
        "bar": bar,
    });
    json!({ "rows": [row] })
}

impl Flyout {
    /// As the extension gets it: each click by its entry's id in the menu (`id`); one the menu
    /// doesn't have is left out, and what it's on can't be clicked.
    pub fn json(&self, id: impl Fn(&Action) -> Option<i32>) -> Value {
        fn walk(v: &Value, ids: &[Option<i32>]) -> Value {
            match v {
                Value::Object(o) => {
                    let mut out = Map::new();
                    for (key, value) in o {
                        if key == CLICK {
                            let at = value.as_u64().and_then(|n| usize::try_from(n).ok());
                            if let Some(id) = at.and_then(|n| ids.get(n).copied().flatten()) {
                                out.insert("id".to_string(), id.into());
                            }
                        } else {
                            out.insert(key.clone(), walk(value, ids));
                        }
                    }
                    Value::Object(out)
                }
                Value::Array(list) => list.iter().map(|v| walk(v, ids)).collect(),
                _ => v.clone(),
            }
        }
        let ids: Vec<Option<i32>> = self.clicks.iter().map(id).collect();
        walk(&self.body, &ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::forecast;
    use trayward_core::i18n::{self as lang, Choice};
    use trayward_core::usage::{Limit, Usage};
    use trayward_core::web::rows;

    const NOW: i64 = 1_800_000_000;

    fn empty() -> State<'static> {
        State {
            now: NOW,
            updated_at: Some(NOW),
            busy: false,
            error: None,
            limits: &[],
            weeks: Vec::new(),
            sessions: &[],
            mine: &[],
            mailbox: None,
            extensions: &[],
            monitor: Vec::new(),
            snoozed_until: None,
            codex_hint: None,
            update: None,
            gpg: None,
            windows: true,
        }
    }

    fn row(id: &str, state: Status) -> Session {
        Session {
            row: data::Session {
                id: id.into(),
                provider: Provider::Claude,
                title: "Fix the login".into(),
                project: "shop".into(),
                state,
                since: NOW - 180,
                waiting: None,
                details: "Opus 5.5 · 42k ctx".into(),
                urgent: false,
                agents: 0,
                watching: None,
                cache_until: None,
                live: true,
                terminal: false,
            },
            seen: false,
            cache_left: Some(3000),
            context: None,
            vscode: true,
            archived: false,
            change: None,
            can_open: true,
            live: true,
            mail: 0,
        }
    }

    fn sent(s: &State) -> Value {
        build(s).json(|_| Some(1))
    }

    /// The weekly limit with its days and forecast; the others with a plain bar.
    #[test]
    fn shows_a_newer_release_last_and_a_snooze_first() {
        lang::set(Choice::English);
        let release = Release { version: "0.5.0".into(), url: "https://github.com/x".into() };
        let flyout = build(&State { update: Some(&release), snoozed_until: Some(NOW + 60), ..empty() });
        let v = flyout.json(|a| Some(if matches!(a, Action::SkipUpdate(_)) { 7 } else { 8 }));
        let sections = v["sections"].as_array().unwrap();
        assert_eq!(sections[0]["rows"][0]["id"], 8);
        let last = &sections[sections.len() - 1]["rows"];
        assert_eq!(last[0]["label"], "Trayward 0.5.0 is out: what's new");
        assert_eq!((&last[1]["about"], &last[1]["id"]), (&"Skip this version".into(), &7.into()));
        assert!(v["tip"].as_array().unwrap().iter().any(|r| r["value"] == "Version 0.5.0 is out"));
    }

    /// The line about Codex's hooks opens the settings; only what's off can be put away.
    #[test]
    fn says_what_the_codex_hooks_need() {
        lang::set(Choice::English);
        let rows = |hint, windows| {
            let flyout = build(&State { codex_hint: Some(hint), windows, ..empty() });
            let v = flyout.json(|a| match a {
                Action::HideCodexHint => Some(7),
                Action::Settings => Some(8),
                _ => Some(1),
            });
            v["sections"].as_array().and_then(|s| s.last()).map(|s| s["rows"].clone())
        };
        let off = rows(Hint::Off, true).unwrap();
        assert_eq!((&off[0]["label"], &off[0]["id"]), (&"See when Codex needs your approval".into(), &8.into()));
        assert_eq!((&off[1]["about"], &off[1]["id"]), (&"Don't show again".into(), &7.into()));
        assert_eq!(rows(Hint::Trust, true).unwrap().as_array().unwrap().len(), 1);
        assert_eq!(rows(Hint::Off, false), None, "no settings window to switch them on");
    }

    #[test]
    fn limits_show_as_on_windows() {
        lang::set(Choice::English);
        let reset = NOW + 3 * 86_400;
        let usage = Usage {
            weekly: Some(Limit { used: 46.0, resets_at: Some(reset) }),
            five_hour: Some(Limit { used: 96.0, resets_at: Some(NOW + 7800) }),
            fable: None,
        };
        let limits = [rows::claude_limits(&usage, false, true, Some("Max".into()), NOW)];
        let weeks = vec![(Provider::Claude, forecast::plan(&[], 46.0, reset, NOW))];
        let v = sent(&State { limits: &limits, weeks, ..empty() });
        let claude = &v["limits"][0];
        assert_eq!((claude["plan"].as_str(), claude["name"].as_str()), (Some("Max"), None));
        let weekly = &claude["rows"][0];
        assert_eq!(weekly["days"].as_array().map(Vec::len), Some(7));
        assert_eq!(weekly["value"], "46%");
        assert!(weekly["after"].as_str().is_some_and(|a| a.ends_with("% even pace")), "{weekly}");
        assert!(weekly["days"][0]["tip"]["lines"][0]["text"].as_str().is_some_and(|t| t.starts_with("Daily budget")));
        assert!(weekly["lines"][1]["text"].as_str().is_some_and(|t| t.starts_with("Prediction")));
        let five = &claude["rows"][1];
        assert_eq!((five["value"].as_str(), five["tone"].as_str()), (Some("96%"), Some("bad")));
        assert_eq!((five["fill"].as_f64(), five["days"].is_null()), (Some(0.96), true));
        assert!(five["lines"][0]["text"].as_str().is_some_and(|t| t.starts_with("Resets in 2h 10m · ")));
        // A plan without a 5-hour limit says so.
        let only = [rows::claude_limits(&Usage { five_hour: None, ..usage }, false, true, None, NOW)];
        let v = sent(&State { limits: &only, ..empty() });
        assert_eq!(v["limits"][0]["rows"][0]["lines"][1]["text"], "No 5-hour limit on this plan");
    }

    /// Codex alone: its week by day with its pace and forecast, as Claude's, under its own name.
    #[test]
    fn the_week_of_codex_shows_as_that_of_claude() {
        lang::set(Choice::English);
        let reset = NOW + 3 * 86_400;
        let codex = trayward_core::codex::Limits {
            weekly: Some(Limit { used: 82.0, resets_at: Some(reset) }),
            five_hour: Some(Limit { used: 12.0, resets_at: None }),
            at: NOW,
        };
        let limits = [rows::codex_limits(Some("Plus"), &codex, true, NOW)];
        let weeks = vec![(Provider::Codex, forecast::plan(&[], 82.0, reset, NOW))];
        let v = sent(&State { limits: &limits, weeks, ..empty() });
        let (codex, weekly) = (&v["limits"][0], &v["limits"][0]["rows"][0]);
        assert_eq!((codex["name"].as_str(), codex["rows"][1]["days"].is_null()), (Some("Codex"), true));
        assert_eq!(weekly["days"].as_array().map(Vec::len), Some(7));
        assert!(weekly["after"].as_str().is_some_and(|a| a.ends_with("% even pace")), "{weekly}");
        assert!(weekly["lines"][1]["text"].as_str().is_some_and(|t| t.starts_with("Prediction")), "{weekly}");
        let tip = v["tip"].as_array().unwrap();
        let labels: Vec<&str> = tip.iter().filter_map(|r| r["label"].as_str()).collect();
        assert_eq!(labels, ["Codex weekly", "Codex 5-hour (simulated)", "Codex today", "Sessions"]);
        assert_eq!(tip[0]["tone"], "warn", "over its pace");
    }

    /// The subagents count with the sessions that work, in the heading and in the tooltip.
    #[test]
    fn subagents_count_with_the_sessions_that_work() {
        lang::set(Choice::English);
        let mut sessions = [row("a", Status::Working), row("b", Status::Done)];
        (sessions[0].row.agents, sessions[1].row.agents) = (2, 1);
        let v = sent(&State { sessions: &sessions, ..empty() });
        assert_eq!(v["sessions"]["note"], "1 working + 3 subagents · 1 done");
        assert_eq!(v["sessions"]["rows"][0]["agents"], "2 subagents");
        let tip = v["tip"].as_array().unwrap().iter().find(|r| r["label"] == "Sessions").unwrap();
        assert_eq!(tip["value"], "1 working + 3 subagents · 1 done");
    }

    #[test]
    fn sessions_say_what_was_missed_and_what_can_be_clicked() {
        lang::set(Choice::English);
        let needs = Session { cache_left: Some(200), ..row("a", Status::NeedsInput) };
        let change =
            Pill { text: "!42 · Pipeline failed".into(), tone: "bad", url: Some("https://x.example/42".into()) };
        let done = Session { change: Some(change), mail: 2, ..row("b", Status::Done) };
        let seen = Session { seen: true, can_open: false, live: false, cache_left: Some(-1), ..row("c", Status::Done) };
        let idle = Session { cache_left: Some(-1), ..row("d", Status::Idle) };
        let sessions = [needs, done, seen, idle];
        let v = sent(&State { sessions: &sessions, ..empty() });
        let rows = &v["sessions"]["rows"];
        assert_eq!(v["sessions"]["note"], "1 needs you · 2 done · 1 idle");
        assert_eq!(rows[0]["status"], "Needs you · 3m");
        assert_eq!((&rows[0]["missed"], &rows[0]["cache"]["text"]), (&"cache".into(), &"3:20".into()));
        assert_eq!((&rows[1]["missed"], &rows[1]["details"]), (&"done".into(), &"✉ 2 · Opus 5.5 · 42k ctx".into()));
        assert_eq!((&rows[1]["pills"][0]["tone"], &rows[1]["pills"][0]["id"]), (&"bad".into(), &1.into()));
        assert_eq!((&rows[2]["state"], &rows[2]["cache"]["text"]), (&"seen".into(), &"expired".into()));
        assert!(rows[2]["id"].is_null() && rows[2]["live"].is_null() && rows[2]["missed"].is_null());
        assert_eq!((&rows[3]["compact"], rows[3]["cache"].is_null()), (&true.into(), true));
    }

    /// A click is an entry of the menu; what the menu doesn't have can't be clicked.
    #[test]
    fn clicks_go_by_the_menus_ids() {
        let sessions = [row("a", Status::Done)];
        let flyout = build(&State { sessions: &sessions, ..empty() });
        let v = flyout.json(|a| match a {
            Action::Open(id) if id == "a" => Some(12),
            Action::Settings => Some(3),
            _ => None,
        });
        assert_eq!(v["sessions"]["rows"][0]["id"], 12);
        assert!(v["sessions"]["rows"][0]["live"]["id"].is_null());
        let ids: Vec<Option<i64>> = v["buttons"].as_array().unwrap().iter().map(|b| b["id"].as_i64()).collect();
        assert_eq!(ids, [None, None, Some(3)]);
        assert!(!v.to_string().contains(CLICK));
        // Without the windows' program there's nothing to open but the usage's refresh.
        assert_eq!(sent(&State { windows: false, ..empty() })["buttons"].as_array().map(Vec::len), Some(1));
    }

    /// It changes only when something it says does, not with every second.
    #[test]
    fn a_second_later_it_says_the_same() {
        lang::set(Choice::English);
        let sessions = [row("a", Status::Working)];
        let weeks = |now| vec![(Provider::Claude, forecast::plan(&[], 46.0, NOW + 3 * 86_400, now))];
        let at = |now| build(&State { now, sessions: &sessions, weeks: weeks(now), ..empty() });
        assert_eq!(at(NOW), at(NOW + 1));
        assert_ne!(at(NOW), at(NOW + 60));
    }

    #[test]
    fn lists_show_under_the_sessions() {
        lang::set(Choice::English);
        let gpg = Countdown { unlocked: true, left: Some(300), total: 600, at_least: false };
        let text = r#"{"version": 1, "id": "backup", "label": "Backup",
            "flyout": [{"label": "Photos", "type": "progress", "value": 64, "state": "warn"}]}"#;
        let backup = trayward_core::extensions::parse(text, NOW).unwrap();
        let v = sent(&State { extensions: &[&backup], gpg: Some(gpg), error: Some("No network".into()), ..empty() });
        let s = &v["sections"];
        assert_eq!((&s[0]["title"], &s[0]["rows"][0]["bar"]["fill"]), (&"Backup".into(), &0.64.into()));
        assert!(s[0]["rows"][0]["id"].is_null(), "an extension's rows can't be clicked");
        assert_eq!((&s[1]["rows"][0]["icon"], &s[1]["rows"][0]["bar"]["fill"]), (&"unlocked".into(), &0.5.into()));
        assert_eq!(v["error"], "No network");
    }

    /// How long something has been going on is counted where it shows: what's sent stays the same
    /// from one second to the next, or the flyout would be made again under the pointer.
    #[test]
    fn what_goes_on_is_sent_once_a_minute_at_most() {
        lang::set(Choice::English);
        let row = r#"{"type": "elapsed", "label": "Up", "value": "1970-01-01T00:01:00Z",
            "details": [{"type": "elapsed", "label": "Running for", "value": "1970-01-01T00:01:00Z", "state": "busy"}]}"#;
        let text = format!(r#"{{"version": 1, "id": "ci", "label": "CI", "stale_after": 9999, "flyout": [{row}]}}"#);
        let e = trayward_core::extensions::parse(&text, 0).unwrap();
        let at = |now| extension(&e, now)["rows"][0].clone();
        assert_eq!(at(305), at(306));
        assert_eq!(at(305)["value"], "4m");
        let line = json!({ "text": "Running for:", "tone": "accent", "since": 60 });
        assert_eq!(at(305)["tip"], json!({ "title": "Up", "lines": [line] }));
        // Out of date: what goes on now isn't known any more.
        assert_eq!(at(20_000)["tip"], Value::Null);
    }

    /// A CI server's extension: right after the requests, its rows each in their own way.
    #[test]
    fn an_extension_with_numbers_and_statuses() {
        lang::set(Choice::English);
        let text = r#"{"version": 1, "id": "ci", "label": "GitLab", "position": "after-changes", "flyout": [
            {"type": "counts", "label": "Pipelines", "value": [
                {"label": "pending", "value": 3, "state": "warn"}, {"label": "failed", "value": 0, "state": "bad"},
                {"label": "open", "value": 2}]},
            {"type": "group", "label": "Runners", "value": "1 active"},
            {"type": "status", "label": "build-1", "value": "active", "detail": "2 jobs", "state": "busy",
             "details": [{"type": "group", "label": "unit-tests", "value": "group/web"},
                {"type": "group", "label": "deploy"},
                {"type": "text", "label": "Started", "value": "13:05"},
                {"type": "text", "label": "Queue", "value": "long", "state": "warn"},
                {"type": "elapsed", "label": "Running for", "value": "1970-01-01T00:01:00Z"}]},
            {"type": "elapsed", "label": "Up", "value": "1970-01-01T00:01:00Z"}]}"#;
        let ci = trayward_core::extensions::parse(text, NOW).unwrap();
        let last = Extension { label: "Backup".into(), position: extensions::Position::Last, ..ci.clone() };
        let mail = mailbox::Snapshot { root: Some("/x/mail".into()), ..Default::default() };
        let v = sent(&State { extensions: &[&last, &ci], mailbox: Some(&mail), ..empty() });
        let titles: Vec<&str> = v["sections"].as_array().unwrap().iter().filter_map(|s| s["title"].as_str()).collect();
        assert_eq!(titles, ["GitLab", "Mailbox", "Backup"]);
        let rows = &v["sections"][0]["rows"];
        // What it works on, while it's pointed at.
        let long_ago = format!("Running for: {}", trayward_core::timefmt::elapsed(NOW - 60));
        let tip = json!({ "title": "build-1", "lines": [
            { "text": "unit-tests · group/web", "tone": "plain" }, { "text": "deploy", "tone": "plain" },
            { "text": "Started: 13:05", "tone": "dim" }, { "text": "Queue: long", "tone": "warn" },
            { "text": long_ago, "tone": "dim" }] });
        assert_eq!((&rows[2]["tip"], &rows[0]["tip"]), (&tip, &Value::Null));
        let counts = json!([
            { "text": "3 pending", "tone": "warn" }, { "text": "0 failed", "tone": "dim" }, { "text": "2 open", "tone": "plain" },
        ]);
        assert_eq!((&rows[0]["counts"], &rows[0]["value"]), (&counts, &"3 pending · 0 failed · 2 open".into()));
        assert_eq!((&rows[1]["strong"], &rows[1]["value"]), (&true.into(), &"1 active".into()));
        assert_eq!((&rows[2]["dot"], &rows[2]["value"]), (&"accent".into(), &"active · 2 jobs".into()));
        // Out of date: all of it grey.
        let old = Extension { stale_after: Some(60), changed: NOW - 3600, ..ci };
        let v = sent(&State { extensions: &[&old], ..empty() });
        let rows = &v["sections"][0]["rows"];
        assert_eq!((&rows[0]["counts"][0]["tone"], &rows[2]["dot"]), (&"dim".into(), &"dim".into()));
    }

    /// The top bar's tooltip: Windows' rows; what's not known is left out.
    #[test]
    fn the_tooltip_says_the_limits_and_the_sessions() {
        lang::set(Choice::English);
        let week = Limit { used: 46.0, resets_at: Some(NOW + 3 * 86_400) };
        let usage = Usage { weekly: Some(week), five_hour: Some(Limit { used: 31.0, resets_at: None }), fable: None };
        let codex = trayward_core::codex::Limits {
            weekly: Some(Limit { used: 96.0, resets_at: None }),
            five_hour: None,
            at: NOW,
        };
        let limits = [
            rows::claude_limits(&usage, false, true, Some("Max".into()), NOW),
            rows::codex_limits(Some("Plus"), &codex, false, NOW),
        ];
        let text = r#"{"version": 1, "id": "backup", "label": "Backup",
            "tooltip": [{"label": "Photos", "type": "progress", "value": 64}]}"#;
        let backup = trayward_core::extensions::parse(text, NOW).unwrap();
        let sessions = [row("a", Status::NeedsInput), row("b", Status::Idle)];
        let v = sent(&State {
            limits: &limits,
            weeks: vec![(Provider::Claude, forecast::plan(&[], 46.0, NOW + 3 * 86_400, NOW))],
            sessions: &sessions,
            extensions: &[&backup],
            monitor: vec![("CPU".into(), "24 %".into())],
            error: Some("No network".into()),
            ..empty()
        });
        let tip = v["tip"].as_array().unwrap();
        let labels: Vec<&str> = tip.iter().map(|r| r["label"].as_str().unwrap_or("—")).collect();
        let first = ["Weekly", "5-hour", "Today", "Plan", "Codex weekly", "Sessions", "Updated"];
        assert_eq!(labels, [&first[..], &["—", "Backup", "Photos", "—", "CPU"]].concat());
        assert!(tip[0]["value"].as_str().is_some_and(|t| t.starts_with("46 % · resets ")), "{}", tip[0]);
        assert_eq!((&tip[1]["value"], &tip[4]["tone"]), (&"31 %".into(), &"bad".into()));
        assert_eq!((&tip[5]["value"], &tip[9]["bar"]["fill"]), (&"1 needs you".into(), &0.64.into()));
        assert!(tip[8]["heading"] == true && tip[7]["rule"] == true);
        assert_eq!(sent(&empty())["tip"][0]["value"], "None active");
    }

    #[test]
    fn tones_follow_the_checks_and_the_level() {
        let all = [Some(Checks::Running), Some(Checks::Passed), Some(Checks::Failed), Some(Checks::Canceled), None];
        assert_eq!(all.map(|c| checks_tone(c, false)), ["accent", "good", "bad", "dim", "dim"]);
        assert_eq!(checks_tone(Some(Checks::Failed), true), "merged");
        assert_eq!([10.0, 80.0, 95.0].map(level_tone), ["plain", "warn", "bad"]);
        assert_eq!([share(f64::NAN), share(2.0), share(0.501)], [0.0, 1.0, 0.5]);
    }
}
