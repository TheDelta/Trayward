//! What the app tells the user: sessions that need them or are done, limit warnings, the week's
//! summary, a cache running out; as notifications, to the phone in away mode, and to MQTT.

use super::{
    Action, App, Dot, Event, HashMap, Kind, LocalConnection, News, Popup, Popups, Provider, Pushed, Release, Sound,
    Source, Status, VERSION, alerts, away, codex, demo, limits, notify, now, open_link, os, sessions, t, timefmt,
    update,
};

/// How long a push waits at most for the settings or the push service to be read (ms): one that
/// comes later than this tells nothing any more.
pub(super) const PUSH_WAIT_MS: i64 = 30 * 60_000;
/// How many wait at most while the settings or the push service are unread, the newest, with those
/// that waited for their reply already: the settings may stay unreadable for days.
const MOST_HELD: usize = 50;

/// The pushes that wait until the push service was read, the oldest first: none for longer than
/// [`PUSH_WAIT_MS`], and [`MOST_HELD`] at most.
#[derive(Default)]
pub(super) struct HeldPushes(Vec<Held>);

impl HeldPushes {
    fn add(&mut self, held: Held) {
        self.forget_old(held.at_ms);
        self.0.push(held);
        let over = self.0.len().saturating_sub(MOST_HELD);
        self.0.drain(..over);
    }

    /// Drops those that have waited too long at `now_ms`.
    fn forget_old(&mut self, now_ms: i64) {
        self.0.retain(|h| now_ms - h.at_ms <= PUSH_WAIT_MS);
    }

    /// Those still worth sending at `now_ms`, taken out.
    fn take(&mut self, now_ms: i64) -> Vec<Held> {
        self.forget_old(now_ms);
        std::mem::take(&mut self.0)
    }

    #[cfg(test)]
    pub(super) fn iter(&self) -> impl Iterator<Item = &Held> {
        self.0.iter()
    }
}

/// A push that waits until the push service was read, as [`App::push_away`] was given it.
pub(super) struct Held {
    /// Since when (unix ms).
    at_ms: i64,
    text: String,
    kind: away::Kind,
    /// The session whose last reply goes along, or that reply.
    session: Option<String>,
    reply: Option<String>,
}

impl Held {
    fn new(text: &str, kind: away::Kind, words: away::Words, at_ms: i64) -> Held {
        let (session, reply) = match words {
            away::Words::None => (None, None),
            away::Words::Of(id) => (Some(id.to_string()), None),
            away::Words::Read(reply) => (None, Some(reply.to_string())),
        };
        Held { at_ms, text: text.to_string(), kind, session, reply }
    }

    pub(super) fn words(&self) -> away::Words<'_> {
        match (&self.session, &self.reply) {
            (Some(id), _) => away::Words::Of(id),
            (None, Some(reply)) => away::Words::Read(reply),
            (None, None) => away::Words::None,
        }
    }
}

impl App {
    /// A notification, with a sound, when a session of another agent (`name`: Codex,
    /// Copilot) comes to need the user or gets done; to the phone in away mode and to MQTT
    /// too, as on Windows. Not right after the start.
    pub(super) fn announce_other(
        &mut self,
        conn: &LocalConnection,
        name: &str,
        before: &[codex::Session],
        next: &[codex::Session],
    ) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let prev = |id: &str| before.iter().find(|s| s.id == id).map(|s| s.status);
        let changed = sessions::news(next.iter().filter_map(|s| prev(&s.id).map(|p| (s, p, s.status))));
        let news = changed
            .into_iter()
            .map(|(s, status)| News {
                headline: sessions::agent_headline(name, s.project(), status),
                body: s.title.clone(),
                status,
                name: Some(format!("{name} · {}", s.project())),
                reply_of: None,
                reply: s.reply.clone(),
            })
            .collect();
        self.tell(conn, news);
    }

    /// Notifies of each session that came to need the user or got done, the most urgent's sound
    /// alone (one sound for several, as on Windows: "needs you" if one does, else "done"); each
    /// to MQTT, and to the phone while the user is away.
    pub(super) fn tell(&mut self, conn: &LocalConnection, news: Vec<News>) {
        let sound_of = |status: Status| if status == Status::NeedsInput { Kind::NeedsYou } else { Kind::Done };
        let Some(kind) = news.iter().map(|n| sound_of(n.status)).min_by_key(|k| *k != Kind::NeedsYou) else { return };
        let mut sound = Some(self.sound(kind));
        let mut told = false;
        for n in news {
            let played = if sound_of(n.status) == kind { sound.take() } else { None };
            let dot = if n.status == Status::NeedsInput { Dot::NeedsYou } else { Dot::Done };
            let mut popup = Popup::new(n.headline.clone(), n.body, played.unwrap_or(Sound::Silent)).dot(dot);
            popup.click = n.reply_of.clone().map(Action::Open);
            // One bubble shows at a time: the most urgent's, as on Windows.
            if !(told && self.bubbles()) {
                self.notify(conn, popup);
            }
            told = true;
            let event = if n.status == Status::NeedsInput { "needs_you" } else { "done" };
            self.mqtt.event(event, n.name.as_deref(), &n.headline);
            let words = match (&n.reply, &n.reply_of) {
                (Some(reply), _) => away::Words::Read(reply),
                (None, Some(id)) => away::Words::Of(id),
                (None, None) => away::Words::None,
            };
            self.push_away(&n.headline, away::Kind::of(n.status), words);
        }
    }

    /// Copilot's monthly limit at the weekly limit's warning level, and at 95 %: once per
    /// month each (the core's rules), remembered across restarts.
    pub(super) fn warn_copilot(&mut self, conn: &LocalConnection) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let Some((limit, reset)) = self.copilot_shown().and_then(|q| Some((q.limit, q.limit.resets_at?))) else {
            return;
        };
        // Later rather than lost.
        if self.snoozed().is_some() {
            return;
        }
        let due = alerts::copilot_warnings(limit, reset, self.prefs.copilot_level(), now());
        if let Some(w) = alerts::take_fresh(due, &mut self.saved.warned) {
            self.mqtt.event("limit_warning", None, &w.headline);
            self.notify(conn, Popup::new(w.headline, w.detail, Sound::Desktop).dot(Dot::Urgent));
            self.save();
        }
    }

    /// Warns once when the prompt cache of a session that waits for the user enters its last
    /// minutes (the core's rule): a notification with the cache's sound, and to the phone in away
    /// mode when that's switched on.
    pub(super) fn warn_caches(&mut self, conn: &LocalConnection) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        // Waiting for the user: needing them, or done (also one seen, for a while), as on Windows.
        let at = os::now_ms();
        let waiting = self.shown().filter(|s| s.status == Status::NeedsInput || s.finished(at));
        let warning = sessions::cache_warning(waiting, self.other_sessions(), &self.cache_warned, now());
        let Some(w) = warning else { return };
        self.cache_warned.insert(w.id.clone(), w.expires);
        let sound = self.sound(Kind::Cache);
        let popup = Popup::new(w.headline.clone(), w.detail, sound).dot(Dot::Urgent).click(Action::Open(w.id));
        self.notify(conn, popup);
        self.push_away(&w.headline, away::Kind::Cache, away::Words::None);
    }

    /// Says which sessions came to need the user or got done since `before` ([`App::tell`]);
    /// not right after the start, when what's found isn't news.
    pub(super) fn announce(&mut self, before: &HashMap<String, Status>, conn: &LocalConnection) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let new_since = sessions::first_seen_since(self.started.elapsed(), os::now_ms());
        let news = self
            .saved
            .sessions
            .announced(before, self.prefs.hide_archived, new_since)
            .into_iter()
            .map(|(s, status)| News {
                headline: sessions::headline(s, status),
                body: s.description().unwrap_or_default().to_string(),
                status,
                name: Some(s.display_name()),
                reply_of: Some(s.id.clone()),
                reply: None,
            })
            .collect();
        self.tell(conn, news);
    }

    /// Away mode: while nobody has used the PC for the chosen time, a session that needs
    /// the user goes to their phone too, and one that's done when the settings say so (the
    /// core's rules). `words`: the last reply, which goes along when that's on; for Claude Code's
    /// the push waits until the transcript has been read past the change (`send_away`).
    pub(super) fn push_away(&mut self, text: &str, kind: away::Kind, words: away::Words) {
        let settings = self.prefs.away();
        // (How long it's been idle comes from the idle watch's thread: nothing waits here.)
        if !away::wanted(&settings, kind, self.snoozed().is_some(), self.idle.secs()) {
            return;
        }
        // Where this goes, or what may go along, isn't known yet.
        if self.pushes_wait() {
            self.held.add(Held::new(text, kind, words, os::now_ms()));
            self.cap_waiting();
            return;
        }
        let Some(config) = self.push.clone() else { return };
        let line = kind.text(text);
        let priority = self.prefs.priorities.get(config.service(), kind);
        let words = if self.prefs.away_reply && kind.with_reply() { words } else { away::Words::None };
        match words {
            away::Words::None => (self.send_push)(Pushed { config, line, reply: None, priority }),
            away::Words::Read(reply) => {
                (self.send_push)(Pushed { config, line, reply: Some(reply.to_string()), priority });
            }
            away::Words::Of(id) => {
                let after_ms = self.read_at.unwrap_or_else(os::now_ms);
                self.away.add(away::Push { kind, line, session: id.to_string(), after_ms });
                if self.read_at.is_none() {
                    self.request_snapshot(false);
                }
            }
        }
    }

    /// [`MOST_HELD`] at most wait from here on, as the settings or the push service aren't known.
    /// Those that wait for a reply are older than the held ones: they make room first.
    pub(super) fn cap_waiting(&mut self) {
        self.away.keep_newest(MOST_HELD.saturating_sub(self.held.0.len()));
    }

    /// Whether the settings or the push service changed and aren't read yet: pushes wait.
    fn pushes_wait(&self) -> bool {
        self.settings.unread || self.secrets_pending
    }

    /// The push service is known again: what waited for it goes, if it still may.
    pub(super) fn push_held(&mut self) {
        if self.pushes_wait() {
            return;
        }
        for held in self.held.take(os::now_ms()) {
            self.push_away(&held.text, held.kind, held.words());
        }
        self.send_away(None);
    }

    /// Sends the pushes waiting for their reply: those whose transcript a reading that
    /// started at `read_ms` has read, and any that waited too long (the core's).
    pub(super) fn send_away(&mut self, read_ms: Option<i64>) {
        self.forget_old_pushes(os::now_ms());
        if self.away.is_empty() || self.pushes_wait() {
            return;
        }
        let snoozed = self.snoozed().is_some();
        for p in self.away.due(read_ms, os::now_ms(), &self.prefs.away(), snoozed) {
            // As the settings are now: another service, or no replies any more.
            let Some(config) = self.push.clone() else { continue };
            let replies = self.prefs.away_reply && p.kind.with_reply();
            let session = self.saved.sessions.get(&p.session).filter(|_| replies);
            let reply = session.and_then(|s| s.stats.last_reply.clone());
            let priority = self.prefs.priorities.get(config.service(), p.kind);
            (self.send_push)(Pushed { config, line: p.line, reply, priority });
        }
    }

    /// Drops the pushes that have waited too long at `now_ms`, on their reply or for the push
    /// service. (While the service isn't known, none is added to those that wait for a reply.)
    pub(super) fn forget_old_pushes(&mut self, now_ms: i64) {
        self.held.forget_old(now_ms);
        self.away.forget_before(now_ms - PUSH_WAIT_MS);
    }

    /// A kind's sound, as the core's rules let it play: none while sounds are off, and one
    /// for several notifications of a moment.
    pub(super) fn sound(&mut self, kind: Kind) -> Sound {
        if self.sounds.pass(kind, !self.prefs.sounds || self.snoozed().is_some()) {
            self.prefs.sound(kind).sound(kind, self.prefs.volume)
        } else {
            Sound::Silent
        }
    }

    /// The first warning about `who`'s limits that's due, by its own levels, and wasn't given yet.
    /// Right after the start it waits for the next look rather than be lost before the desktop
    /// shows notifications.
    pub(super) fn warn_limits(&mut self, who: Provider, conn: &LocalConnection) {
        let Some(u) = self.limits_read(who) else { return };
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let t = now();
        alerts::forget_reset(&mut self.saved.warned, t);
        // Later rather than lost.
        if self.snoozed().is_some() {
            return;
        }
        let due = alerts::warnings(who, &u, self.prefs.limits(who).levels(), self.readings(who), t);
        if let Some(w) = alerts::take_fresh(due, &mut self.saved.warned) {
            self.mqtt.event("limit_warning", None, &w.headline);
            self.notify(conn, Popup::new(w.headline, w.detail, Sound::Desktop).dot(Dot::Urgent));
            self.save();
        }
    }

    /// Limits that were nearly used up and have just reset, each agent's in a notification.
    pub(super) fn announce_freed(&mut self, conn: &LocalConnection) {
        for who in limits::AGENTS {
            self.announce_freed_of(who, conn);
        }
    }

    fn announce_freed_of(&mut self, who: Provider, conn: &LocalConnection) {
        let Some(u) = self.limits_read(who) else { return };
        if !self.prefs.limits(who).notify_free || self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let at = now();
        // Snoozed, it's kept, and told afterwards if the limit is still free.
        let (free, quiet) = (alerts::freed(who, &u, &self.saved.warned, at), self.snoozed().is_some());
        let held = if who == Provider::Claude { &mut self.free_held } else { &mut self.codex_free_held };
        let free = held.due(free, &u, quiet, at);
        if free.is_empty() {
            return;
        }
        alerts::mark_freed(&mut self.saved.warned, &free);
        let (headline, detail) = alerts::freed_text(who, &free);
        self.mqtt.event("free_again", None, &headline);
        let sound = self.sound(Kind::Done);
        self.notify(conn, Popup::new(headline, detail, sound));
        self.save();
        // Then fresh numbers, as on Windows (unless the server asked to wait: `tick`).
        if who == Provider::Claude {
            self.next_fetch = os::steady();
        } else {
            self.ask_codex();
        }
    }

    /// The weekly summary: from Monday 08:00 (local time), once per week, last week's numbers
    /// in a notification. They're counted on a thread of their own (the core's).
    pub(super) fn summarize_week(&mut self) {
        self.summarize_week_at(now());
    }

    /// [`App::summarize_week`] at `t` (unix seconds).
    pub(super) fn summarize_week_at(&mut self, t: i64) {
        let on = self.prefs.week_summary && self.prefs.notifications && self.snoozed().is_none();
        if !on || self.week_pending.is_some() || self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let given = self.saved.summary_week;
        let Some(monday) = alerts::summary_due(t, &timefmt::offsets(), given, self.started.elapsed()) else {
            return;
        };
        self.week_pending = Some(monday);
        let roots = [Source { distro: None, config_dir: self.config_dir.clone() }];
        let (events, archived) = (self.events.clone(), self.archived);
        std::thread::spawn(move || {
            let offsets = timefmt::offsets();
            let archived = archived().unwrap_or_default();
            let week = alerts::count_week(&roots, alerts::summary_span(monday, t, &offsets), &offsets, &archived);
            let _ = events.send(Event::Week(monday, Box::new(week)));
        });
    }

    /// Last week, counted: kept for the statistics, and told unless it had nothing to tell.
    /// Either way the summary for that week was given.
    pub(super) fn on_week(&mut self, monday: i64, week: &alerts::Week, conn: &LocalConnection) {
        self.week_pending = None;
        let this_week = alerts::week_of(now(), &timefmt::offsets());
        alerts::save_weeks(&mut self.saved.weeks, std::slice::from_ref(week), this_week);
        if let Some((headline, detail)) = alerts::week_text(week) {
            self.notify(conn, Popup::new(headline, detail, Sound::Desktop).click(Action::Statistics));
        }
        self.saved.summary_week = Some(monday);
        self.save();
    }

    /// Until when notifications are snoozed; none while they aren't.
    pub(super) fn snoozed(&self) -> Option<i64> {
        self.saved.snoozed_until.filter(|until| *until > now())
    }

    /// Forgets a snooze that's over, so the menu offers one again.
    pub(super) fn end_snooze(&mut self) {
        if self.saved.snoozed_until.is_some() && self.snoozed().is_none() {
            self.saved.snoozed_until = None;
            self.changed = true;
            self.save();
        }
    }

    /// The newer release found, while the update check is on.
    pub(super) fn shown_update(&self) -> Option<&Release> {
        self.saved.update.as_ref().filter(|_| self.prefs.update_check)
    }

    /// The newer release to point at: one shown and not skipped.
    pub(super) fn new_update(&self) -> Option<&Release> {
        update::to_tell(self.shown_update(), self.saved.update_skipped.as_deref())
    }

    /// The update check: once a day while it's on, or now when `asked`, on a thread of its own.
    /// The demo never asks.
    pub(super) fn check_update(&mut self, asked: bool) {
        if self.update_checking || demo::active() {
            return;
        }
        let due = self.prefs.update_check && update::due(self.saved.update_checked, now());
        if !asked && (!due || self.started.elapsed() < alerts::STARTUP_QUIET) {
            return;
        }
        self.update_checking = true;
        self.changed = true;
        let (events, ask) = (self.events.clone(), self.ask_update);
        std::thread::spawn(move || {
            let _ = events.send(Event::Update(Box::new(ask(VERSION))));
        });
    }

    /// GitHub's answer: kept for the next start too.
    pub(super) fn on_update(&mut self, answer: Result<Option<Release>, String>, conn: &LocalConnection) {
        self.update_checking = false;
        self.saved.update_checked = Some(now());
        self.update_error = None;
        match answer {
            Ok(newer) => self.saved.update = newer,
            Err(e) => self.update_error = Some(e),
        }
        self.save();
        self.announce_update(conn);
    }

    /// A notification, once per version, when a newer release is out; its click opens the page.
    /// A snooze holds it back.
    pub(super) fn announce_update(&mut self, conn: &LocalConnection) {
        if !self.prefs.notifications || self.snoozed().is_some() || self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let Some(release) = self.new_update().cloned() else { return };
        if self.saved.update_announced.as_deref() == Some(release.version.as_str()) {
            return;
        }
        self.saved.update_announced = Some(release.version.clone());
        self.save();
        let popup = Popup::new(release.headline(), update::detail(), Sound::Silent);
        self.say(conn, popup.click(Action::Link(release.url)));
    }

    /// Tells the user something, unless notifications are off or snoozed.
    pub(super) fn notify(&mut self, conn: &LocalConnection, popup: Popup) {
        if self.prefs.notifications && self.snoozed().is_none() {
            self.say(conn, popup);
        }
    }

    /// Tells the user something, whatever the notification settings: where they say it shows.
    pub(super) fn say(&mut self, conn: &LocalConnection, popup: Popup) {
        self.show(conn, popup, self.prefs.popups);
    }

    /// Nothing shows Trayward (GNOME without its extension): how to get it shown. A click opens the
    /// settings, if they're installed.
    pub(super) fn say_hidden(&mut self, conn: &LocalConnection) {
        let how = t(
            "On GNOME, turn on its extension (new after an installation: log out and in once): gnome-extensions enable trayward@thedelta.github.io",
        );
        let popup = Popup::new(t("Trayward runs, but nothing shows it yet"), how, Sound::Silent);
        let popup = if self.windows.is_some() { popup.click(Action::Settings) } else { popup };
        self.say(conn, popup);
    }

    /// Whether notifications show as bubbles next to Trayward.
    fn bubbles(&self) -> bool {
        self.prefs.popups == Popups::Trayward && self.shell
    }

    /// Shows `popup` as `popups` says. A bubble's number is remembered with what its click does;
    /// a newer one takes its place, there as on the screen.
    pub(super) fn show(&mut self, conn: &LocalConnection, popup: Popup, popups: Popups) {
        if popups == Popups::Trayward && self.shell {
            self.popup = (self.popup.0.wrapping_add(1), popup.click.clone());
            notify::next_to_trayward(self.popup.0, popup, open_link);
        } else {
            notify::native(conn, popup, open_link);
        }
    }
}
