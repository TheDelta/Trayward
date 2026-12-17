//! Notifications: bubbles, sounds, limit warnings, the week summary, away mode's pushes and MQTT.

use super::{
    App, BUBBLE_MS, POSTED_PUSH, POSTED_UPDATE, POSTED_WEEK, SOUND_GAP, STARTUP_QUIET, T_BUBBLE, UPDATE_EVERY_SECS,
    VERSION, now, stats_roots,
};
use crate::sessions::{Session, Status};
use crate::settings::Away;
use crate::win::{self, SendHwnd, now_ms, post_boxed};
use crate::{bubble, codex, flyout, forge, i18n, settings, settings_window, sound, timefmt, usage};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

impl App {
    // ---------- announcements ----------

    pub(super) fn statuses(&self) -> HashMap<String, Status> {
        self.sessions.iter().map(|s| (s.id.clone(), s.status)).collect()
    }

    /// Plays a sound and shows a bubble for sessions that just started to
    /// need the user or just finished. Sessions seen for the first time
    /// (e.g. at start-up) are not announced.
    pub(super) fn announce(&mut self, before: &HashMap<String, Status>) {
        if self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        let changed = news(self.sessions.iter().filter(|s| self.listed(s)).filter_map(|s| {
            // Given back after a tool event of parallel work: announced already.
            let restored = s.restored && s.status == Status::NeedsInput;
            before.get(&s.id).filter(|_| !restored).map(|prev| (s, *prev, s.status))
        }));
        let models: Vec<bubble::Model> = changed
            .into_iter()
            .map(|(s, status)| {
                let name = s.display_name();
                let headline = match status {
                    Status::NeedsInput => i18n::f("{0} needs you", &[&name]),
                    _ => i18n::f("{0} is done", &[&name]),
                };
                bubble::Model {
                    dark: self.dark,
                    session_id: s.id.clone(),
                    status,
                    urgent: false,
                    headline,
                    detail: s.description().unwrap_or_default().to_string(),
                    badge: None,
                }
            })
            .collect();
        let needs = models.iter().any(|m| m.status == Status::NeedsInput);
        let done = models.iter().any(|m| m.status == Status::Done);
        // Each change goes to the phone and to MQTT; the bubble shows the most urgent.
        for m in &models {
            self.push_away(&m.headline, Away::of(m.status), Some(&m.session_id));
            let kind = if m.status == Status::NeedsInput { "needs_you" } else { "done" };
            let name = self.sessions.get(&m.session_id).map(crate::sessions::Session::display_name);
            self.mqtt_event(kind, name, &m.headline);
        }
        let bubble = models.into_iter().next();
        if needs {
            self.play(sound::Kind::NeedsYou);
        }
        if done && !needs {
            self.play(sound::Kind::Done);
        }
        // Presenting, full screen or Do not disturb: the widget's dots still say it.
        if let Some(model) = bubble.filter(|_| self.prefs.bubbles && !self.flyout.visible() && !self.quiet()) {
            self.show_bubble(model);
        }
    }

    /// Away mode: while nobody has touched mouse or keyboard for the chosen
    /// time, a session that needs the user goes to the phone too, and one that's
    /// done or whose cache runs out when the settings say so. Snoozing stops it;
    /// presenting and Do not disturb don't (that's this PC). `session`: a Claude
    /// Code session's id, whose last reply goes along when the settings say so.
    fn push_away(&mut self, text: &str, event: Away, session: Option<&str>) {
        let p = &self.prefs;
        let wanted = match event {
            Away::NeedsYou => true,
            Away::Done => p.away_done,
            Away::Cache => p.away_cache,
        };
        if !p.away || !wanted || self.snoozed_until.is_some_and(|u| u > now()) {
            return;
        }
        let Some(config) = p.push.clone() else { return };
        if win::idle_secs() < u64::from(p.away_minutes) * 60 {
            return;
        }
        let line = event.text(text);
        let priority = p.push_priority(event);
        // The reply is read from the transcript, which may lag behind a hook's event:
        // the push waits until the transcript has been read past it (see `send_away`).
        match session.filter(|_| p.away_reply && p.transcripts && event.with_reply()) {
            None => self.send_push(config, line, None, priority, false),
            Some(id) => {
                let after_ms = self.read_at.unwrap_or_else(now_ms);
                self.away_pending.push(AwayPush { config, line, priority, session: id.to_string(), after_ms });
                if self.read_at.is_none() {
                    self.request_snapshot(false);
                }
            }
        }
    }

    /// Sends the pushes waiting for their reply: those whose transcript a pass that
    /// started reading at `read_ms` has read, and any that waited too long already
    /// (they take the reply as it was read by then).
    pub(super) fn send_away(&mut self, read_ms: Option<i64>) {
        if self.away_pending.is_empty() {
            return;
        }
        let late = now_ms() - AWAY_WAIT_MS;
        let (due, waiting): (Vec<AwayPush>, Vec<AwayPush>) = std::mem::take(&mut self.away_pending)
            .into_iter()
            .partition(|a| read_ms.is_some_and(|r| a.after_ms <= r) || a.after_ms <= late);
        self.away_pending = waiting;
        for a in due {
            let reply = self.sessions.get(&a.session).and_then(|s| s.stats.last_reply.clone());
            self.send_push(a.config, a.line, reply, a.priority, false);
        }
    }

    /// The update check: once a day (unless switched off), or now when asked,
    /// on a background thread; the answer comes back as `Update`. The demo
    /// never asks.
    pub(super) fn check_update(&mut self, now_asked: bool) {
        if self.update_checking || crate::demo::active() {
            return;
        }
        if !now_asked {
            let due = timefmt::due(self.update_checked, UPDATE_EVERY_SECS, now());
            if !self.prefs.update_check || !due || self.started.elapsed() < STARTUP_QUIET {
                return;
            }
        }
        self.update_checking = true;
        self.refresh_views();
        let ctl = SendHwnd::new(self.ctl);
        std::thread::spawn(move || {
            win::background_thread();
            post_boxed(ctl, POSTED_UPDATE, crate::update::check(VERSION));
        });
    }

    /// A bubble, once per version, when a newer release is out; it waits while it's quiet,
    /// and for the start to settle (a release kept from before is there from the start).
    pub(super) fn announce_update(&mut self) {
        if self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        let Some(u) = self.new_update() else { return };
        if self.update_announced.as_deref() == Some(u.version.as_str())
            || !self.prefs.bubbles
            || self.quiet()
            || self.bubble.visible()
            || self.flyout.visible()
        {
            return;
        }
        let model = bubble::Model {
            dark: self.dark,
            session_id: format!("url:{}", u.url),
            status: Status::Done,
            urgent: false,
            headline: i18n::f("Trayward {0} is out", &[&u.version]),
            detail: i18n::t("Click for what's new and the download").into(),
            badge: None,
        };
        self.update_announced = Some(u.version.clone());
        self.save();
        self.show_bubble(model);
    }

    /// A token's note goes after a while: a note that isn't under way after 15 s, one
    /// under way after 5 minutes (in case the hosts' answer never comes: a slow host
    /// takes up to 45 s per question).
    pub(super) fn forget_forge_note(&mut self) {
        let Some((_, status, at, _)) = &self.forge_note else { return };
        let busy = status.tone == settings_window::Tone::Busy;
        if at.elapsed() >= Duration::from_secs(if busy { 300 } else { 15 }) {
            self.forge_note = None;
            self.refresh_views();
        }
    }

    /// Sends a push on a background thread, with the service's `priority` for its kind;
    /// the result comes back as `Pushed`. The reply only goes into the request: it's
    /// never logged or shown.
    pub(super) fn send_push(
        &self,
        config: crate::push::Config,
        text: String,
        reply: Option<String>,
        priority: Option<u8>,
        test: bool,
    ) {
        let ctl = SendHwnd::new(self.ctl);
        std::thread::spawn(move || {
            win::background_thread();
            let r = crate::push::send(&config, &text, reply.as_deref(), priority);
            post_boxed(ctl, POSTED_PUSH, (test, r));
        });
    }

    pub(super) fn set_push_status(&mut self, s: Option<settings_window::Status>) {
        if self.push_status != s {
            self.push_status = s;
            if self.settings.visible() {
                let model = self.settings_model();
                self.settings.set_model(model);
            }
        }
    }

    /// What the user held back: notifications snoozed, or sounds muted.
    pub(super) fn hush(&self) -> settings::Hush {
        if self.snoozed_until.is_some_and(|u| u > now()) {
            settings::Hush::Snoozed
        } else if self.prefs.muted {
            settings::Hush::Muted
        } else {
            settings::Hush::None
        }
    }

    /// Sounds and bubbles wait: Windows says the user is busy (presenting, Do
    /// not disturb), or the user snoozed them.
    fn quiet(&self) -> bool {
        self.snoozed_until.is_some_and(|u| u > now()) || sound::quiet()
    }

    /// A sound and a bubble when a session of another provider (`name`: Codex,
    /// Copilot) starts needing the user or finishes.
    pub(super) fn announce_other(&mut self, name: &str, before: &[codex::Session], next: &[codex::Session]) {
        if self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        let before = |id: &str| before.iter().find(|s| s.id == id).map(|s| s.status);
        let changed = news(next.iter().filter_map(|s| before(&s.id).map(|prev| (s, prev, s.status))));
        let mut bubble = None;
        // Each change goes to the phone and to MQTT; the bubble shows the most urgent.
        for (s, status) in changed {
            let headline = match status {
                Status::NeedsInput => i18n::f("{0} in {1} needs you", &[&name, &s.project()]),
                _ => i18n::f("{0} in {1} is done", &[&name, &s.project()]),
            };
            // Codex's and Copilot's readers don't keep what their agent wrote: no reply.
            self.push_away(&headline, Away::of(status), None);
            let kind = if status == Status::NeedsInput { "needs_you" } else { "done" };
            self.mqtt_event(kind, Some(format!("{name} · {}", s.project())), &headline);
            bubble.get_or_insert(bubble::Model {
                dark: self.dark,
                session_id: s.id.clone(),
                status,
                urgent: false,
                headline,
                detail: s.title.clone(),
                badge: None,
            });
        }
        let Some(model) = bubble else { return };
        self.play(if model.status == Status::NeedsInput { sound::Kind::NeedsYou } else { sound::Kind::Done });
        if self.prefs.bubbles && !self.flyout.visible() && !self.quiet() {
            self.show_bubble(model);
        }
    }

    fn play(&mut self, kind: sound::Kind) {
        if self.prefs.muted || self.snoozed_until.is_some_and(|u| u > now()) {
            return;
        }
        if self.last_sound.get(&kind).is_some_and(|t| t.elapsed() < SOUND_GAP) {
            return;
        }
        self.last_sound.insert(kind, Instant::now());
        let (from, choice) = self.prefs.sound(kind);
        sound::play(from, &choice, self.prefs.volume, false);
    }

    /// A bubble when a limit gets close, once per limit window: the weekly
    /// limit at the chosen level and 95 %, the 5-hour limit at its level, and
    /// a pace that would use up the weekly limit before it resets (Settings →
    /// Limits). While it's quiet (presenting, Do not disturb) it waits.
    pub(super) fn warn_limits(&mut self) {
        // Right after start, wait for the next reading rather than lose the warning.
        if self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        let Some(u) = self.usage else { return };
        let t = now();
        // Windows that have reset are forgotten.
        self.warned.retain(|(_, reset)| *reset > t - 3600);
        let levels = crate::alerts::Levels {
            weekly: self.prefs.warn_weekly,
            five_hour: self.prefs.warn_five_hour,
            pace: self.prefs.warn_pace,
        };
        let due = crate::alerts::warnings(&u, levels, &self.history, t);
        // Shown later rather than lost.
        if due.is_empty() || self.quiet() {
            return;
        }
        let Some(w) = crate::alerts::take_fresh(due, &mut self.warned) else { return };
        self.mqtt_event("limit_warning", None, &w.headline);
        if self.prefs.bubbles {
            self.show_bubble(bubble::Model {
                dark: self.dark,
                session_id: String::new(),
                status: Status::NeedsInput,
                urgent: true,
                headline: w.headline,
                detail: w.detail,
                badge: None,
            });
        }
    }

    /// A bubble when Copilot's monthly limit reaches the weekly limit's
    /// warning level (Settings → Limits), and again at 95 %; once per month each.
    pub(super) fn warn_copilot(&mut self) {
        if self.started.elapsed() < STARTUP_QUIET || self.quiet() {
            return;
        }
        let Some((limit, reset)) = self.copilot_shown().and_then(|q| Some((q.limit, q.limit.resets_at?))) else {
            return;
        };
        let (t, level) = (now(), self.prefs.warn_weekly);
        let used = limit.used_at(t);
        let steps: &[u8] = match level {
            0 => &[],
            l if l < 95 => &[95, l],
            _ => &[95],
        };
        let due: Vec<crate::alerts::Warning> = steps
            .iter()
            .filter(|th| used >= f64::from(**th))
            .map(|th| crate::alerts::Warning {
                key: format!("copilot{th}"),
                reset,
                headline: i18n::f("Copilot's monthly limit at {0} %", &[&format!("{used:.0}")]),
                detail: i18n::f("Resets {0}", &[&timefmt::local_time(reset, true)]),
            })
            .collect();
        let Some(w) = crate::alerts::take_fresh(due, &mut self.warned) else { return };
        // Remembered across restarts, like the other warnings.
        self.save();
        self.mqtt_event("limit_warning", None, &w.headline);
        if self.prefs.bubbles {
            self.show_bubble(bubble::Model {
                dark: self.dark,
                session_id: String::new(),
                status: Status::NeedsInput,
                urgent: true,
                headline: w.headline,
                detail: w.detail,
                badge: None,
            });
        }
    }

    /// A bubble when a limit that was nearly used up resets (Settings → Limits),
    /// once per window; then fresh numbers.
    pub(super) fn announce_resets(&mut self) {
        if self.announce_freed() {
            self.start_fetch();
        }
    }

    /// The bubble of `announce_resets`, from the numbers shown now; whether it came.
    pub(super) fn announce_freed(&mut self) -> bool {
        let Some(u) = self.usage else { return false };
        if !self.prefs.notify_free || self.started.elapsed() < STARTUP_QUIET {
            return false;
        }
        let free = crate::alerts::freed(&u, &self.warned, now());
        if free.is_empty() || self.quiet() {
            return false;
        }
        for f in &free {
            self.warned.push((f.key.to_string(), f.reset));
        }
        self.mqtt_event("free_again", None, crate::alerts::freed_headline(&free));
        self.play(sound::Kind::Done);
        if self.prefs.bubbles {
            self.show_bubble(bubble::Model {
                dark: self.dark,
                session_id: String::new(),
                status: Status::Done,
                urgent: false,
                headline: crate::alerts::freed_headline(&free).to_string(),
                detail: i18n::t("Back to work, Claude is ready.").into(),
                badge: None,
            });
        }
        self.save();
        true
    }

    /// The weekly summary that was counted has been shown (or had nothing to say):
    /// saved as done, so it doesn't come again.
    pub(super) fn week_done(&mut self) {
        if let Some(monday) = self.week_pending.take() {
            self.summary_week = Some(monday);
            self.save();
        }
    }

    pub(super) fn show_bubble(&mut self, model: bubble::Model) {
        self.hide_tip();
        let Some((anchor, dpi)) = self.widgets.anchor_in_front() else { return };
        self.bubble.show(model, anchor, dpi);
        // SAFETY: our own window and timer id.
        unsafe { SetTimer(Some(self.ctl), T_BUBBLE, BUBBLE_MS, None) };
    }

    pub(super) fn hide_bubble(&mut self) {
        self.bubble.hide();
        // SAFETY: our own window and timer id.
        let _ = unsafe { KillTimer(Some(self.ctl), T_BUBBLE) };
    }

    /// Hands the MQTT thread the broker to use: the one in the settings while
    /// MQTT is on (never in the demo), else none.
    pub(super) fn configure_mqtt(&mut self) {
        let broker = (self.prefs.mqtt && !crate::demo::active())
            .then(|| self.prefs.mqtt_broker.as_deref().and_then(|b| crate::mqtt::parse(b).ok()))
            .flatten()
            .map(|b| crate::mqtt::Broker { password: settings::mqtt_password(), ..b });
        if broker != self.mqtt_broker {
            self.mqtt_status = None;
            self.mqtt_sent.clear();
            self.mqtt_broker = broker.clone();
            let _ = self.mqtt.send(crate::mqtt::Command::Config(broker));
            self.publish_mqtt_state();
        }
    }

    /// The state for MQTT: limits, plan and sessions (names and states only).
    fn mqtt_state(&self) -> serde_json::Value {
        let t = now();
        let (u, _) = self.shown_usage();
        let used = |l: Option<usage::Limit>| l.map(|l| l.used_at(t).round());
        let resets = |l: Option<usage::Limit>| l.and_then(|l| l.resets_at).map(timefmt::rfc3339);
        let state = |s: Status| match s {
            Status::NeedsInput => "needs_you",
            Status::Working => "working",
            Status::Done => "done",
            Status::Idle => "idle",
        };
        let listed: Vec<&Session> = self.sessions.iter().filter(|s| self.listed(s)).collect();
        // As the widget's dots count them.
        let [needs_you, done, working] = self.session_counts();
        // Sessions waiting for the user whose prompt cache runs out soon (as the warning bubble).
        let at = now_ms();
        let caches: Vec<serde_json::Value> = listed
            .iter()
            .filter(|s| (s.status == Status::NeedsInput || self.finished(s, at)) && self.cache_expiring(s))
            .filter_map(|s| s.stats.cache_expires_at.map(|e| (s, e)))
            .map(|(s, e)| serde_json::json!({ "name": s.display_name(), "expires": timefmt::rfc3339(e) }))
            .collect();
        // Every provider's sessions, each with whose it is.
        let mut sessions: Vec<serde_json::Value> = listed
            .iter()
            .map(|s| serde_json::json!({ "name": s.display_name(), "state": state(s.status), "provider": "claude" }))
            .collect();
        sessions.extend(self.other_sessions().map(|(s, provider)| {
            serde_json::json!({ "name": s.project(), "state": state(s.status), "provider": provider.to_ascii_lowercase() })
        }));
        let fable = u.fable.map(|f| f.limit);
        let codex = self.codex.limits.filter(|_| self.codex_shown());
        let copilot = self.copilot_shown();
        serde_json::json!({
            "claude_plan": self.plan,
            "claude_weekly": used(u.weekly),
            "claude_weekly_resets": resets(u.weekly),
            "claude_five_hour": used(u.five_hour),
            "claude_five_hour_resets": resets(u.five_hour),
            "claude_fable": used(fable),
            "claude_fable_resets": resets(fable),
            "codex_plan": codex.and(self.codex.plan.clone()),
            "codex_weekly": codex.and_then(|c| used(c.weekly)),
            "codex_weekly_resets": codex.and_then(|c| resets(c.weekly)),
            "codex_five_hour": codex.and_then(|c| used(c.five_hour)),
            "codex_five_hour_resets": codex.and_then(|c| resets(c.five_hour)),
            "copilot_plan": copilot.and_then(|q| q.plan.clone()),
            "copilot_monthly": copilot.and_then(|q| used(Some(q.limit))),
            "copilot_monthly_resets": copilot.and_then(|q| resets(Some(q.limit))),
            "needs_you": needs_you,
            "working": working,
            "done": done,
            "caches_expiring": caches.len(),
            "caches_expiring_sessions": caches,
            "sessions": sessions,
        })
    }

    /// Sends the state to the broker when it changed.
    pub(super) fn publish_mqtt_state(&mut self) {
        if self.mqtt_broker.is_none() {
            self.mqtt_providers = None;
            return;
        }
        // Home Assistant's entities follow whose limits are shown.
        // Before the first reading, a limit counts as there: its entity doesn't come and go.
        let (u, _) = self.shown_usage();
        let read = self.usage.is_some();
        let codex = self.codex.limits.filter(|_| self.codex_shown());
        let providers = crate::mqtt::Providers {
            claude: !self.claude_absent,
            codex: self.codex_shown(),
            copilot: self.copilot_shown().is_some(),
            claude_five_hour: !read || u.five_hour.is_some(),
            claude_fable: !read || u.fable.is_some(),
            codex_five_hour: codex.is_some_and(|c| c.five_hour.is_some()),
        };
        if self.mqtt_providers != Some(providers) {
            let configs = crate::mqtt::discovery(&crate::mqtt::node(), providers, VERSION);
            let _ = self.mqtt.send(crate::mqtt::Command::Discovery(configs));
            self.mqtt_providers = Some(providers);
        }
        let state = self.mqtt_state().to_string();
        if state != self.mqtt_sent {
            let _ = self.mqtt.send(crate::mqtt::Command::State(state.clone()));
            self.mqtt_sent = state;
        }
    }

    /// Sends an event to the broker (for automations), whether or not a bubble shows.
    fn mqtt_event(&self, kind: &str, session: Option<String>, text: &str) {
        if self.mqtt_broker.is_some() {
            let e = serde_json::json!({ "event_type": kind, "session": session, "text": text });
            let _ = self.mqtt.send(crate::mqtt::Command::Event(e.to_string()));
        }
    }

    /// The session's prompt cache runs out within the warning time.
    pub(super) fn cache_expiring(&self, s: &Session) -> bool {
        let t = now();
        self.prefs.transcripts && s.stats.cache_expires_at.is_some_and(|e| e > t && e - t <= flyout::CACHE_WARN_SECS)
    }

    /// Warns once when the cache of a session that waits for the user enters
    /// its last minutes: a bubble and the "needs you" sound.
    pub(super) fn warn_expiring_caches(&mut self) {
        // A bubble that's showing (e.g. "… is done") goes first; the warning comes after it.
        if self.started.elapsed() < STARTUP_QUIET || !self.prefs.transcripts || self.bubble.visible() {
            return;
        }
        let at = now_ms();
        let due: Vec<(String, i64)> = self
            .sessions
            .iter()
            .filter(|s| s.status == Status::NeedsInput || self.finished(s, at))
            .filter(|s| self.listed(s) && self.cache_expiring(s))
            .filter_map(|s| s.stats.cache_expires_at.map(|e| (s.id.clone(), e)))
            .filter(|(id, e)| self.cache_warned.get(id) != Some(e))
            .collect();
        let Some((id, expires)) = due.into_iter().min_by_key(|(_, e)| *e) else { return };
        self.cache_warned.insert(id.clone(), expires);
        let Some(s) = self.sessions.get(&id) else { return };
        let name = s.display_name();
        let minutes = ((expires - now()) + 59) / 60;
        let model = bubble::Model {
            dark: self.dark,
            session_id: id.clone(),
            status: s.status,
            urgent: true,
            headline: i18n::f("{0}: cache expires in {1}m", &[&name, &minutes]),
            detail: s.description().unwrap_or_default().to_string(),
            badge: None,
        };
        self.push_away(&model.headline, Away::Cache, Some(&id));
        self.play(sound::Kind::Cache);
        if self.prefs.bubbles && !self.flyout.visible() && !self.quiet() {
            self.show_bubble(model);
        }
    }

    /// Saves counts of weeks that are over (see `alerts::save_weeks`). Not in the
    /// demo, whose weeks are made up.
    pub(super) fn save_weeks(&mut self, counted: &[crate::alerts::Week]) {
        let this_week = crate::alerts::week_of(now(), &timefmt::offsets());
        if !crate::demo::active() && crate::alerts::save_weeks(&mut self.weeks, counted, this_week) {
            self.save();
        }
    }

    /// The weekly summary: from Monday 08:00 (local time), once per week, last
    /// week's numbers in a bubble. They're summed up on a background thread;
    /// the bubble waits while it's quiet. The demo shows one 30 s after start.
    pub(super) fn summarize_week(&mut self) {
        if !self.prefs.week_summary || !self.prefs.bubbles || self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        if self.week_bubble.is_some() {
            if !self.quiet() && !self.bubble.visible() && !self.flyout.visible() {
                if let Some(model) = self.week_bubble.take() {
                    self.show_bubble(model);
                    self.week_done();
                }
            }
            return;
        }
        if self.week_pending.is_some() {
            // Still being counted.
            return;
        }
        let t = now();
        // (By that Monday's own offset: on the Sunday the clocks change, today's is an hour off.)
        let monday = crate::alerts::week_of(t, &timefmt::offsets());
        let due = if crate::demo::active() {
            self.started.elapsed() >= Duration::from_secs(30)
        } else {
            t >= monday + 8 * 3600
        };
        if !due || self.summary_week == Some(monday) {
            return;
        }
        self.week_pending = Some(monday);
        let ctl = SendHwnd::new(self.ctl);
        let config_dir = self.config_dir.clone();
        let wsl = self.prefs.wsl && !crate::demo::active();
        std::thread::spawn(move || {
            crate::win::background_thread();
            let roots = stats_roots(config_dir, wsl);
            let archived = crate::vscode_state::archived_sessions().unwrap_or_default();
            let offsets = timefmt::offsets();
            // The week before this one, from its own Monday 00:00. The demo's sessions are of this week.
            let (from, to) = if crate::demo::active() {
                (t - 7 * 86_400, t)
            } else {
                (crate::alerts::week_of(monday - 3 * 86_400, &offsets), monday)
            };
            let o = crate::stats::overview(&roots, from, to, &offsets, &archived);
            let s = &o.summary;
            let week = crate::alerts::Week {
                start: from,
                sessions: o.sessions,
                prompts: s.prompts,
                tokens: s.output(),
                cost: s.total_cost(),
                working: s.working_secs(),
            };
            post_boxed(ctl, POSTED_WEEK, week);
        });
    }

    /// A bubble when a pipeline of the user's ends or a request is merged.
    pub(super) fn announce_forge(&mut self, next: &forge::Snapshot) {
        if !self.prefs.forge_bubbles || self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        let mut all = forge::news(&self.forge, next);
        // One bubble: the most urgent change (a failed pipeline first), and how many more came.
        all.sort_by_key(|(c, what)| (*what != forge::News::Failed, c.url.clone()));
        let more = all.len().saturating_sub(1);
        let Some((c, what)) = all.into_iter().next() else { return };
        let (label, tone) = match what {
            forge::News::Passed => (flyout::checks_text(c.forge, forge::Checks::Passed), bubble::Tone::Success),
            forge::News::Failed => (flyout::checks_text(c.forge, forge::Checks::Failed), bubble::Tone::Danger),
            forge::News::Canceled => (flyout::checks_text(c.forge, forge::Checks::Canceled), bubble::Tone::Warn),
            forge::News::Merged => (i18n::t("Merged"), bubble::Tone::Success),
        };
        // "!42 Checkout flow redesign"; the bubble shortens a long title.
        let headline = if c.title.is_empty() { c.reference() } else { format!("{} {}", c.reference(), c.title) };
        let failed = what == forge::News::Failed;
        self.play(if failed { sound::Kind::NeedsYou } else { sound::Kind::Done });
        if self.prefs.bubbles && !self.flyout.visible() && !self.quiet() {
            self.show_bubble(bubble::Model {
                dark: self.dark,
                // A click opens the request.
                session_id: format!("url:{}", c.url),
                status: if failed { Status::NeedsInput } else { Status::Done },
                urgent: failed,
                headline,
                // The project, without its group; and how many more changed.
                detail: match (c.project.rsplit('/').next().unwrap_or_default(), more) {
                    (project, 0) => project.to_string(),
                    (project, n) => i18n::f("{0} · {1} more", &[&project, &n]),
                },
                badge: Some(bubble::Badge { forge: c.forge, tone, label: label.to_string() }),
            });
        }
    }
}

/// The sessions that just started to need the user or just finished, from each one's
/// state before and now (sessions seen for the first time aren't in it): every one of
/// them, those that need the user first, each in the order given.
fn news<T>(sessions: impl IntoIterator<Item = (T, Status, Status)>) -> Vec<(T, Status)> {
    let (mut needs, mut done) = (Vec::new(), Vec::new());
    for (s, prev, status) in sessions {
        match (prev, status) {
            (Status::NeedsInput, Status::NeedsInput) => {}
            (_, Status::NeedsInput) => needs.push((s, status)),
            (Status::Working | Status::NeedsInput, Status::Done) => done.push((s, status)),
            _ => {}
        }
    }
    needs.extend(done);
    needs
}

/// How long a push with a reply waits for its transcript to be read, at most (ms).
const AWAY_WAIT_MS: i64 = 10_000;

/// An away push that waits for its session's transcript to be read up to its
/// event, so that the reply it carries is the one that came with it.
pub(super) struct AwayPush {
    config: crate::push::Config,
    /// The bubble's headline and the state's emoji.
    line: String,
    /// The service's priority for its kind.
    priority: Option<u8>,
    session: String,
    /// A pass of the collector that started reading after this (ms) has read it.
    after_ms: i64,
}

// What a push is about (`settings::Away`, where each kind's priority is chosen).
impl Away {
    /// A session's new state: it needs the user, or it's done.
    fn of(status: Status) -> Away {
        if status == Status::NeedsInput { Away::NeedsYou } else { Away::Done }
    }

    /// Whether the push carries the last reply (when that's on): "needs you" and "done" do,
    /// the warning that a cache runs out doesn't.
    fn with_reply(self) -> bool {
        matches!(self, Away::NeedsYou | Away::Done)
    }

    /// The push's text: the bubble's headline, and at its end an emoji for the
    /// state, to tell them apart at a glance on the phone's lock screen.
    fn text(self, headline: &str) -> String {
        let emoji = match self {
            Away::NeedsYou => "✋",
            Away::Done => "✅",
            Away::Cache => "⏳",
        };
        format!("{headline} {emoji}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_ends_with_its_states_emoji() {
        assert_eq!(Away::of(Status::NeedsInput).text("shop needs you"), "shop needs you ✋");
        assert_eq!(Away::of(Status::Done).text("shop is done"), "shop is done ✅");
        assert_eq!(Away::Cache.text("shop: cache expires in 4m"), "shop: cache expires in 4m ⏳");
        // Only a session that needs you or is done sends its last reply along.
        assert!(Away::NeedsYou.with_reply() && Away::Done.with_reply() && !Away::Cache.with_reply());
    }

    /// Every session that changed in one pass is announced (pushed, published), the ones
    /// that need the user first; not only the last one seen.
    #[test]
    fn announces_every_change_of_a_pass() {
        use Status::{Done, Idle, NeedsInput, Working};
        let changed = news([
            ("a", Working, Done),
            ("b", Working, NeedsInput),
            ("c", NeedsInput, Done),
            ("d", Done, NeedsInput),
            ("e", NeedsInput, NeedsInput),
            ("f", Idle, Done),
            ("g", Done, Working),
        ]);
        assert_eq!(changed, [("b", NeedsInput), ("d", NeedsInput), ("a", Done), ("c", Done)]);
        assert!(news(Vec::<(&str, Status, Status)>::new()).is_empty());
    }
}
