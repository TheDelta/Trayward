//! What the windows show: the models of the widget, the tooltip, the flyout, the statistics and the
//! settings window.

use super::{
    App, DEMO_EXE_DIR, DONE_STAYS_MS, GPG_ENDING_SECS, MIN_SPIN, POSTED_STATS, PULSE_SECS, REFRESH_REST,
    SHAKE_EVERY_SECS, SHAKE_SECS, T_TIP, URGENT_AFTER_MS, now, stats_roots,
};
use crate::sessions::{Session, Status};
use crate::usage::{self, Usage};
use crate::win::{self, SendHwnd, now_ms, post_boxed};
use crate::{
    codex, copilot, extensions, flyout, forecast, forge, i18n, live_window, settings, settings_window, stats_window,
    timefmt, tip, transcripts, widget,
};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;
use windows::Win32::UI::WindowsAndMessaging::KillTimer;

impl App {
    /// The system monitor's cells for the widget, from the last samples.
    fn monitor_view(&self) -> Option<widget::Monitor> {
        use crate::sysmon::{self, Sample};
        let m = self.prefs.monitor;
        if m.bits() == 0 {
            return None;
        }
        let last = self.monitor.back().copied().unwrap_or_default();
        let dash = || "–".to_string();
        // The graph of a value, as shares of 0..1.
        let history = |f: &dyn Fn(&Sample) -> Option<f64>| -> Vec<f32> {
            if !m.graphs {
                return Vec::new();
            }
            self.monitor.iter().map(|s| f(s).unwrap_or(0.0).clamp(0.0, 1.0) as f32).collect()
        };
        let percent = |label, f: &dyn Fn(&Sample) -> Option<f32>| widget::Cell {
            label,
            value: f(&last).map_or_else(dash, |v| format!("{v:.0}%")),
            widest: &["100%"],
            level: f(&last),
            history: history(&|s| f(s).map(|v| f64::from(v) / 100.0)),
        };
        // An amount of memory (in use, size if known), drawn against its size
        // or else the most shown; red near full, like a percentage.
        let amount = |label, f: &dyn Fn(&Sample) -> Option<sysmon::Amount>| {
            let most = self.monitor.iter().filter_map(f).map(|(used, size)| size.unwrap_or(used)).fold(1.0, f64::max);
            widget::Cell {
                label,
                value: f(&last).map_or_else(dash, |(used, _)| sysmon::gb(used)),
                widest: &["88.8 GB", "888 GB"],
                level: f(&last).and_then(|(used, size)| size.map(|s| (used / s * 100.0) as f32)),
                history: history(&|s| f(s).map(|(used, size)| used / size.unwrap_or(most))),
            }
        };
        // Rates are drawn against the busiest second shown (at least 100 KB/s).
        let rate = |label, f: &dyn Fn(&Sample) -> Option<f64>| {
            let max = self.monitor.iter().filter_map(f).fold(100_000.0, f64::max);
            widget::Cell {
                label,
                value: f(&last).map_or_else(dash, sysmon::rate),
                widest: &["888 KB/s", "88 MB/s", "8.8 GB/s"],
                level: None,
                history: history(&|s| f(s).map(|v| v / max)),
            }
        };
        // Network (and disk use) left, disk rates next, CPU, memory and GPU right.
        let mut columns = Vec::new();
        let mut left = Vec::new();
        if m.net {
            left.push(rate("↑", &|s| s.up));
            left.push(rate("↓", &|s| s.down));
        }
        if m.disk && !m.disk_rates {
            left.push(percent("Disk", &|s| s.disk));
        }
        columns.push(left);
        if m.disk && m.disk_rates {
            columns.push(vec![rate("R", &|s| s.disk_read), rate("W", &|s| s.disk_write)]);
        }
        let mut right = Vec::new();
        if m.cpu {
            right.push(percent("CPU", &|s| s.cpu));
        }
        if m.ram {
            right.push(if m.ram_gb {
                amount("RAM", &|s| s.ram_bytes.map(|(used, size)| (used, Some(size))))
            } else {
                percent("RAM", &|s| s.ram)
            });
        }
        if m.gpu {
            right.push(if m.gpu_memory { amount("GPU", &|s| s.vram) } else { percent("GPU", &|s| s.gpu) });
        }
        columns.push(right);
        columns.retain(|c| !c.is_empty());
        Some(widget::Monitor { columns })
    }

    pub(super) fn refresh_state(&self) -> flyout::Refresh {
        let Some(started) = self.refresh_started else { return flyout::Refresh::Ready };
        let elapsed = started.elapsed();
        if self.fetching || self.awaiting_snapshot || elapsed < MIN_SPIN {
            // One turn per second; standing still without animations.
            let angle = if self.prefs.animations { ((elapsed.as_millis() * 360 / 1000) % 360) as u16 } else { 0 };
            flyout::Refresh::Busy(angle)
        } else if elapsed < REFRESH_REST {
            flyout::Refresh::Resting
        } else {
            flyout::Refresh::Ready
        }
    }

    /// The newer release to tell about: none while "Check for updates" is off (one found
    /// before stays kept, for when it's on again).
    pub(super) fn shown_update(&self) -> Option<&crate::update::Release> {
        self.update.as_ref().filter(|_| self.prefs.update_check)
    }

    /// The newer release to point at: one shown and not skipped. The flyout's line, the
    /// widget's and the sidebar's dots, the tooltip and the bubble; About and the menu
    /// keep a skipped one ([`shown_update`](Self::shown_update)).
    pub(super) fn new_update(&self) -> Option<&crate::update::Release> {
        self.shown_update().filter(|u| self.update_skipped.as_deref() != Some(u.version.as_str()))
    }

    /// What Settings → About says about updates.
    fn update_status(&self) -> settings_window::Status {
        use settings_window::{Status, Tone};
        if self.update_checking {
            return Status::new(Tone::Busy, i18n::t("Checking…"));
        }
        // Worth knowing, nothing wrong: blue, like the sidebar's dot.
        if let Some(u) = self.shown_update() {
            return Status::new(Tone::Info, i18n::f("Version {0} is out", &[&u.version]));
        }
        if crate::demo::active() {
            return Status::new(Tone::Plain, i18n::t("The demo doesn't check"));
        }
        if let Some(e) = &self.update_error {
            return Status::new(Tone::Warn, i18n::f("Couldn't check: {0}", &[e]));
        }
        match self.update_checked {
            Some(t) => Status::new(Tone::Good, i18n::f("Up to date · checked {0}", &[&timefmt::local_time(t, true)])),
            None => Status::new(Tone::Plain, i18n::t("Not checked yet")),
        }
    }

    /// The widget's tooltip: limits with reset times, plan and sessions.
    pub(super) fn show_tip(&mut self) {
        let Some(hwnd) = self.widgets.hovered() else { return };
        if self.flyout.visible() || self.bubble.visible() {
            return;
        }
        let Some((anchor, dpi)) = self.widgets.rect_of(hwnd) else { return };
        self.tip.show(self.tip_model(), anchor, dpi);
    }

    fn tip_model(&self) -> tip::Model {
        let t = now();
        let (u, simulated) = self.shown_usage();
        let mut rows = Vec::new();
        let mut warnings = Vec::new();
        let limit = |l: usage::Limit, weekday: bool| {
            let used = format!("{:.0} %", l.used_at(t));
            match l.resets_at {
                Some(r) => i18n::f("{0} · resets {1}", &[&used, &timefmt::local_time(r, weekday)]),
                None => used,
            }
        };
        let week = self.week_plan();
        if let Some(w) = u.weekly {
            // Yellow like the widget's W when the week (or today) is over its pace.
            if week.is_some_and(|p| p.standing() > forecast::Pace::Under) {
                warnings.push(rows.len());
            }
            rows.push((i18n::t("Weekly").to_string(), limit(w, true)));
        }
        if let Some(fable) = u.fable {
            rows.push(("Fable".to_string(), limit(fable.limit, true)));
        }
        if let Some(five) = u.five_hour {
            let label = if simulated { "5-hour (simulated)" } else { "5-hour" };
            rows.push((i18n::t(label).to_string(), limit(five, false)));
        }
        if let Some(plan) = week {
            let day = plan.today_day();
            let pct = |v: f64| if v < 9.95 { format!("{v:.1} %") } else { format!("{v:.0} %") };
            let fast = plan.today_over_pace();
            let text = match day.used {
                Some(used) if day.over() => i18n::f(
                    "{0} of {1} daily budget · {2} over",
                    &[&pct(used), &pct(day.budget), &pct(used - day.budget)],
                ),
                Some(used) if fast => i18n::f("{0} of {1} daily budget · over pace", &[&pct(used), &pct(day.budget)]),
                Some(used) => i18n::f("{0} of {1} daily budget", &[&pct(used), &pct(day.budget)]),
                None => i18n::f("{0} daily budget", &[&pct(day.budget)]),
            };
            if day.over() || fast {
                warnings.push(rows.len());
            }
            rows.push((i18n::t("Today").to_string(), text));
        }
        if let Some(plan) = &self.plan {
            rows.push((i18n::t("Plan").to_string(), plan.clone()));
        }
        if let (true, Some(l)) = (self.prefs.codex, self.codex.limits) {
            if let Some(w) = l.weekly {
                rows.push((i18n::t("Codex weekly").to_string(), limit(w, true)));
            }
            if let Some(five) = l.five_hour {
                rows.push((i18n::t("Codex 5-hour").to_string(), limit(five, false)));
            }
        }
        if let Some(q) = self.copilot_shown() {
            rows.push((i18n::t("Copilot monthly").to_string(), limit(q.limit, true)));
        }
        if self.prefs.mailbox && self.mailbox.root.is_some() {
            let waiting: Vec<&str> =
                self.mailbox.inboxes.iter().filter(|b| b.unread_count > 0).map(|b| b.name.as_str()).collect();
            let text = match self.mailbox.unread() {
                0 => i18n::t("All handled").to_string(),
                n => i18n::f("{0} unread · {1}", &[&n, &waiting.join(", ")]),
            };
            if !waiting.is_empty() {
                warnings.push(rows.len());
            }
            rows.push((i18n::t("Mailbox").to_string(), text));
        }
        let [needs, done, working] = self.session_counts();
        let mut parts = Vec::new();
        // The flyout's templates; "… " (with a space) is the plural.
        for (n, one, many) in [
            (needs, "{0} needs you", "{0} need you"),
            (working, "{0} working", "{0} working "),
            (done, "{0} done", "{0} done "),
        ] {
            if n > 0 {
                parts.push(i18n::f(if n == 1 { one } else { many }, &[&n]).trim_end().to_string());
            }
        }
        let sessions = if parts.is_empty() { i18n::t("None active").to_string() } else { parts.join(" · ") };
        rows.push((i18n::t("Sessions").to_string(), sessions));
        if let Some(until) = self.snoozed_until.filter(|u| *u > t) {
            rows.push((i18n::t("Snoozed").to_string(), i18n::f("until {0}", &[&timefmt::local_time(until, true)])));
        } else if self.prefs.muted {
            rows.push((i18n::t("Sounds").to_string(), i18n::t("Muted").to_string()));
        }
        if self.stale() {
            let when = self.fetched_at.map_or_else(|| i18n::t("never").to_string(), |at| timefmt::local_time(at, true));
            rows.push((i18n::t("Updated").to_string(), i18n::f("{0} (refresh failed)", &[&when])));
        }
        // A newer release: what the widget's dot is.
        if let Some(u) = self.new_update() {
            rows.push(("Trayward".to_string(), i18n::f("Version {0} is out", &[&u.version])));
        }
        // The user's own extensions, each under a line and its label, as in the flyout;
        // out of date, the label says so and the rows are left out.
        let mut looks = Vec::new();
        let mut headings = Vec::new();
        for e in self.extensions_shown().filter(|e| !e.tooltip.is_empty()) {
            rows.push(tip::DIVIDER);
            headings.push(rows.len());
            if let Some(age) = e.stale(t) {
                warnings.push(rows.len());
                rows.push((e.label.clone(), i18n::f("Not updated for {0}", &[&timefmt::ago(age)])));
                continue;
            }
            rows.push((e.label.clone(), String::new()));
            for row in &e.tooltip {
                looks.push((rows.len(), extension_look(row)));
                rows.push((row.label.clone(), row.text(t)));
            }
        }
        let system = self.monitor_rows();
        if !system.is_empty() {
            rows.push(tip::DIVIDER);
            rows.extend(system);
        }
        tip::Model { dark: self.dark, rows, warnings, looks, headings }
    }

    /// The user's own extensions that are shown: switched on, each of them too.
    fn extensions_shown(&self) -> impl Iterator<Item = &extensions::Extension> {
        let on = self.prefs.own_extensions;
        self.extensions.extensions().filter(move |e| on && self.prefs.extensions_on.contains(&e.id))
    }

    /// The system monitor's last second in detail, for the tooltip: each
    /// value switched on, with both its amount and its share.
    fn monitor_rows(&self) -> Vec<(String, String)> {
        use crate::sysmon::{gb, rate};
        let m = self.prefs.monitor;
        let Some(s) = self.monitor.back().filter(|_| m.bits() != 0) else { return Vec::new() };
        let pct = |v: f32| format!("{v:.0} %");
        let of = |used: f64, size: f64| {
            i18n::f("{0} of {1} · {2}", &[&gb(used), &gb(size), &pct((used / size * 100.0) as f32)])
        };
        let mut rows = Vec::new();
        if let Some(v) = s.cpu.filter(|_| m.cpu) {
            rows.push(("CPU".to_string(), pct(v)));
        }
        if let Some((used, size)) = s.ram_bytes.filter(|_| m.ram) {
            rows.push(("RAM".to_string(), of(used, size)));
        }
        if m.gpu {
            if let Some(v) = s.gpu {
                rows.push(("GPU".to_string(), i18n::f("{0} (busiest engine)", &[&pct(v)])));
            }
            match s.vram {
                Some((used, Some(size))) => rows.push((i18n::t("Video memory").to_string(), of(used, size))),
                Some((used, None)) => rows.push((i18n::t("Video memory").to_string(), gb(used))),
                None => {}
            }
        }
        if let (true, Some(up), Some(down)) = (m.net, s.up, s.down) {
            rows.push((
                i18n::t("Network").to_string(),
                i18n::f("↑ {0} sent · ↓ {1} received", &[&rate(up), &rate(down)]),
            ));
        }
        if m.disk {
            let mut parts = Vec::new();
            if let Some(v) = s.disk {
                parts.push(i18n::f("{0} busy", &[&pct(v)]));
            }
            if let Some(r) = s.disk_read {
                parts.push(i18n::f("read {0}", &[&rate(r)]));
            }
            if let Some(w) = s.disk_write {
                parts.push(i18n::f("write {0}", &[&rate(w)]));
            }
            if !parts.is_empty() {
                rows.push((i18n::t("Disk").to_string(), parts.join(" · ")));
            }
        }
        rows
    }

    pub(super) fn hide_tip(&mut self) {
        // SAFETY: our own window and timer id.
        let _ = unsafe { KillTimer(Some(self.ctl), T_TIP) };
        self.tip.hide();
    }

    /// What Settings → MQTT says about the connection (None: nothing to say).
    /// How MQTT stands, for its cards: a note on what was typed or pasted (a
    /// mistake), else the connection.
    fn mqtt_line(&self) -> Option<settings_window::Status> {
        use settings_window::{Status, Tone};
        if let Some(n) = &self.mqtt_note {
            return Some(Status::bad(n.clone()));
        }
        if crate::demo::active() {
            return Some(Status::new(Tone::Plain, i18n::t("The demo connects nowhere")));
        }
        if !self.prefs.mqtt || self.prefs.mqtt_broker.is_none() {
            return None;
        }
        Some(match &self.mqtt_status {
            None => Status::new(Tone::Busy, i18n::t("Connecting…")),
            Some(Ok(())) => Status::new(Tone::Good, i18n::t("Connected")),
            Some(Err(e)) => Status::bad(i18n::f("Not connected: {0}", &[e])),
        })
    }

    pub(super) fn refresh_settings(&mut self) {
        if self.settings.visible() {
            let model = self.settings_model();
            self.settings.set_model(model);
        }
    }

    /// Sessions that need the user, not hidden.
    pub(super) fn waiting(&self) -> impl Iterator<Item = &Session> {
        self.sessions.iter().filter(|s| self.listed(s) && s.status == Status::NeedsInput)
    }

    /// Codex's and Copilot's sessions, while they're switched on, with their provider's name.
    pub(super) fn other_sessions(&self) -> impl Iterator<Item = (&codex::Session, &'static str)> {
        let codex = self.codex.sessions.iter().filter(|_| self.prefs.codex).map(|s| (s, "Codex"));
        codex.chain(self.copilot.iter().filter(|_| self.prefs.copilot).map(|s| (s, "Copilot")))
    }

    /// Codex's and Copilot's sessions that need the user.
    pub(super) fn others_waiting(&self) -> impl Iterator<Item = &codex::Session> {
        self.other_sessions().map(|(s, _)| s).filter(|s| s.status == Status::NeedsInput)
    }

    /// Sessions that need the user, are done and are working (see
    /// `widget::STATES`), of every provider. Codex's and Copilot's count
    /// while they need the user or work, not when done: nothing says the
    /// user has seen them, so their dot would stay for the hour they count as done.
    pub(super) fn session_counts(&self) -> [usize; 3] {
        widget::STATES.map(|state| {
            let claude = self
                .sessions
                .iter()
                .filter(|s| {
                    self.listed(s)
                        && (s.status == state
                            || (state == Status::Done && self.finished(s, now_ms()) && self.cache_expiring(s)))
                })
                .count();
            let others = self.other_sessions().filter(|(s, _)| s.status == state && state != Status::Done).count();
            claude + others
        })
    }

    /// The needs-you dot glows with a slow pulse and shakes briefly every few seconds.
    fn attention(&self) -> widget::Attention {
        let at = now_ms();
        let waiting: Vec<&Session> = self.waiting().collect();
        let others: Vec<i64> = self.others_waiting().map(|s| s.since * 1000).collect();
        // Red when a session has waited long, or its cache is about to expire.
        let urgent = waiting.iter().any(|s| at - s.since_ms >= URGENT_AFTER_MS || self.cache_expiring(s))
            || others.iter().any(|since| at - since >= URGENT_AFTER_MS);
        let done_expiring = self.sessions.iter().any(|s| self.finished(s, at) && self.cache_expiring(s));
        if waiting.is_empty() && others.is_empty() && !done_expiring {
            return widget::Attention::default();
        }
        if !self.prefs.animations {
            let glow = if waiting.is_empty() && others.is_empty() { 0.0 } else { 0.45 };
            return widget::Attention { urgent, glow, shake: 0.0, done_expiring, done_glow: 0.45 };
        }
        let t = self.clock();
        let wave = 0.5 + 0.5 * (t * std::f32::consts::TAU / PULSE_SECS).sin();
        // Codex's and Copilot's sessions that wait count like Claude's.
        let nobody = waiting.is_empty() && others.is_empty();
        let glow = match (nobody, urgent) {
            (true, _) => 0.0,
            (false, true) => 0.5 + 0.5 * wave,
            (false, false) => 0.3 + 0.45 * wave,
        };
        let phase = t % SHAKE_EVERY_SECS;
        let shake = if !nobody && phase < SHAKE_SECS {
            2.0 * (phase * std::f32::consts::TAU * 5.0).sin() * (1.0 - phase / SHAKE_SECS)
        } else {
            0.0
        };
        // Rounded, so the widget only redraws when it would look different.
        let round = |v: f32, steps: f32| (v * steps).round() / steps;
        widget::Attention {
            urgent,
            glow: round(glow, 20.0),
            shake: round(shake, 10.0),
            done_expiring,
            done_glow: if done_expiring { round(0.5 + 0.5 * wave, 20.0) } else { 0.0 },
        }
    }

    /// Time left until each limit resets, once it's at the countdown level.
    fn countdowns(&self) -> [Option<String>; 2] {
        let (u, _) = self.shown_usage();
        crate::alerts::countdowns([u.weekly, u.five_hour], self.prefs.countdown_at, now())
    }

    /// The pinned session for the widget, while it's still listed: its state,
    /// or its prompt cache timer while Claude waits.
    fn pinned_view(&self) -> Option<widget::Pinned> {
        let id = self.pinned.as_deref()?;
        let s = self.sessions.get(id).filter(|s| self.listed(s))?;
        let row = session_row(s, now_ms());
        let line = match row.cache_left {
            // Agents at work matter more than the cache: the session isn't finished.
            _ if row.agents > 0 => status_line(row.status, &flyout::agents_label(row.agents)),
            Some(left) if left > 0 && row.status != Status::Working => format!("🕒 {}", flyout::cache_time(left)),
            _ => row.status_text.clone(),
        };
        let expiring = row.cache_left.is_some_and(|l| l > 0 && l <= flyout::CACHE_WARN_SECS);
        Some(widget::Pinned { name: row.workspace, status: row.status, line, urgent: row.urgent || expiring })
    }

    /// The pill under a session for its branch's merge or pull request, or
    /// the branch's pipeline. `session_title` is the row's own title: the
    /// request's title is left out when it would only repeat it.
    fn change_line(&self, folder: &str, session_title: &str) -> Option<flyout::ChangeLine> {
        if !self.prefs.forge || !self.prefs.forge_flyout {
            return None;
        }
        let b = self.forge.sessions.get(folder)?;
        match &b.change {
            Some(c) => {
                let state = match (c.state, c.checks) {
                    (forge::State::Merged, _) => i18n::t("Merged"),
                    (forge::State::Closed, _) => i18n::t("Closed"),
                    (_, Some(k)) => flyout::checks_text(c.forge, k),
                    (_, None) if c.draft => i18n::t("Draft"),
                    (_, None) => i18n::t("open"),
                };
                Some(flyout::ChangeLine {
                    // "!39 Fix the flaky login… · Pipeline failed": a short title, so the state still fits.
                    text: match short_title(&c.title, PILL_TITLE).filter(|_| !same_topic(&c.title, session_title)) {
                        Some(title) => i18n::f("{0} {1} · {2}", &[&c.reference(), &title, &state]),
                        None => i18n::f("{0} · {1}", &[&c.reference(), &state]),
                    },
                    url: Some(c.url.clone()),
                    checks: c.checks,
                    merged: c.state == forge::State::Merged,
                    tip: flyout::ChangeTip::of(c, state),
                })
            }
            // No merge request: the branch's own pipeline (GitLab).
            None => b.checks.map(|k| flyout::ChangeLine {
                text: i18n::f("{0} · {1}", &[&b.name, &flyout::checks_text(forge::Forge::GitLab, k)]),
                url: None,
                checks: Some(k),
                merged: false,
                tip: flyout::ChangeTip {
                    title: b.name.clone(),
                    state: flyout::checks_text(forge::Forge::GitLab, k).to_string(),
                    checks: Some(k),
                    since: (b.checks_at > 0).then_some(b.checks_at),
                    ..flyout::ChangeTip::default()
                },
            }),
        }
    }

    /// Codex is on and has limits to show.
    pub(super) fn codex_shown(&self) -> bool {
        self.prefs.codex && self.codex.limits.is_some()
    }

    /// Copilot's monthly limit, while Copilot and its limit are on.
    pub(super) fn copilot_shown(&self) -> Option<&copilot::Quota> {
        self.copilot_quota.as_ref().filter(|_| self.prefs.copilot && self.prefs.copilot_limit)
    }

    /// Copilot's limit for the widget: with Codex on, only when the taskbar shows everyone's.
    fn copilot_widget(&self) -> Option<widget::Monthly> {
        let q = self.copilot_shown()?;
        if self.prefs.codex && self.prefs.taskbar_shows != settings::Shown::Both {
            return None;
        }
        let t = now();
        let [countdown, _] = crate::alerts::countdowns([Some(q.limit), None], self.prefs.countdown_at, t);
        Some(widget::Monthly {
            used: Some(q.limit.used_at(t).round() as u8),
            countdown,
            note: i18n::f("{0} left", &[&copilot_count(q.remaining)]),
        })
    }

    /// Codex's limits for the widget, when it shows them.
    fn codex_widget(&self) -> Option<widget::Limits> {
        if !self.codex_shown() || self.prefs.taskbar_shows == settings::Shown::Claude {
            return None;
        }
        let l = self.codex.limits?;
        let t = now();
        let used = |l: Option<usage::Limit>| l.map(|l| l.used_at(t).round() as u8);
        let countdown = crate::alerts::countdowns([l.weekly, l.five_hour], self.prefs.countdown_at, t);
        Some(widget::Limits { weekly: used(l.weekly), five_hour: used(l.five_hour), countdown })
    }

    // ---------- views ----------

    pub(super) fn widget_model(&self) -> widget::Model {
        let t = now();
        let used = |l: Option<usage::Limit>| l.map(|l| l.used_at(t).round() as u8);
        let (u, _) = self.shown_usage();
        // Once per frame (up to 30 a second while the dot pulses), for all that uses it.
        let week = self.week_plan();
        let mut m = widget::Model {
            dark: self.dark,
            // Set per widget.
            hover: false,
            weekly: used(u.weekly),
            five_hour: used(u.five_hour),
            plan: self.plan.clone(),
            stale: self.stale(),
            sessions: self.session_counts(),
            attention: self.attention(),
            gpg_left: self.gpg_left(),
            // Decided by the widget from the options.
            bars: true,
            background: None,
            shine: if self.prefs.slim { None } else { self.plan_shine() },
            countdown: self.countdowns(),
            // Claude's limits: unless the taskbar shows only Codex's, or Claude Code isn't
            // used here and another provider's are shown instead.
            claude: !(self.codex_shown() && self.prefs.taskbar_shows == settings::Shown::Codex)
                && !(self.claude_absent && (self.codex_widget().is_some() || self.copilot_widget().is_some())),
            codex: self.codex_widget(),
            copilot: self.copilot_widget(),
            // The slim widget shows neither: left out, so they don't make it draw again.
            pinned: if self.prefs.slim { None } else { self.pinned_view() },
            monitor: if self.prefs.slim { None } else { self.monitor_view() },
            slim: None,
            turn: 0,
            column: false,
            side: false,
            day: None,
            day_turn: false,
            weekly_pace: week.as_ref().map(forecast::Plan::standing),
            day_over_pace: week.as_ref().is_some_and(forecast::Plan::today_over_pace),
            hush: self.hush(),
            update: self.new_update().is_some(),
        };
        // Limits take turns: today's limit with the 5-hour one (slim: all of
        // them). The clock picks the turn, so every widget shows the same.
        let secs = i64::from(self.prefs.turn_secs);
        let turn = if secs > 0 { (t / secs) as usize } else { 0 };
        m.turn = turn;
        if secs > 0 {
            m.day = week.as_ref().and_then(|p| p.today_day().share()).map(|s| s.round().clamp(0.0, 255.0) as u8);
        }
        if self.prefs.slim {
            // Within the limits there are, so one limit alone never changes.
            m.slim = Some(turn % widget::slim_turns(&m).max(1));
        } else {
            m.day_turn = m.day.is_some() && turn % 2 == 1;
        }
        m
    }

    /// The weekly limit split into days, when its reset is known.
    fn week_plan(&self) -> Option<forecast::Plan> {
        let (u, _) = self.shown_usage();
        let t = now();
        let w = u.weekly?;
        let reset = w.resets_at.filter(|r| *r > t)?;
        let split = (self.prefs.daily_budget, self.prefs.day_budgets);
        Some(forecast::plan_with(&self.history, w.used_at(t), reset, t, split, &timefmt::utc_offset))
    }

    fn flyout_model(&self) -> flyout::Model {
        let at = now_ms();
        let (u, five_hour_simulated) = self.shown_usage();
        flyout::Model {
            dark: self.dark,
            now: now(),
            weekly: u.weekly,
            five_hour: u.five_hour,
            fable: u.fable,
            claude: !self.claude_absent,
            plan: self.plan.clone(),
            five_hour_simulated,
            weekly_plan: self.week_plan(),
            week_bar: self.prefs.week_bar,
            updated_at: self.fetched_at,
            error: self.error.as_ref().map(ToString::to_string),
            tracking: self.tracking,
            hooks_tip: self.prefs.hooks_tip,
            sessions: self.session_rows(at),
            hidden: self.sessions.hidden_count(),
            refresh: self.refresh_state(),
            vscode_exe: self.vscode_exe.clone(),
            pulse: self.pulse(),
            shine: self.plan_shine(),
            codex: self.codex_view(),
            copilot: self.copilot_view(),
            mine: if self.prefs.forge && self.prefs.forge_flyout { self.forge.mine.clone() } else { Vec::new() },
            mailbox: self.prefs.mailbox.then(|| self.mailbox.clone()),
            extensions: self.extensions_shown().filter(|e| !e.flyout.is_empty()).cloned().collect(),
            gpg: if self.prefs.gpg_timer { self.gpg.view(now()) } else { None },
            hush: self.hush(),
            snoozed_until: self.snoozed_until,
            update: self.new_update().cloned(),
        }
    }

    /// Codex's limits in the flyout, when Codex is on and has used them.
    pub(super) fn codex_view(&self) -> Option<flyout::Codex> {
        self.codex.limits.filter(|_| self.prefs.codex).map(|l| flyout::Codex {
            plan: self.codex.plan.clone(),
            weekly: l.weekly,
            five_hour: l.five_hour,
            at: l.at,
        })
    }

    /// Copilot's monthly limit in the flyout, when it's on and known.
    pub(super) fn copilot_view(&self) -> Option<flyout::Copilot> {
        self.copilot_shown().map(|q| {
            let what = match q.kind {
                copilot::Kind::Premium => i18n::t("Premium requests"),
                copilot::Kind::Chat => i18n::t("Chat messages"),
            };
            let left = i18n::f("{0} of {1} left", &[&copilot_count(q.remaining), &copilot_count(q.entitlement)]);
            flyout::Copilot { plan: q.plan.clone(), label: format!("{what} · {left}"), limit: q.limit, at: q.at }
        })
    }

    /// Rows for the flyout: needs you, working, done (including finished
    /// sessions already seen, for an hour), then idle; newest first in each.
    pub(super) fn session_rows(&self, at: i64) -> Vec<flyout::SessionRow> {
        let group = |s: &Session| match s.status {
            Status::NeedsInput => (0, s.since_ms),
            Status::Working => (1, s.since_ms),
            _ if s.recently_done(at, DONE_STAYS_MS) || s.shell || !s.watchers(at).is_empty() => {
                (2, s.done_at.unwrap_or(s.since_ms))
            }
            _ => (3, s.since_ms),
        };
        let mut list: Vec<(u8, i64, flyout::SessionRow)> = self
            .sessions
            .iter()
            .filter(|s| self.listed(s))
            .map(|s| {
                let (g, t) = group(s);
                let mut row = session_row(s, at);
                row.change = self.change_line(&s.cwd, &row.title);
                row.pinned = self.pinned.as_deref() == Some(s.id.as_str());
                row.live = self.live_on();
                self.mark_mail(&mut row, &s.cwd);
                (g, t, row)
            })
            .collect();
        let codex = self.codex.sessions.iter().filter(|_| self.prefs.codex).map(|s| (s, "Codex"));
        let copilot = self.copilot.iter().filter(|_| self.prefs.copilot).map(|s| (s, "Copilot"));
        for (s, provider) in codex.chain(copilot) {
            let g = match s.status {
                Status::NeedsInput => 0,
                Status::Working => 1,
                Status::Done => 2,
                Status::Idle => 3,
            };
            let mut row = other_row(s, provider, at);
            row.change = self.change_line(&s.cwd, &row.title);
            self.mark_mail(&mut row, &s.cwd);
            list.push((g, s.since * 1000, row));
        }
        list.sort_by_key(|(g, t, _)| (*g, std::cmp::Reverse(*t)));
        list.into_iter().map(|(_, _, row)| row).collect()
    }

    /// Whether the mailbox is being looked for: until its reader answered, and
    /// a moment at least, so the arrow shows.
    pub(super) fn mailbox_searching(&self) -> bool {
        self.prefs.mailbox && self.mailbox_search.is_some_and(|(at, answered)| !answered || at.elapsed() < MIN_SPIN)
    }

    /// How the mailbox's folder stands, for the settings.
    fn mailbox_folder(&self) -> settings_window::MailboxFolder {
        use settings_window::MailboxFolder;
        if self.mailbox_searching() {
            let elapsed = self.mailbox_search.map_or(Duration::ZERO, |(at, _)| at.elapsed());
            let angle = if self.prefs.animations { ((elapsed.as_millis() * 360 / 1000) % 360) as u16 } else { 0 };
            return MailboxFolder::Searching(angle);
        }
        match &self.mailbox.root {
            Some(root) => {
                MailboxFolder::Found { path: root.display().to_string(), set: self.prefs.mailbox_dir.is_some() }
            }
            None => MailboxFolder::Missing(self.prefs.mailbox_dir.clone()),
        }
    }

    /// The mailbox's inboxes for the settings: what's unread and handled, and
    /// whether a session runs in the project folder of that name.
    fn inbox_rows(&self) -> Vec<settings_window::InboxRow> {
        let t = now();
        let folder = |cwd: &str| std::path::Path::new(cwd).file_name().map(|n| n.to_string_lossy().to_lowercase());
        let mut running: Vec<String> =
            self.sessions.iter().filter(|s| self.listed(s)).filter_map(|s| folder(&s.cwd)).collect();
        running.extend(self.other_sessions().filter_map(|(s, _)| folder(&s.cwd)));
        self.mailbox
            .inboxes
            .iter()
            .map(|b| settings_window::InboxRow {
                name: b.name.clone(),
                unread: b.unread_count,
                waiting: b.waiting_since().map(|at| timefmt::ago(t - at)),
                done: b.done,
                last_done: b.last_done.map(|at| timefmt::ago(t - at)),
                session: running.contains(&b.name.to_lowercase()),
            })
            .collect()
    }

    /// Puts "✉ 2" in front of a session row's details when the inbox of its
    /// project folder (`cwd`'s name) has unread mail.
    fn mark_mail(&self, row: &mut flyout::SessionRow, cwd: &str) {
        if !self.prefs.mailbox {
            return;
        }
        let project = std::path::Path::new(cwd).file_name().map(|n| n.to_string_lossy().into_owned());
        let unread = project.and_then(|p| self.mailbox.inbox(&p)).map_or(0, |i| i.unread_count);
        if unread > 0 {
            row.details = if row.details.is_empty() {
                format!("✉ {unread}")
            } else {
                format!("✉ {unread} · {}", row.details)
            };
        }
    }

    /// The GPG key's remaining time for the widget's bottom line.
    fn gpg_left(&self) -> Option<widget::GpgLeft> {
        if !self.prefs.gpg_timer {
            return None;
        }
        let view = self.gpg.view(now())?;
        let left = view.left.filter(|_| view.unlocked)?;
        Some(widget::GpgLeft {
            fraction: (left * 100 / view.total.max(1)).clamp(0, 100) as u8,
            ending: left <= GPG_ENDING_SECS,
        })
    }

    /// The usage to show: as reported, plus a simulated 5-hour limit on plans
    /// without one when that's switched on. Also says whether it's simulated.
    pub(super) fn shown_usage(&self) -> (Usage, bool) {
        let mut u = self.usage.unwrap_or_default();
        if !self.prefs.fable {
            u.fable = None;
        }
        let simulate = self.prefs.simulate_five_hour && u.five_hour.is_none() && self.usage.is_some();
        if simulate {
            let t = now();
            let weekly = u.weekly.map(|w| (w.used_at(t), w.resets_at));
            let window = weekly.and_then(|(used, reset)| forecast::five_hour_window(&self.history, used, reset, t));
            u.five_hour = Some(match window {
                Some(w) => usage::Limit {
                    used: (w.used / forecast::FIVE_HOUR_SHARE * 100.0).min(100.0),
                    resets_at: Some(w.ends),
                },
                None => usage::Limit { used: 0.0, resets_at: None },
            });
        }
        (u, simulate)
    }

    /// The live view's session, as it is now; none once it ended.
    pub(super) fn live_model(&self) -> Option<live_window::Model> {
        self.live.session().and_then(|id| self.live_model_of(id))
    }

    /// The live view of session `id`: its name, project and state as the flyout shows
    /// them, and what it waits for.
    pub(super) fn live_model_of(&self, id: &str) -> Option<live_window::Model> {
        let s = self.sessions.get(id)?;
        let row = session_row(s, now_ms());
        let (asks, choices) = self.live_choices(id);
        Some(live_window::Model {
            dark: self.apps_dark,
            id: s.id.clone(),
            title: row.title,
            project: row.workspace,
            status: row.status,
            status_text: row.status_text,
            notice: s.waiting_for().map(str::to_string),
            asks,
            choices,
        })
    }

    pub(super) fn stats_model(&self) -> stats_window::Model {
        let at = now_ms();
        let sessions = self
            .session_rows(at)
            .into_iter()
            .filter(|r| r.other != Some("Codex"))
            .map(|r| stats_window::Entry { id: r.id, title: r.title, workspace: r.workspace, status: r.status })
            .collect();
        stats_window::Model {
            dark: self.apps_dark,
            // To the minute: the window shows times in minutes, and a model
            // that changes every second would repaint it every second.
            now: now() - now().rem_euclid(60),
            sessions,
            history: self.history.clone(),
            weekly_reset: self.usage.and_then(|u| u.weekly).and_then(|w| w.resets_at),
            limit_weeks: forecast::all_limit_weeks(
                &self.limit_weeks,
                self.week_plan().as_ref().map(forecast::LimitWeek::of),
                &self.history,
                now(),
                (self.prefs.daily_budget, self.prefs.day_budgets),
                &timefmt::utc_offset,
            ),
            live: self.live_on(),
        }
    }

    /// Computes the statistics for page `key` in the background, at low
    /// priority so reading transcripts doesn't slow anything else down.
    /// Has the page `key` counted, on the statistics' worker: a newer click
    /// replaces one still waiting.
    pub(super) fn compute_stats(&self, key: stats_window::Page) {
        let job = StatsJob {
            saved_weeks: if key == stats_window::Page::Weeks { self.weeks.clone() } else { Vec::new() },
            key,
            config_dir: self.config_dir.clone(),
            wsl: self.prefs.wsl && !crate::demo::active(),
            progress: self.stats.progress.clone(),
        };
        let _ = self.stats_jobs.send(job);
    }

    pub(super) fn settings_model(&self) -> settings_window::Model {
        settings_window::Model {
            dark: self.apps_dark,
            prefs: self.prefs.clone(),
            interval: self.interval,
            bars: self.widget_options.bars,
            solid: self.widget_options.solid,
            place: self.widget_options.place,
            widgets_button: self.widgets.widgets_button(),
            fit: self.widgets.fit(),
            exe_dir: if crate::demo::active() {
                DEMO_EXE_DIR.to_string()
            } else {
                let exe = std::env::current_exe().ok();
                exe.as_deref().and_then(std::path::Path::parent).map(|d| d.display().to_string()).unwrap_or_default()
            },
            taskbars: self.widget_options.taskbars,
            chosen: self.widget_options.chosen.clone(),
            displays: self
                .widgets
                .displays()
                .iter()
                .map(|d| (d.id.clone(), d.name.clone(), d.detail.clone()))
                .collect(),
            more_monitors: crate::taskbars::monitor_count() > self.widgets.displays().len(),
            fable_found: self.usage.is_some_and(|u| u.fable.is_some()),
            claude_found: !self.claude_absent,
            codex_found: self.providers_found.is_some_and(|a| a.codex),
            copilot_found: self.providers_found.is_some_and(|a| a.copilot),
            agents: self.providers_found,
            copilot_error: self.copilot_error.clone(),
            forge_tools: self.forge.tools.clone(),
            gpg_check: self.gpg_check,
            tracking: self.tracking,
            elevated: win::elevated(),
            autostart: self.autostart,
            push_status: self.push_status.clone(),
            update: self.shown_update().cloned(),
            update_new: self.new_update().is_some(),
            update_status: self.update_status(),
            mailbox_folder: self.mailbox_folder(),
            mailbox_note: self.mailbox_note.clone(),
            forge_note: self.forge_note.as_ref().map(|(host, status, ..)| (host.clone(), status.clone())),
            mailbox_inboxes: self.inbox_rows(),
            extensions: self.extensions.clone(),
            // Without a snooze that's over: the window shows the change at the next tick.
            snoozed_until: self.snoozed_until.filter(|u| *u > now()),
            week_plan: self.week_plan(),
            mqtt_line: self.mqtt_line(),
            mqtt_password_set: settings::mqtt_password_set(),
            web: self.web_view(),
        }
    }

    /// Whether a session appears (flyout, widget, bubbles): not hidden by the
    /// user, and not archived in the extension unless it needs the user. Work
    /// an archived session does on its own (another session's message, a
    /// background task) doesn't bring it back.
    pub(super) fn listed(&self, s: &Session) -> bool {
        let archived = self.prefs.hide_archived && s.archived && s.status != Status::NeedsInput;
        !(self.sessions.is_hidden(&s.id) || archived)
    }

    pub(super) fn show_flyout(&mut self, activate: bool) {
        let Some((anchor, dpi)) = self.widgets.anchor() else { return };
        self.flyout.show(self.flyout_model(), anchor, dpi, activate);
        // The plan's shine starts with the flyout, not a tick later.
        self.update_animation();
    }
}

/// A session's state and a detail, e.g. "Done · 3m" or "Working · 2 agents".
fn status_line(status: Status, detail: &str) -> String {
    match status {
        Status::Working => i18n::f("Working · {0}", &[&detail]),
        Status::NeedsInput => i18n::f("Needs you · {0}", &[&detail]),
        Status::Done => i18n::f("Done · {0}", &[&detail]),
        Status::Idle => detail.to_string(),
    }
}

/// How many requests: whole, or with one decimal when there's a fraction.
/// How an extension's row shows in the tooltip: its colour, and a bar for progress.
fn extension_look(row: &extensions::Row) -> tip::Look {
    use extensions::State;
    let ink = match row.state {
        State::Plain => tip::Ink::Plain,
        State::Ok => tip::Ink::Good,
        State::Warn => tip::Ink::Warn,
        State::Bad => tip::Ink::Bad,
    };
    let bar = match row.value {
        extensions::Value::Progress { fraction, .. } => Some(fraction as f32),
        _ => None,
    };
    tip::Look { ink, bar }
}

fn copilot_count(n: f64) -> String {
    if (n - n.round()).abs() < 0.05 { format!("{n:.0}") } else { format!("{n:.1}") }
}

/// A session of another provider (`provider`: Codex, Copilot) in the flyout.
fn other_row(s: &codex::Session, provider: &'static str, at_ms: i64) -> flyout::SessionRow {
    let status_text = status_line(s.status, &timefmt::ago(at_ms / 1000 - s.since));
    let mut details = Vec::new();
    if let Some(model) = &s.model {
        details.push(model.clone());
    }
    if s.context_tokens > 0 {
        details.push(format!("{} ctx", transcripts::tokens(s.context_tokens)));
    }
    flyout::SessionRow {
        id: s.id.clone(),
        workspace: s.project().to_string(),
        title: if s.title.is_empty() { s.cwd.clone() } else { s.title.clone() },
        status: s.status,
        seen: false,
        status_text,
        details: details.join(" · "),
        vscode: false,
        archived: false,
        other: Some(provider),
        change: None,
        pinned: false,
        cache_left: None,
        urgent: false,
        watching: None,
        agents: 0,
        context: None,
        live: false,
        since: s.since * 1000,
    }
}

fn session_row(s: &Session, at_ms: i64) -> flyout::SessionRow {
    // Background work still running, shown with an eye: done with the turn,
    // but not finished.
    let watchers = s.watchers(at_ms);
    let mut labels: Vec<String> = watchers.iter().map(|w| watch_label(w)).collect();
    // A command in the background the transcript doesn't show (a subagent's): Claude Code's
    // list says one runs. A monitor is one too (its command runs in a shell).
    use transcripts::WatchKind::{Command, Monitor};
    if s.shell && !watchers.iter().any(|w| matches!(w.kind, Command | Monitor)) {
        labels.push(i18n::t("shell").into());
    }
    let watching = (s.status != Status::Working && !labels.is_empty()).then(|| labels.join(" · "));
    let agents = s.running_agents(at_ms);
    // A finished session that was already seen still shows as done for a while,
    // and as long as something it started runs in the background.
    let seen_done =
        s.status == Status::Idle && (s.recently_done(at_ms, DONE_STAYS_MS) || watching.is_some() || agents > 0);
    let status = if seen_done { Status::Done } else { s.status };
    let since = if status == Status::Done { s.done_at.unwrap_or(s.since_ms) } else { s.since_ms };
    let status_text = status_line(status, &timefmt::ago((at_ms - since) / 1000));
    let mut details = Vec::new();
    if let Some(model) = &s.stats.model {
        details.push(transcripts::model_name(model));
    }
    if s.stats.context_tokens > 0 {
        details.push(format!("{} ctx", transcripts::tokens(s.stats.context_tokens)));
    }
    if s.stats.output_tokens > 0 {
        details.push(format!("{} out", transcripts::tokens(s.stats.output_tokens)));
    }
    let mut workspace = s.display_name();
    if let Some(d) = &s.distro {
        workspace.push_str(&format!(" · WSL {d}"));
    }
    flyout::SessionRow {
        id: s.id.clone(),
        workspace,
        title: s.description().map_or_else(|| s.cwd.clone(), str::to_string),
        status,
        seen: seen_done,
        status_text,
        details: details.join(" · "),
        vscode: s.in_vscode(),
        archived: s.archived,
        other: None,
        change: None,
        pinned: false,
        cache_left: s.stats.cache_expires_at.map(|e| e - at_ms / 1000),
        urgent: s.status == Status::NeedsInput && at_ms - s.since_ms >= URGENT_AFTER_MS,
        watching,
        agents,
        context: s.stats.model.as_deref().and_then(|m| transcripts::context_fill(m, s.stats.context_tokens)),
        live: false,
        since,
    }
}

/// What a watcher is waiting for, for the flyout.
fn watch_label(w: &transcripts::Watcher) -> String {
    use transcripts::WatchKind;
    match (w.kind, w.label.is_empty()) {
        (WatchKind::Wakeup, _) => match w.until {
            Some(at) => i18n::f("wakes up {0}", &[&timefmt::local_time(at, false)]),
            None => i18n::t("wake-up").into(),
        },
        (_, false) => w.label.clone(),
        (WatchKind::Command, true) => i18n::t("command").into(),
        (WatchKind::Monitor, true) => i18n::t("monitor").into(),
        (WatchKind::Agent, true) => i18n::t("agent").into(),
    }
}

/// Whether one title already says the other (ignoring case, spaces and
/// punctuation): then the pill doesn't repeat the session's title.
fn same_topic(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
}
/// How many characters of a merge or pull request's title its pill shows.
const PILL_TITLE: usize = 24;

/// A title cut to about `max` characters, at a word if one ends late enough,
/// with "…" when cut. None for an empty title.
fn short_title(title: &str, max: usize) -> Option<String> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    if title.chars().count() <= max {
        return Some(title.to_string());
    }
    let cut: String = title.chars().take(max - 1).collect();
    // Keep whole words when that loses little.
    let cut = match cut.rsplit_once(' ') {
        Some((words, _)) if words.chars().count() >= max * 2 / 3 => words,
        _ => cut.as_str(),
    };
    Some(format!("{}…", cut.trim_end()))
}

/// A page of the statistics window to count, with what counting it needs.
pub(super) struct StatsJob {
    key: stats_window::Page,
    config_dir: PathBuf,
    wsl: bool,
    progress: std::sync::Arc<crate::stats::Progress>,
    saved_weeks: Vec<crate::alerts::Week>,
}

/// The statistics' worker: counts one page at a time (each reads the transcripts,
/// all of them for "All time"), only the newest of the pages asked for meanwhile:
/// clicking through periods doesn't start a count per click.
pub(super) fn spawn_stats(ctl: SendHwnd) -> Sender<StatsJob> {
    let (tx, rx) = std::sync::mpsc::channel::<StatsJob>();
    std::thread::spawn(move || {
        crate::win::background_thread();
        while let Ok(mut job) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                job = newer;
            }
            let key = job.key.clone();
            let data = count_stats(job);
            post_boxed(ctl, POSTED_STATS, (key, data));
        }
    });
    tx
}

/// Counts what the statistics window shows on `job`'s page.
fn count_stats(job: StatsJob) -> stats_window::Data {
    use crate::stats;
    use stats_window::{Data, Listing, Page};
    let StatsJob { key, config_dir, wsl, progress, saved_weeks } = job;
    stats::report_to(progress);
    let roots = stats_roots(config_dir, wsl);
    let t = now();
    let offset = timefmt::offsets();
    let range = |p: stats::Period| (p.start(stats::day_start_at(t, &offset), &offset), t + 1);
    let span = |p: stats::Period| match p {
        stats::Period::Today => i18n::t("Today").to_string(),
        stats::Period::All => i18n::t("All time").to_string(),
        p => i18n::f("Last {0}", &[&i18n::t(p.label())]),
    };
    let archived = || crate::vscode_state::archived_sessions().unwrap_or_default();
    match &key {
        Page::Overview(p) => {
            let (from, to) = range(*p);
            let archived = archived();
            let mut o = stats::overview(&roots, from, to, &offset, &archived);
            // For comparison: as long a time before (all time has nothing before).
            if let Some((from, to)) = stats::previous_range(*p, from, to, &offset) {
                o.previous = Some(stats::overview(&roots, from, to, &offset, &archived).summary);
            }
            Data::Overview(Box::new(o))
        }
        Page::Session(id) => stats::session(&roots, id).map_or(Data::Missing, |d| Data::Session(Box::new(d))),
        Page::Calls { session: Some(id), .. } => stats::session(&roots, id).map_or(Data::Missing, |d| {
            let mut items: Vec<stats::CallRow> =
                d.stats.calls.iter().map(|c| stats::CallRow { call: c.clone(), session: None }).collect();
            items.reverse();
            Data::Calls(Box::new(Listing { title: d.stats.display_title(), items }))
        }),
        Page::Calls { session: None, period, .. } => {
            let (from, to) = range(*period);
            Data::Calls(Box::new(Listing { title: span(*period), items: stats::calls(&roots, from, to) }))
        }
        Page::Files { session: Some(id), .. } => stats::session(&roots, id).map_or(Data::Missing, |d| {
            let items = stats::session_files(&d.stats, d.distro.as_ref());
            Data::Files(Box::new(Listing { title: d.stats.display_title(), items }))
        }),
        Page::Files { session: None, period } => {
            let (from, to) = range(*period);
            Data::Files(Box::new(Listing { title: span(*period), items: stats::files(&roots, from, to) }))
        }
        Page::Sessions { .. } => Data::Sessions(stats::sessions(&roots, &archived())),
        Page::Projects => Data::Projects(stats::projects(&stats::sessions(&roots, &archived()))),
        Page::Project { name, period } => {
            let (from, to) = range(*period);
            let archived = archived();
            let mut o = stats::overview_of(&roots, from, to, &offset, &archived, Some(name));
            if let Some((from, to)) = stats::previous_range(*period, from, to, &offset) {
                o.previous = Some(stats::overview_of(&roots, from, to, &offset, &archived, Some(name)).summary);
            }
            Data::Overview(Box::new(o))
        }
        Page::Storage => Data::Storage(stats::storage(&roots)),
        Page::Weeks => Data::Weeks(crate::alerts::all_weeks(&saved_weeks, stats::weeks(&roots, &offset))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session idle at its prompt while a command runs in the background that its transcript
    /// doesn't show (a subagent's): the row says a shell runs, and the session counts as done.
    #[test]
    fn shows_a_shell_the_list_says_runs() {
        use crate::sessions::{Listed, ListedState, Sessions};
        let listed = |shell| Listed {
            id: "s1".into(),
            pid: 1,
            started: None,
            cwd: "C:\\code\\game".into(),
            name: None,
            state: ListedState::Idle,
            shell,
            state_at_ms: 1_000,
            entrypoint: None,
            distro: None,
            started_ms: None,
        };
        let mut list = Sessions::default();
        list.sync(&[listed(true)], 2_000);
        let row = session_row(list.get("s1").unwrap(), 2_000);
        assert_eq!((row.watching.as_deref(), row.status), (Some("shell"), Status::Done));
        list.sync(&[listed(false)], 3_000);
        let row = session_row(list.get("s1").unwrap(), 3_000);
        assert_eq!((row.watching, row.status), (None, Status::Idle));
    }

    #[test]
    fn leaves_out_titles_the_row_already_says() {
        assert!(same_topic("Fix the flaky login test", "Fix the flaky login test"));
        assert!(same_topic("fix: flaky login", "Fix flaky login (CI)"));
        assert!(!same_topic("Move CI to GitHub Actions", "Release notes for 2.4"));
        assert!(!same_topic("", "anything"));
    }

    #[test]
    fn shortens_titles_for_pills() {
        assert_eq!(short_title("", 24), None);
        assert_eq!(short_title("  Fix login  ", 24).as_deref(), Some("Fix login"));
        assert_eq!(short_title("Fix the flaky login test", 24).as_deref(), Some("Fix the flaky login test"));
        // Cut at a word when it ends late enough, else mid-word.
        assert_eq!(short_title("Move CI to GitHub Actions and more", 24).as_deref(), Some("Move CI to GitHub…"));
        // Cut words aren't words: the spell check skips these lines.
        // cspell:disable-next-line
        assert_eq!(short_title("Supercalifragilisticexpialidocious", 24).as_deref(), Some("Supercalifragilisticexp…"));
        // cspell:disable-next-line
        assert_eq!(short_title("Ünïcödé títlé wïth áccents everywhere", 12).as_deref(), Some("Ünïcödé tít…"));
    }
}
