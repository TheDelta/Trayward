//! What the app tells the user: sessions that need them or are done, limit warnings, the week's
//! summary, a cache running out; as notifications, to the phone in away mode, and to MQTT.

use super::*;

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
                headline: if status == Status::NeedsInput {
                    f("{0} in {1} needs you", &[&name, &s.project()])
                } else {
                    f("{0} in {1} is done", &[&name, &s.project()])
                },
                body: s.title.clone(),
                status,
                name: Some(format!("{name} · {}", s.project())),
                // Their readers don't keep what the agent wrote: no reply goes along.
                reply_of: None,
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
        for n in news {
            let played = if sound_of(n.status) == kind { sound.take() } else { None };
            self.notify(conn, &n.headline, &n.body, played.unwrap_or(Sound::Silent));
            let event = if n.status == Status::NeedsInput { "needs_you" } else { "done" };
            self.mqtt.event(event, n.name.as_deref(), &n.headline);
            self.push_away(&n.headline, away::Kind::of(n.status), n.reply_of.as_deref());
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
        let due = alerts::copilot_warnings(limit, reset, self.prefs.warn_weekly, now());
        if let Some(w) = alerts::take_fresh(due, &mut self.saved.warned) {
            self.mqtt.event("limit_warning", None, &w.headline);
            self.notify(conn, &w.headline, &w.detail, Sound::Desktop);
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
        let Some((s, expires)) = sessions::cache_due(waiting, &self.cache_warned, now()) else { return };
        let (id, name, about) = (s.id.clone(), s.display_name(), s.description().unwrap_or_default().to_string());
        self.cache_warned.insert(id.clone(), expires);
        let minutes = (expires - now() + 59) / 60;
        let headline = f("{0}: cache expires in {1}m", &[&name, &minutes]);
        let sound = self.sound(Kind::Cache);
        self.notify(conn, &headline, &about, sound);
        self.push_away(&headline, away::Kind::Cache, Some(&id));
    }

    /// Says which sessions came to need the user or got done since `before` ([`App::tell`]);
    /// not right after the start, when what's found isn't news.
    pub(super) fn announce(&mut self, before: &HashMap<String, Status>, conn: &LocalConnection) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let news = self
            .saved
            .sessions
            .announced(before, self.prefs.hide_archived)
            .into_iter()
            .map(|(s, status)| News {
                headline: sessions::headline(s, status),
                body: s.description().unwrap_or_default().to_string(),
                status,
                name: Some(s.display_name()),
                reply_of: Some(s.id.clone()),
            })
            .collect();
        self.tell(conn, news);
    }

    /// Away mode: while nobody has used the PC for the chosen time, a session that needs
    /// the user goes to their phone too, and one that's done when the settings say so (the
    /// core's rules). `session`: the session whose last reply goes along when that's on; such
    /// a push waits until its transcript has been read past the change (`send_away`).
    pub(super) fn push_away(&mut self, text: &str, kind: away::Kind, session: Option<&str>) {
        let settings = self.prefs.away();
        // (How long it's been idle comes from the idle watch's thread: nothing waits here.)
        if !settings.on || self.push.is_none() || !away::wanted(&settings, kind, false, self.idle.secs()) {
            return;
        }
        let Some(config) = self.push.clone() else { return };
        let line = kind.text(text);
        let priority = self.prefs.priorities.get(config.service(), kind);
        match session.filter(|_| self.prefs.away_reply && kind.with_reply()) {
            None => send_push(config, line, None, priority),
            Some(id) => {
                let after_ms = self.read_at.unwrap_or_else(os::now_ms);
                self.away.add(away::Push { config, line, priority, session: id.to_string(), after_ms });
                if self.read_at.is_none() {
                    self.request_snapshot(false);
                }
            }
        }
    }

    /// Sends the pushes waiting for their reply: those whose transcript a reading that
    /// started at `read_ms` has read, and any that waited too long (the core's).
    pub(super) fn send_away(&mut self, read_ms: Option<i64>) {
        if self.away.is_empty() {
            return;
        }
        for p in self.away.due(read_ms, os::now_ms()) {
            let reply = self.saved.sessions.get(&p.session).and_then(|s| s.stats.last_reply.clone());
            send_push(p.config, p.line, reply, p.priority);
        }
    }

    /// A kind's sound, as the core's rules let it play: none while sounds are off, and one
    /// for several notifications of a moment.
    pub(super) fn sound(&mut self, kind: Kind) -> Sound {
        if self.sounds.pass(kind, !self.prefs.sounds) { Sound::Play(kind) } else { Sound::Silent }
    }

    /// The first limit warning that's due and wasn't given yet. Right after the start it
    /// waits for the next reading rather than be lost before the desktop shows notifications.
    pub(super) fn warn_limits(&mut self, conn: &LocalConnection) {
        let Some(u) = self.saved.usage else { return };
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let t = now();
        alerts::forget_reset(&mut self.saved.warned, t);
        let due = alerts::warnings(&u, self.prefs.levels(), &self.saved.history, t);
        if let Some(w) = alerts::take_fresh(due, &mut self.saved.warned) {
            self.mqtt.event("limit_warning", None, &w.headline);
            self.notify(conn, &w.headline, &w.detail, Sound::Desktop);
        }
    }

    /// Limits that were nearly used up and have just reset.
    pub(super) fn announce_freed(&mut self, conn: &LocalConnection) {
        let Some(u) = self.saved.usage else { return };
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let free = alerts::freed(&u, &self.saved.warned, now());
        if free.is_empty() {
            return;
        }
        alerts::mark_freed(&mut self.saved.warned, &free);
        self.mqtt.event("free_again", None, alerts::freed_headline(&free));
        let sound = self.sound(Kind::Done);
        self.notify(conn, alerts::freed_headline(&free), t("Back to work, Claude is ready."), sound);
        self.save();
        // Then fresh numbers, as on Windows (unless the server asked to wait: `tick`).
        self.next_fetch = os::steady();
    }

    /// The weekly summary: from Monday 08:00 (local time), once per week, last week's numbers
    /// in a notification. They're counted on a thread of their own (the core's).
    pub(super) fn summarize_week(&mut self) {
        self.summarize_week_at(now());
    }

    /// [`App::summarize_week`] at `t` (unix seconds).
    pub(super) fn summarize_week_at(&mut self, t: i64) {
        let on = self.prefs.week_summary && self.prefs.notifications;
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
            self.notify(conn, &headline, &detail, Sound::Desktop);
        }
        self.saved.summary_week = Some(monday);
        self.save();
    }

    pub(super) fn notify(&self, conn: &LocalConnection, headline: &str, body: &str, sound: Sound) {
        if self.prefs.notifications {
            notify::show(conn, headline, body, sound);
        }
    }
}
