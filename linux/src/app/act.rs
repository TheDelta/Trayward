//! What the menu's, the flyout's and the windows' clicks do: switches, windows, a session
//! brought to the front; and the settings file, read and saved off the loop.

use super::{
    Action, App, Dot, Duration, Event, Instant, Kind, LocalConnection, Ordering, Path, Popup, Prefs, Request,
    SETTINGS_RETRY, Sound, Status, Way, alerts, autostart, demo, f, files, hooks, keep, launch, now, open_link, os,
    say, sessions, snooze, switch, t, tracking, vscode,
};

impl App {
    pub(super) fn act(&mut self, action: Action) {
        self.changed = true;
        match action {
            Action::Refresh => {
                // Not more often than the usage API takes: a rest between two by hand.
                if self.refresh.by_hand(os::now_ms()) {
                    self.next_fetch = os::steady();
                    self.ask_codex();
                    self.request_snapshot(true);
                }
            }
            Action::Open(id) => self.open(&id),
            Action::Notifications => {
                let before = self.prefs.clone();
                self.prefs.notifications = !self.prefs.notifications;
                // The demo changes nothing of the user's.
                if !demo::active() {
                    self.save_prefs(before);
                }
            }
            Action::Settings => self.open_window("settings"),
            Action::Statistics => self.open_window("statistics"),
            Action::Pair => self.open_window("pair"),
            Action::Live(id) => self.open_live(&id),
            Action::Autostart => {
                let on = !self.autostart;
                // The demo changes nothing of the user's.
                if demo::active() {
                    self.autostart = on;
                } else {
                    self.off_loop(
                        move || autostart::set(on),
                        move |app, done, conn| match done {
                            Ok(()) => app.autostart = on,
                            // Said even with notifications off: it was asked for just now.
                            Err(e) => app.say(
                                conn,
                                Popup::new(t("Start at login couldn't be changed"), e, Sound::Desktop).dot(Dot::Urgent),
                            ),
                        },
                    );
                }
            }
            Action::Hooks => self.set_tracking(),
            Action::Opened => self.seen(),
            Action::Link(url) => open_link(&url),
            Action::SkipUpdate(version) => {
                self.saved.update_skipped = Some(version);
                self.save();
            }
            Action::HideCodexHint => {
                let before = self.prefs.clone();
                self.prefs.codex_hint = false;
                // The demo changes nothing of the user's.
                if !demo::active() {
                    self.save_prefs(before);
                }
            }
            Action::Snooze(minutes) => {
                self.saved.snoozed_until = Some(snooze::until(minutes, now()));
                self.save();
            }
            Action::Resume => {
                self.saved.snoozed_until = None;
                self.save();
            }
            Action::Folder(path) => files::open_folder(&path),
            Action::Popup(id) => {
                if self.popup.0 == id
                    && let Some(action) = self.popup.1.take()
                {
                    self.act(action);
                }
            }
            Action::Quit => self.quit = true,
        }
    }

    /// Does what one of Trayward's windows asked (`App1`, `Web1`).
    pub(super) fn request(&mut self, request: Request) {
        self.changed = true;
        match request {
            Request::LiveLook(id) => self.live.asked(id),
            Request::LiveAnswer(id, number, key) => self.answer_live(&id, number, key.as_deref()),
            Request::Reload => self.reload(),
            Request::Web(ask) => {
                match ask {
                    // Logged once the companion says whether the answer counted.
                    crate::web::Ask::Answer(..) => self.web_log.answering(),
                    // Forgetting the companion clears its log too, as on Windows.
                    crate::web::Ask::ClearLog | crate::web::Ask::Forget => self.clear_web_log(),
                    _ => {}
                }
                let forget = ask == crate::web::Ask::Forget;
                if let Some(web) = &mut self.web {
                    web.ask(ask);
                }
                if forget {
                    // Off at once, so nothing starts it again before the window saved that too
                    // (it also forgets the PIN).
                    self.prefs.web = false;
                    self.prefs.web_send = false;
                    self.prefs.web_answer = false;
                    self.web_pin = None;
                    self.idle.set(self.idle_wanted());
                    self.configure_web();
                }
            }
            Request::CheckUpdate => self.check_update(true),
            Request::Try(kind, title) => {
                // As the settings are now: the window's save may still be on its way to this app.
                self.off_loop(
                    move || {
                        let p = Prefs::load();
                        let (sound, volume) = (p.sound(kind).clone(), p.volume);
                        sound.prepare(kind, volume);
                        (p.popups, sound.sound(kind, volume))
                    },
                    move |app, (popups, sound), conn| {
                        let dot = if kind == Kind::NeedsYou { Dot::NeedsYou } else { Dot::Done };
                        app.show(conn, Popup::new(title, t("This is how it sounds."), sound).dot(dot), popups);
                    },
                );
            }
            Request::Recheck => {
                // The user asked: a locked keyring may be unlocked now, for the tokens too.
                self.read_secrets(true);
                self.forges.poke();
            }
        }
    }

    /// Opens one of the windows (`settings`, `statistics`): `trayward-gtk` shows it, or brings
    /// it to the front when it's open.
    pub(super) fn open_window(&self, which: &str) {
        self.run_windows(vec![which.to_string()]);
    }

    /// The Welcome window, on the first start and after an update from a Trayward without it, or
    /// `asked` for (`--welcome`). Without the windows' program there's none to show: it's kept for
    /// the start that has it. The demo shows it only when asked, and keeps nothing.
    pub(super) fn greet(&mut self, asked: bool) {
        if self.windows.is_none() {
            return;
        }
        let due = trayward_core::welcome::welcome(self.prefs.settings_version);
        if asked || (due.show && !demo::active()) {
            self.open_window("welcome");
        }
        if due.mark && !demo::active() {
            let before = self.prefs.clone();
            self.prefs.settings_version = trayward_core::welcome::SETTINGS_VERSION;
            self.save_prefs(before);
        }
    }

    /// Starts the windows' program with `args` (and `--demo` in the demo).
    pub(super) fn run_windows(&self, mut args: Vec<String>) {
        let Some(program) = self.windows.clone() else { return };
        if demo::active() {
            args.push("--demo".to_string());
        }
        launch(&program, &args.iter().map(String::as_str).collect::<Vec<_>>());
    }

    /// Opens session `id`'s live view (`trayward-gtk live <id>`), or brings it to the front.
    pub(super) fn open_live(&self, id: &str) {
        // An id names a file: only one that is one.
        if trayward_core::live::valid_id(id) {
            self.run_windows(vec!["live".to_string(), id.to_string()]);
        }
    }

    /// Saves the change the menu made to the settings (from `before`: Notifications, the one setting
    /// it changes), off the loop, into the file as it is: what the settings window saved meanwhile
    /// stays. One that wasn't saved is said and put back.
    pub(super) fn save_prefs(&mut self, before: Prefs) {
        let after = self.prefs.clone();
        let undo = before.clone();
        self.settings.saving += 1;
        self.off_loop(
            move || Prefs::save_change(&before, &after),
            move |app, saved, conn| {
                if let Err(e) = saved {
                    app.say(
                        conn,
                        Popup::new(f("The settings couldn't be saved: {0}", &[&e]), "", Sound::Desktop)
                            .dot(Dot::Urgent),
                    );
                    app.prefs.notifications = undo.notifications;
                }
                app.settings.saving -= 1;
                app.reload_if_wanted();
            },
        );
    }

    /// The settings window saved: its settings take effect, and what it switched (Claude Code
    /// hooks, start at login) is read again, off the loop.
    pub(super) fn reload(&mut self) {
        // The demo's settings window changes nothing: there's nothing to read.
        if demo::active() {
            return;
        }
        // The window may have changed the push service: the one known isn't trusted from here on.
        // So may what goes along with a push.
        self.distrust_secrets();
        (self.settings.wanted, self.settings.unread) = (true, true);
        self.reload_if_wanted();
    }

    /// Reads the settings again if that's wanted, one read at a time and none while the menu's
    /// change is being saved: a read overtaken by either would bring older settings back.
    pub(super) fn reload_if_wanted(&mut self) {
        if !self.settings.start_read() {
            return;
        }
        let dir = self.config_dir.clone();
        let hooks_here = self.tracking.is_some();
        let read = self.read_settings;
        self.off_loop(
            move || (read(), hooks_here.then(|| hooks::state(&dir))),
            |app, ((prefs, autostart), hooks), _| {
                if !app.settings.read_is_current() {
                    app.reload_if_wanted();
                    return;
                }
                app.autostart = autostart;
                if let (Some(state), Some(_)) = (hooks, app.tracking) {
                    app.tracking = Some(state);
                }
                app.on_prefs(prefs);
            },
        );
    }

    /// The settings as read again, or why they couldn't be.
    pub(super) fn on_prefs(&mut self, prefs: Result<Prefs, String>) {
        match prefs {
            Ok(prefs) => {
                (self.settings.unread, self.settings.retry) = (false, None);
                self.apply_prefs(prefs);
            }
            // Kept as they are: a file that can't be read now isn't the defaults. Pushes wait until
            // it can: what may be shared, and where it goes, isn't known.
            Err(e) => {
                // (Once, not at each try.)
                if self.settings.retry.is_none() {
                    say(&f("The settings couldn't be read: {0}", &[&e]));
                }
                self.settings.retry = Some(Instant::now() + SETTINGS_RETRY);
            }
        }
    }

    /// Settings that couldn't be read are read again after a while.
    pub(super) fn retry_settings(&mut self) {
        if self.settings.retry.is_some_and(|at| Instant::now() >= at) && !self.settings.reading {
            self.settings.wanted = true;
            self.reload_if_wanted();
        }
    }

    /// The settings as read again take effect.
    pub(super) fn apply_prefs(&mut self, prefs: Prefs) {
        self.save_ended_weeks();
        let before = std::mem::replace(&mut self.prefs, prefs);
        let gpg_was = before.gpg_timer;
        self.mail.set(&before, &self.prefs);
        self.own.set(&before, &self.prefs);
        trayward_core::i18n::set(self.prefs.language.choice());
        keep::set_enabled(self.prefs.keep_stats);
        // Switched off (the settings window asked first, and deleted what was kept): what was
        // kept since goes too.
        if before.keep_stats && !self.prefs.keep_stats {
            std::thread::spawn(|| keep::delete_all().unwrap_or_else(|e| say(&e)));
        }
        self.prepare_sounds();
        if self.prefs.codex != before.codex {
            self.codex_free_held = alerts::Held::default();
        }
        if self.prefs.claude != before.claude {
            self.claude_switched();
        } else if self.prefs.gpg_timer != gpg_was {
            // The GPG key timer switched: looked at now, not at its next turn.
            self.request_snapshot(true);
        }
        self.read_secrets(false);
        self.configure_mqtt();
        self.readers.set(&self.prefs);
        self.forges.on.store(self.prefs.forge, Ordering::Relaxed);
        self.monitor_on.store(self.prefs.monitor.bits(), Ordering::Relaxed);
        if self.prefs.monitor.bits() == 0 {
            self.monitor = None;
        }
        self.idle.set(self.idle_wanted());
        self.configure_web();
        // A shorter interval: the next refresh comes sooner. Only then: another setting changed
        // mustn't cut short the wait the server asked for (a rate limit).
        if self.prefs.interval_secs < before.interval_secs {
            let soonest = os::steady() + Duration::from_secs(u64::from(self.prefs.interval_secs));
            self.next_fetch = self.next_fetch.min(soonest);
        }
    }

    /// Writes the files of the chosen sounds that are Trayward's own, on a thread.
    pub(super) fn prepare_sounds(&self) {
        let p = self.prefs.clone();
        std::thread::spawn(move || {
            for kind in [Kind::NeedsYou, Kind::Done, Kind::Cache] {
                p.sound(kind).prepare(kind, p.volume);
            }
        });
    }

    /// The menu was opened: the sessions that are done count as seen.
    pub(super) fn seen(&mut self) {
        let at = os::now_ms();
        let done: Vec<String> =
            self.saved.sessions.iter().filter(|s| s.status == Status::Done).map(|s| s.id.clone()).collect();
        let mut changed = false;
        for id in done {
            changed |= self.saved.sessions.mark_seen(&id, at);
        }
        if changed {
            self.save();
        }
    }

    /// How a session's window is brought to the front now: the desktop's way, else the GNOME
    /// Shell extension's while it runs (not in the demo).
    pub(super) fn way(&self) -> Option<Way> {
        self.switch.or((self.shell && !demo::active()).then_some(Way::Shell))
    }

    /// Whether a session in VS Code's extension opens there (not in the demo, whose folders are
    /// made up).
    pub(super) fn opens_in_vscode(&self, s: &sessions::Session) -> bool {
        self.code.is_some() && s.in_vscode() && !s.cwd.is_empty() && !demo::active()
    }

    /// Switches to a session: its window to the front.
    pub(super) fn open(&mut self, id: &str) {
        let Some(s) = self.saved.sessions.get(id) else { return };
        if self.opens_in_vscode(s) {
            self.open_in_vscode(id);
        } else if let (Some(way), Some(pid)) = (self.way(), s.claude_pid) {
            switch::raise_soon(way, pid);
            if self.saved.sessions.mark_seen(id, os::now_ms()) {
                self.save();
            }
        }
    }

    /// Opens a session's folder in VS Code (its workspace's, if a window has it open), which
    /// brings that window to the front.
    pub(super) fn open_in_vscode(&mut self, id: &str) {
        let (Some(code), Some(s)) = (self.code.clone(), self.saved.sessions.get(id)) else { return };
        let (dir, cwd, id) = (self.config_dir.clone(), s.cwd.clone(), id.to_string());
        // VS Code's lock files are read off the loop.
        self.off_loop(
            move || {
                let locks = vscode::read_locks(&dir, true);
                let folder = vscode::workspace_folder(&locks, &cwd).unwrap_or(cwd);
                // A whole path, never one that `code` could take for an option.
                let whole = Path::new(&folder).is_absolute();
                if whole {
                    // `code` hands the folder to the running VS Code and ends, or starts VS Code.
                    launch(&code, &[&folder]);
                }
                whole
            },
            move |app, opened, _| {
                if opened && app.saved.sessions.mark_seen(&id, os::now_ms()) {
                    app.save();
                }
            },
        );
    }

    /// Claude Code hooks on or off: Trayward's hooks in Claude Code's settings, added or removed.
    pub(super) fn set_tracking(&mut self) {
        let Some(state) = self.tracking else { return };
        let on = state != tracking::State::On;
        let dir = self.config_dir.clone();
        // Claude Code's settings are read and written (and synced to the disk) off the loop.
        self.off_loop(
            move || {
                let set = crate::program::tray().and_then(|tray| tracking::set_for(&dir, on, &tray));
                (set, hooks::state(&dir))
            },
            |app, (set, now), conn| {
                if let Err(e) = set {
                    // Said even with notifications off: it was asked for just now.
                    app.say(
                        conn,
                        Popup::new(t("Couldn't change the Claude Code hooks"), e, Sound::Desktop).dot(Dot::Urgent),
                    );
                }
                if app.tracking.is_some() {
                    app.tracking = Some(now);
                }
            },
        );
    }

    /// While live views are open and their sessions wait for the user in a terminal keys reach:
    /// the dialog there, read on a thread of its own now and then (the core's rules), for each.
    pub(super) fn look_live(&mut self) {
        for id in self.live.following() {
            let Some(s) = self.saved.sessions.get(&id) else { continue };
            let waits = s.status == Status::NeedsInput;
            let place = crate::send::place(s).filter(|p| self.sending.reach.reachable(*p));
            let pressing = self.sending.pressing(&id);
            let Some(started) = self.live.start_look(&id, waits && place.is_some(), pressing) else { continue };
            let Some(place) = place else { continue };
            let events = self.events.clone();
            std::thread::spawn(move || {
                let dialog = crate::send::look(place).map(Box::new);
                let _ = events.send(Event::LiveDialog(id, dialog, started));
            });
        }
    }

    /// Option `number` of session `id`'s dialog, picked in its live view under the dialog keyed
    /// `shown`: its key is pressed if that dialog is still the one read; a notification says when
    /// it couldn't be.
    pub(super) fn answer_live(&mut self, id: &str, number: u32, shown: Option<&str>) {
        let place =
            self.saved.sessions.get(id).and_then(crate::send::place).filter(|p| self.sending.reach.reachable(*p));
        let pick = self.live.pick(id, number, shown, place.is_some(), self.sending.pressing(id));
        let (trayward_core::terminal::live::Pick::Press(answer), Some(place)) = (pick, place) else { return };
        self.sending.press(id);
        let (events, id) = (self.events.clone(), id.to_string());
        std::thread::spawn(move || {
            let typed = crate::send::answer(place, &answer);
            let _ = events.send(Event::LiveAnswered(Box::new((id, answer.label, typed))));
        });
    }

    /// A session found in a terminal keys can't go into, for a reason worth knowing (GNU screen
    /// 4, a terminal whose program isn't installed): said once, on the PC, as the phone only
    /// shows that it can't type there.
    pub(super) fn say_refused(&mut self, conn: &LocalConnection) {
        for (place, why) in self.sending.reach.refused() {
            let session = self.saved.sessions.iter().find(|s| crate::send::place(s) == Some(place));
            let name = session.map(sessions::Session::display_name).unwrap_or_default();
            self.say(conn, Popup::new(f("Phones can't type into {0}", &[&name]), why, Sound::Silent).dot(Dot::Urgent));
        }
    }
}
