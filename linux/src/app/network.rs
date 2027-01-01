//! What the app serves and sends: the web companion with what its phones ask for, and MQTT.

use super::{
    Action, App, Dot, Event, FetchError, Instant, Item, Kind, LocalConnection, Popup, Provider, Sound, VERSION, demo,
    f, jobs, mqtt, now, os, sessions, t, web,
};

impl App {
    /// Tells the web companion whether it's on, its port, and whether phones may type (with
    /// the PIN, once it's read) and answer.
    pub(super) fn configure_web(&mut self) {
        let (on, port, answering) = (self.prefs.web, self.prefs.web_port, self.prefs.web_answer);
        let pin = self.web_pin.clone().filter(|_| self.prefs.web_send);
        if let Some(web) = &mut self.web {
            web.configure(on, port, pin, answering);
        }
    }

    /// Phones may type now: sending switched on, with a PIN.
    pub(super) fn web_sending(&self) -> bool {
        self.prefs.web_send && self.web_pin.is_some()
    }

    /// Why keys didn't go, for the PC's notification: where the desktop doesn't say how long the
    /// PC has been idle, "in use" is that, not someone at the keyboard.
    pub(super) fn why_not_typed(
        &self,
        press: trayward_core::terminal::Press,
        typed: &trayward_core::terminal::Typed,
    ) -> Option<String> {
        use trayward_core::terminal::{Press, Typed};
        match typed {
            Typed::InUse if self.idle.known() == Some(false) => Some(
                if press == Press::Text {
                    t("This desktop doesn't say how long the PC has been idle, so nothing was typed.")
                } else {
                    t("This desktop doesn't say how long the PC has been idle, so nothing was pressed.")
                }
                .to_string(),
            ),
            _ => trayward_core::terminal::typed_why(press, typed),
        }
    }

    /// A phone asks something of a session's terminal: done as `send.rs` and the core decide.
    /// Every job but reading a dialog shows a notification on the PC, done or not.
    pub(super) fn on_web_job(
        &mut self,
        job: web::page::Job,
        reply: crate::send::Reply,
        deadline: Instant,
        conn: &LocalConnection,
    ) {
        let switches = crate::send::Switches {
            kept: self.web.is_some() && self.prefs.web,
            sending: self.web_sending(),
            answering: self.prefs.web_answer,
        };
        let id = job.session().to_string();
        let to = self.events.clone();
        let through = move |after| {
            let _ = to.send(Event::after(after));
        };
        let session = self.saved.sessions.get(&id);
        if let Some(why) = self.sending.job(job.clone(), reply, deadline, session, &switches, through) {
            self.job_ended(&job, Some(why), conn);
        }
    }

    /// A phone's job ended: done, or not and why (`failed`), in a notification, whatever the
    /// notification settings: nothing is typed unseen; and in the activity log.
    pub(super) fn job_ended(&mut self, job: &web::page::Job, failed: Option<String>, conn: &LocalConnection) {
        let Some(headline) = jobs::headline(job, failed.is_none()) else { return };
        let id = job.session();
        let name = self.saved.sessions.get(id).map(sessions::Session::display_name).unwrap_or_default();
        if let Some(entry) = self.web_log.job(job, &name, failed.clone(), os::now_ms()) {
            self.log_web(entry);
        }
        let session = self.saved.sessions.get(id).map(|s| match s.description() {
            Some(about) => format!("{} · {about}", s.display_name()),
            None => s.display_name(),
        });
        let failed_job = failed.is_some();
        let body = [session, failed].into_iter().flatten().collect::<Vec<_>>().join("\n");
        let dot = if failed_job { Dot::Urgent } else { Dot::Done };
        self.say(conn, Popup::new(headline, body, Sound::Silent).dot(dot));
    }

    /// What the web companion reports: devices to save, a phone that asks to pair (said in a
    /// notification: the settings window answers it).
    pub(super) fn on_web(&mut self, report: web::companion::Report, conn: &LocalConnection) {
        if self.web.is_none() {
            return;
        }
        if let Some(entry) = self.web_log.report(&report, os::now_ms()) {
            self.log_web(entry);
        }
        if let web::companion::Report::SendTaken(phone) = &report {
            // Said even with notifications off, as each job is: a phone tried PINs.
            let (headline, body) = web::activity::taken_notice(&phone.name);
            let sound = self.sound(Kind::NeedsYou);
            self.say(conn, Popup::new(headline, body, sound).dot(Dot::Urgent));
        }
        let Some(web) = &mut self.web else { return };
        let asked = web.asking().map(|a| a.check.clone());
        if let Some(devices) = web.report(report) {
            self.saved.web_devices = devices;
            self.save();
        }
        let asking = self.web.as_ref().and_then(|w| w.asking()).map(|a| (a.name.clone(), a.check.clone()));
        if let Some((name, check)) = asking.filter(|(_, check)| asked.as_ref() != Some(check)) {
            let headline = f("{0} asks to pair", &[&name]);
            let body = f("Allow it in Trayward's settings if your phone shows {0} too.", &[&check]);
            let sound = self.sound(Kind::NeedsYou);
            self.notify(conn, Popup::new(headline, body, sound).dot(Dot::NeedsYou).click(Action::Pair));
        }
    }

    /// Adds `entry` to the activity log (never in the demo, which keeps nothing), and saves it.
    pub(super) fn log_web(&mut self, entry: web::activity::Entry) {
        if demo::active() {
            return;
        }
        self.saved.web_activity.add(entry, os::now_ms());
        self.save();
        self.changed = true;
    }

    /// Forgets the activity log (the user agreed, in the settings window).
    pub(super) fn clear_web_log(&mut self) {
        if demo::active() || self.saved.web_activity.is_empty() {
            return;
        }
        self.saved.web_activity.clear();
        self.save();
        self.changed = true;
    }

    /// The page's status (what the menu shows: the limits and the sessions) and the live views
    /// phones follow; how the companion stands for the settings window.
    pub(super) fn publish_web(&mut self, item: &Item, conn: &LocalConnection) {
        if self.web.is_none() {
            // The demo's window shows a made-up activity log, as on Windows; nothing listens.
            if demo::active() {
                item.set_web(conn, crate::web::demo_json(os::now_ms()));
            }
            return;
        }
        let status = self.web_status();
        let at = os::now_ms();
        let to = self.events.clone();
        let post = move |id: String, number: u64, feed: serde_json::Value| {
            let _ = to.send(Event::WebFeed(id, number, feed));
        };
        let ids = self.web.as_ref().map(crate::web::Web::followed).unwrap_or_default();
        let followed = ids.into_iter().map(|id| (id.clone(), self.transcript_finder(&id))).collect();
        let json = {
            let Some(web) = &mut self.web else { return };
            web.publish(&status, at);
            web.follow(followed, &post);
            web.json(&self.saved.web_devices, &self.saved.web_activity, at)
        };
        item.set_web(conn, json);
    }

    /// Where a Claude Code or Codex session's transcript is, for its live view.
    pub(super) fn transcript_finder(&self, id: &str) -> Option<crate::web::Finder> {
        if self.other_sessions().any(|(s, provider)| provider == Provider::Codex && s.id == id) {
            let session = id.to_string();
            return Some(Box::new(move || trayward_core::codex_stats::file_of(&session)));
        }
        let s = self.saved.sessions.get(id)?;
        let (config_dir, session, cwd) = (self.config_dir.clone(), id.to_string(), s.cwd.clone());
        Some(Box::new(move || trayward_core::transcripts::find(&config_dir, &session, &cwd)))
    }

    /// What the page shows: the menu's limits and sessions, by the core's rules (`web::rows`).
    pub(super) fn web_status(&self) -> web::data::Status {
        use web::rows;
        let at = os::now_ms();
        let t = at / 1000;
        let mut limits = Vec::new();
        if self.prefs.claude && !matches!(self.problem, Some(FetchError::NotUsed)) {
            let (u, simulated) = self.shown_usage(Provider::Claude);
            limits.push(rows::claude_limits(&u, simulated, self.saved.usage.is_some(), self.saved.plan.clone(), t));
        }
        let codex = self.codex_limits();
        limits.extend(codex.map(|(c, simulated)| rows::codex_limits(self.codex.plan.as_deref(), &c, simulated, t)));
        limits.extend(self.copilot_shown().map(|q| rows::copilot_limits(q, t)));
        // Keys go only after nobody used the PC for a while: not offered where the desktop doesn't
        // say how long it's been idle.
        let sending = self.web_sending() && self.idle.known() != Some(false);
        let terminal =
            |s: &sessions::Session| sending && crate::send::place(s).is_some_and(|p| self.sending.reach.reachable(p));
        let mut placed: Vec<_> =
            self.shown().map(|s| (s.list_place(at), rows::claude_session(s, at, true, terminal(s)))).collect();
        placed.extend(
            self.other_sessions().map(|(s, provider)| (s.list_place(), rows::other_session(s, provider, true))),
        );
        web::data::Status {
            // (Without Claude Code, as of Codex's own report.)
            updated_at: if self.prefs.claude { self.saved.fetched_at } else { self.codex_limits().map(|(l, _)| l.at) },
            error: self.problem.as_ref().map(ToString::to_string),
            limits,
            sessions: sessions::in_list_order(placed),
            hidden: 0,
        }
    }

    /// Hands the MQTT thread the broker to use: the one in the settings while MQTT is on
    /// (never in the demo), else none.
    pub(super) fn configure_mqtt(&mut self) {
        let broker = (self.prefs.mqtt && !demo::active())
            .then(|| self.prefs.mqtt_broker.as_deref().and_then(|b| mqtt::parse(b).ok()))
            .flatten()
            .map(|b| mqtt::Broker { password: self.mqtt_password.clone().filter(|_| b.user.is_some()), ..b });
        if self.mqtt.configure(broker) {
            self.mqtt_error = None;
            self.publish_mqtt();
        }
    }

    /// What MQTT's state tells (the core's `mqtt::state`): the limits, the plan, the sessions
    /// as the menu shows them, names and states only; counted and with the caches as on Windows
    /// (the core's [`mqtt::Report::with_sessions`]).
    pub(super) fn mqtt_report(&self) -> mqtt::Report {
        let shown: Vec<&sessions::Session> = self.shown().collect();
        let others = self
            .other_sessions()
            .map(|(s, provider)| mqtt::Listed {
                name: s.project().to_string(),
                status: s.status,
                provider: provider.key(),
                cache_until: s.waiting_cache(),
            })
            .collect();
        let report = mqtt::Report {
            claude_plan: self.saved.plan.clone().filter(|_| self.prefs.claude),
            claude: self.shown_usage(Provider::Claude).0,
            codex: self.codex_limits().map(|(l, _)| (self.codex.plan.clone(), l)),
            copilot: self.copilot_shown().map(|q| (q.plan.clone(), q.limit)),
            ..mqtt::Report::default()
        };
        report.with_sessions(&shown, others, |s| s.cache_expiring(now()), os::now_ms())
    }

    /// Sends the state to the broker when it changed (the core's publisher keeps what went).
    pub(super) fn publish_mqtt(&mut self) {
        let read = self.saved.usage.is_some();
        let (u, _) = self.shown_usage(Provider::Claude);
        // Before the first reading, a limit counts as there: its entity doesn't come and go.
        let providers = mqtt::Providers {
            claude: self.prefs.claude && !matches!(self.problem, Some(FetchError::NotUsed)),
            claude_five_hour: !read || u.five_hour.is_some(),
            claude_fable: !read || u.fable.is_some(),
            codex: self.codex_limits().is_some(),
            copilot: self.copilot_shown().is_some(),
            codex_five_hour: self.codex_limits().is_some_and(|(c, _)| c.five_hour.is_some()),
        };
        let state = match self.mqtt.broker() {
            Some(_) => mqtt::state(&self.mqtt_report(), now()),
            None => serde_json::Value::Null,
        };
        self.mqtt.publish(providers, &state, VERSION);
    }
}
