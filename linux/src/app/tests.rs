//! Tests of what the app does with its events, on a bus of their own (`test_bus.rs`).

use super::*;
use crate::prefs::TopBar;
use crate::test_bus::{Bus, Calls, Dir, Service, notifications, wait};
use std::cell::RefCell;
use std::rc::Rc;
use trayward_core::forge::{Branch, Change, Checks};

/// An app as the program has one, but reading and writing nothing of the user's: its folders
/// are the test's, no reader runs, and its notifications go to a stand-in on a bus of its own.
struct Test {
    app: App,
    events: Receiver<Event>,
    collector: Receiver<collector::Request>,
    mqtt: Receiver<mqtt::Command>,
    conn: LocalConnection,
    shown: Calls,
    /// The pushes that would have gone to the push service.
    pushed: Rc<RefCell<Vec<Pushed>>>,
    _desktop: Service,
    _bus: Bus,
    _dir: Dir,
}

impl Test {
    /// None where there's no `dbus-daemon` (CI has one).
    fn new(prefs: Prefs) -> Option<Test> {
        let bus = Bus::start()?;
        let (desktop, shown) = notifications(&bus);
        let dir = Dir::new("app");
        let (events, received) = channel();
        let (collector, requests) = channel();
        let (mqtt, commands) = channel();
        let pushed: Rc<RefCell<Vec<Pushed>>> = Rc::default();
        let sent = pushed.clone();
        let flag = || Arc::new(AtomicBool::new(false));
        let (mail, own) = (files::Mail::new(&prefs), files::Own::new(&prefs));
        let mut app = App::of(Parts {
            // A folder that isn't there: Claude Code isn't used here, nothing is asked online.
            config_dir: dir.path().join("claude"),
            saved: store::Saved::default(),
            prefs,
            autostart: false,
            collector,
            code: None,
            windows: None,
            switch: None,
            // Nothing of VS Code's on this PC is read.
            archived: || None,
            ask_update: |_| Ok(None),
            read_settings: || (Ok(Prefs::default()), false),
            keyring: false,
            // No test sends a push anywhere.
            send_push: Box::new(move |p| sent.borrow_mut().push(p)),
            mqtt: mqtt::Publisher::new(mqtt),
            readers: Readers {
                codex: flag(),
                codex_ask: Default::default(),
                codex_heard: Default::default(),
                copilot: flag(),
                quota: flag(),
                poke: flag(),
            },
            web: None,
            forges: Forges {
                on: flag(),
                poke: Arc::new(AtomicU64::new(0)),
                folders: Arc::default(),
                last: forge::Snapshot::default(),
            },
            monitor_on: Arc::default(),
            mail,
            own,
            events,
        });
        // Long enough ago that what comes is news.
        app.started = Instant::now().checked_sub(alerts::STARTUP_QUIET * 2).unwrap();
        app.sessions_read = true;
        app.changed = false;
        Some(Test {
            app,
            events: received,
            collector: requests,
            mqtt: commands,
            conn: bus.local(),
            shown,
            pushed,
            _desktop: desktop,
            _bus: bus,
            _dir: dir,
        })
    }

    /// The notifications' summaries shown so far (waiting a moment for them).
    fn shown(&self, count: usize) -> Vec<String> {
        self.conn.channel().flush();
        wait(|| self.shown.lock().unwrap().len() >= count);
        self.shown.lock().unwrap().iter().map(|(_, args)| args.clone()).collect()
    }

    /// What was pushed since the last look: each one's text, and the reply that went along.
    fn pushed(&self) -> Vec<(String, Option<String>)> {
        self.pushed.take().into_iter().map(|p| (p.line, p.reply)).collect()
    }

    /// A hook's event for session `id`.
    fn hook(&mut self, id: &str, event: &str, kind: Option<&str>) {
        let m = HookMessage {
            event: event.into(),
            session_id: id.into(),
            cwd: format!("/home/me/{id}"),
            at_ms: os::now_ms(),
            notification_type: kind.map(str::to_string),
            title: Some(format!("Work on {id}")),
            ..HookMessage::default()
        };
        self.app.handle(Event::Hook(Box::new(m)), &self.conn);
    }
}

fn change(number: u64, state: forge::State, checks: Option<Checks>) -> Change {
    Change {
        forge: forge::Forge::GitLab,
        number,
        title: "Fix the login".into(),
        url: format!("https://gitlab.example/shop/-/merge_requests/{number}"),
        project: "team/shop".into(),
        state,
        draft: false,
        checks,
        checks_at: 0,
        updated: 0,
        branch: "fix-login".into(),
    }
}

/// A push service nobody has: its address leads nowhere, whatever sent there.
fn service(topic: &str) -> Option<push::Config> {
    push::Config::from_address(&format!("https://ntfy.example.invalid/{topic}"))
}

/// What Codex reports of its limits now.
fn codex_says(weekly: f64, resets_at: i64) -> codex::Snapshot {
    let weekly = Some(usage::Limit { used: weekly, resets_at: Some(resets_at) });
    let limits = codex::Limits { five_hour: None, weekly, at: now() };
    codex::Snapshot { limits: Some(limits), plan: Some("Plus".into()), ..Default::default() }
}

fn other(id: &str, status: Status) -> codex::Session {
    codex::Session {
        id: id.into(),
        cwd: format!("/home/me/{id}"),
        title: "Tidy up".into(),
        status,
        since: 0,
        model: Some("gpt".into()),
        context_tokens: 0,
        cache_until: None,
        reply: None,
    }
}

#[test]
fn sessions_that_change_are_announced_with_one_sound() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.hook("a", "UserPromptSubmit", None);
    t.hook("b", "UserPromptSubmit", None);
    assert!(t.shown(0).is_empty(), "working is no news");
    t.hook("a", "Notification", Some("permission_prompt"));
    t.hook("b", "Stop", None);
    let shown = t.shown(2);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown[0].contains("needs you") && shown[0].contains("message-new-instant"), "{}", shown[0]);
    assert!(shown[1].contains("is done"), "{}", shown[1]);
    // The menu: the one that needs you first.
    let view = t.app.view();
    let text = format!("{:?}", view.menu);
    assert!(text.find("Needs you").unwrap_or(usize::MAX) < text.find("Done").unwrap_or(0), "{text}");
    // Opening the menu counts the done one as seen; nothing to open it with here.
    t.app.act(Action::Opened);
    t.app.act(Action::Open("a".into()));
    assert!(t.app.saved.sessions.get("b").is_some());
    // With notifications off, nothing shows.
    t.app.prefs.notifications = false;
    t.hook("a", "Stop", None);
    assert_eq!(t.shown(3).len(), 2);
}

/// Without the windows' program there's no Welcome to show: it's kept for the start that has it.
#[test]
fn welcome_waits_for_the_windows_program() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.app.greet(true);
    assert_eq!(t.app.prefs.settings_version, 0);
    // Seen already: nothing is kept again.
    t.app.windows = Some(PathBuf::from("/bin/true"));
    t.app.prefs.settings_version = trayward_core::welcome::SETTINGS_VERSION;
    t.app.greet(false);
    assert_eq!(t.app.settings.saving, 0);
}

#[test]
fn the_other_agents_sessions_show_and_are_announced() {
    let prefs = Prefs { codex: true, copilot: true, copilot_limit: true, ..Prefs::default() };
    let Some(mut t) = Test::new(prefs) else { return };
    let snap = codex::Snapshot { sessions: vec![other("c1", Status::Working)], ..Default::default() };
    t.app.handle(Event::Codex(Box::new(snap)), &t.conn);
    let snap = codex::Snapshot { sessions: vec![other("c1", Status::NeedsInput)], ..Default::default() };
    t.app.handle(Event::Codex(Box::new(snap)), &t.conn);
    t.app.handle(Event::Copilot(vec![other("p1", Status::Working)]), &t.conn);
    t.app.handle(Event::Copilot(vec![other("p1", Status::Done)]), &t.conn);
    let shown = t.shown(2);
    assert!(shown[0].contains("Codex in c1 needs you"), "{shown:?}");
    assert!(shown[1].contains("Copilot in p1 is done"), "{shown:?}");
    let view = format!("{:?}", t.app.view().menu);
    assert!(view.contains("Codex · c1") && view.contains("Copilot · p1"), "{view}");
    let status = t.app.web_status();
    let ids: Vec<&str> = status.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["c1", "p1"], "in the menu's order");
    let report = t.app.mqtt_report();
    assert_eq!(report.counts, [1, 0, 0], "done ones of other agents aren't counted");
    assert_eq!(t.app.forge_folders(), ["/home/me/c1", "/home/me/p1"]);
    // Copilot's limit: kept when asked, and warned about near its end.
    let limit = usage::Limit { used: 97.0, resets_at: Some(now() + 86_400) };
    let quota = copilot::Quota {
        kind: copilot::Kind::Premium,
        limit,
        remaining: 9.0,
        entitlement: 300.0,
        plan: Some("Pro".into()),
        at: now(),
    };
    t.app.handle(Event::CopilotQuota(Ok(Some(quota))), &t.conn);
    t.app.handle(Event::CopilotQuota(Err("gh isn't there".into())), &t.conn);
    assert!(t.app.copilot_quota.is_some(), "a failed answer keeps the last");
    assert_eq!(t.app.other_limits().len(), 1);
    assert!(t.shown(3).len() >= 3, "the limit's warning");
    // Switched off, they're gone from the menu.
    t.app.prefs.codex = false;
    t.app.prefs.copilot = false;
    assert!(t.app.other_limits().is_empty() && t.app.other_sessions().next().is_none());
}

#[test]
fn a_reading_of_the_usage_warns_and_one_that_failed_says_why() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    let weekly = usage::Limit { used: 96.0, resets_at: Some(now() + 3 * 86_400) };
    let five = usage::Limit { used: 20.0, resets_at: Some(now() + 3600) };
    let u = Usage { five_hour: Some(five), weekly: Some(weekly), fable: None };
    t.app.handle(Event::Fetched(Ok(u), refresh::Plan::Asked(Some("Max".into()))), &t.conn);
    assert_eq!(t.app.saved.usage, Some(u));
    assert!(!t.shown(1).is_empty(), "the weekly limit's warning");
    let status = t.app.web_status();
    assert_eq!(status.limits[0].rows.len(), 2);
    // At 96 % the top bar counts down to the reset (from 95 % on by default), unless that's off.
    let label = t.app.view().label;
    assert!(label.starts_with("20% ") && !label.contains("96"), "{label}");
    t.app.prefs.countdown_at = 0;
    assert_eq!(t.app.view().label, "20% 96%");
    t.app.publish_mqtt();
    // A failed reading keeps the numbers and says why.
    t.app.handle(Event::Fetched(Err(FetchError::BadResponse), refresh::Plan::NotAsked), &t.conn);
    assert!(t.app.problem.is_some() && t.app.saved.usage.is_some());
    // Claude Code not used here: nothing to show.
    t.app.handle(Event::Fetched(Err(FetchError::NotUsed), refresh::Plan::NotAsked), &t.conn);
    assert_eq!(t.app.saved.usage, None);
    assert!(t.app.web_status().limits.is_empty());
    // The next reading: asked on a thread, in a folder that isn't there (nothing online).
    t.app.next_fetch = os::steady();
    t.app.tick(&t.conn);
    assert!(t.app.fetching);
    // The tick asks other readers too: their answers may come first.
    let until = Instant::now() + Duration::from_secs(5);
    let (read, plan) = loop {
        let event = t.events.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap();
        if let Event::Fetched(read, plan) = event {
            break (read, plan);
        }
    };
    assert_eq!((&read, &plan), (&Err(FetchError::NotUsed), &refresh::Plan::NotAsked));
    t.app.handle(Event::Fetched(read, plan), &t.conn);
    assert!(!t.app.fetching);
    assert!(t.collector.try_iter().count() >= 1, "the sessions were asked for too");
}

#[test]
fn a_weekly_window_that_ended_is_kept_with_its_days() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    // Readings of last week's window, which reset an hour ago.
    let ended = now() - 3600;
    let sample = |at: i64, used: f64| forecast::Sample { at, used, resets_at: Some(ended), plan: None };
    t.app.saved.history = vec![sample(ended - 6 * 86_400, 10.0), sample(ended - 7200, 70.0)];
    let weekly = usage::Limit { used: 2.0, resets_at: Some(ended + forecast::WEEK) };
    let u = Usage { five_hour: None, weekly: Some(weekly), fable: None };
    t.app.handle(Event::Fetched(Ok(u), refresh::Plan::NotAsked), &t.conn);
    assert_eq!(t.app.saved.limit_weeks.len(), 1);
    assert_eq!((t.app.saved.limit_weeks[0].resets_at, t.app.saved.limit_weeks[0].used), (ended, 70.0));
    // Once only.
    t.app.handle(Event::Fetched(Ok(u), refresh::Plan::NotAsked), &t.conn);
    assert_eq!(t.app.saved.limit_weeks.len(), 1);
}

/// A read of the settings overtaken by the menu's save, or by a later change, isn't taken.
#[test]
fn older_settings_never_come_back() {
    let mut file = SettingsFile { wanted: true, ..SettingsFile::default() };
    assert!(file.start_read() && !file.start_read(), "one at a time");
    assert!(file.read_is_current());
    // The menu changes a setting while they're read.
    file.wanted = true;
    assert!(file.start_read());
    file.saving = 1;
    assert!(!file.read_is_current() && !file.start_read(), "not before it's saved");
    file.saving = 0;
    assert!(file.start_read());
    // Saved again in the window meanwhile.
    file.wanted = true;
    assert!(!file.read_is_current() && file.start_read() && file.read_is_current());
    assert!(!file.start_read(), "nothing more to read");
}

/// A shorter interval brings the next refresh forward; another setting doesn't.
#[test]
fn only_a_shorter_interval_refreshes_sooner() {
    let Some(mut t) = Test::new(Prefs { interval_secs: 600, ..Prefs::default() }) else { return };
    let asked = os::steady() + Duration::from_secs(3600);
    t.app.next_fetch = asked;
    t.app.apply_prefs(Prefs { interval_secs: 600, notifications: false, ..Prefs::default() });
    assert_eq!(t.app.next_fetch, asked);
    t.app.apply_prefs(Prefs { interval_secs: 900, ..Prefs::default() });
    assert_eq!(t.app.next_fetch, asked, "a longer one waits as it was");
    t.app.apply_prefs(Prefs { interval_secs: 120, ..Prefs::default() });
    assert!(t.app.next_fetch <= os::steady() + Duration::from_secs(120));
}

/// Away: a session that's done goes to the phone, with its last reply once its transcript has
/// been read past the change; at the PC, nothing does.
#[test]
fn a_push_waits_for_the_last_reply() {
    let prefs = Prefs { away: true, away_reply: true, away_done: true, ..Prefs::default() };
    let Some(mut t) = Test::new(prefs) else { return };
    t.app.push = service("a-topic");
    // One that asks nothing: the test says how long nobody used the PC.
    t.app.idle = idle::Watch::spawn();
    assert!(t.app.push.is_some());
    t.app.idle.set_secs(Some(5));
    t.app.push_away("shop is done", away::Kind::Done, away::Words::Of("a"));
    assert!(t.app.away.is_empty(), "the user is here");
    t.app.idle.set_secs(Some(3600));
    t.app.push_away("shop is done", away::Kind::Done, away::Words::Of("a"));
    assert!(!t.app.away.is_empty());
    // Switched off while it waited: dropped.
    t.app.prefs.away = false;
    t.app.send_away(None);
    assert!(t.app.away.is_empty());
    assert_eq!(t.pushed(), [], "nothing went");
    // Still on: it goes once the transcript is read past the change, with the last reply.
    t.app.prefs.away = true;
    t.hook("a", "UserPromptSubmit", None);
    let mut stats = t.app.saved.sessions.get("a").unwrap().stats.clone();
    stats.last_reply = Some("All green.".into());
    t.app.saved.sessions.set_stats("a", stats);
    t.app.push_away("a is done", away::Kind::Done, away::Words::Of("a"));
    assert_eq!(t.pushed(), []);
    t.app.send_away(Some(i64::MAX));
    assert_eq!(t.pushed(), [("a is done ✅".to_string(), Some("All green.".to_string()))]);
    // Codex's reply came with the change: at once. Replies switched off: without.
    t.app.push_away("b is done", away::Kind::Done, away::Words::Read("Tidied."));
    t.app.prefs.away_reply = false;
    t.app.push_away("b is done", away::Kind::Done, away::Words::Read("Tidied."));
    let line = "b is done ✅".to_string();
    assert_eq!(t.pushed(), [(line.clone(), Some("Tidied.".to_string())), (line, None)]);
}

/// The settings can't be read for long: what waits is dropped once it's old news, and only so
/// many wait at all.
#[test]
fn waiting_pushes_never_pile_up() {
    let prefs = Prefs { away: true, away_reply: true, ..Prefs::default() };
    let Some(mut t) = Test::new(prefs) else { return };
    t.app.push = service("mine");
    t.app.idle = idle::Watch::spawn();
    t.app.idle.set_secs(Some(3600));
    // More than that wait for their session's reply already: the newest stay once nothing is known.
    for _ in 0..60 {
        t.app.push_away("a needs you", away::Kind::NeedsYou, away::Words::Of("a"));
    }
    assert_eq!(t.app.away.len(), 60);
    t.app.distrust_secrets();
    assert_eq!((t.app.held.iter().count(), t.app.away.len()), (0, 50));
    t.app.secrets_pending = false;
    t.app.away = away::Waiting::default();
    // Some wait for their session's reply from before that: they count too, and go first.
    for _ in 0..30 {
        t.app.push_away("a needs you", away::Kind::NeedsYou, away::Words::Of("a"));
    }
    t.app.settings.unread = true;
    for n in 0..60 {
        t.app.push_away(&format!("{n} needs you"), away::Kind::NeedsYou, away::Words::None);
        let waiting = (t.app.held.iter().count(), t.app.away.len());
        let held = (n + 1).min(50);
        assert_eq!(waiting, (held, 30.min(50 - held)));
    }
    let at = os::now_ms();
    t.app.forget_old_pushes(at + news::PUSH_WAIT_MS - 60_000);
    assert_eq!(t.app.held.iter().count(), 50, "the newest");
    // Readable again in time: they go, the oldest kept first.
    t.app.settings.unread = false;
    t.app.push_held();
    let sent = t.pushed();
    assert_eq!((sent.len(), sent[0].0.as_str(), sent[49].0.as_str()), (50, "10 needs you ✋", "59 needs you ✋"));
    // Half an hour and more: nothing of it goes, late.
    t.app.push_away("a needs you", away::Kind::NeedsYou, away::Words::Of("a"));
    t.app.settings.unread = true;
    t.app.push_away("b needs you", away::Kind::NeedsYou, away::Words::None);
    t.app.forget_old_pushes(os::now_ms() + news::PUSH_WAIT_MS + 1000);
    assert!(t.app.held.iter().next().is_none() && t.app.away.is_empty());
    t.app.settings.unread = false;
    t.app.push_held();
    assert_eq!(t.pushed(), []);
}

/// After a settings change the push service is read again: until the last reading's answer is
/// there, no push goes to the one from before, and an overtaken answer changes nothing.
#[test]
fn pushes_wait_for_the_push_service() {
    let prefs = Prefs { away: true, away_reply: true, away_done: true, away_cache: true, ..Prefs::default() };
    let Some(mut t) = Test::new(prefs.clone()) else { return };
    let answer = |push| Box::new(Secrets { push, ..Secrets::default() });
    t.app.push = service("old");
    t.app.idle = idle::Watch::spawn();
    t.app.idle.set_secs(Some(3600));
    t.app.push_away("shop is done", away::Kind::Done, away::Words::Of("a"));
    // Two changes, one right after the other.
    t.app.apply_prefs(prefs.clone());
    let first = t.app.secrets_asked;
    t.app.apply_prefs(prefs);
    // (A watch of its own: the one before now asks the desktop, which says nothing here.)
    t.app.idle = idle::Watch::spawn();
    t.app.idle.set_secs(Some(3600));
    // Neither its transcript read nor the time up sends the one that waits for its reply.
    t.app.send_away(Some(i64::MAX));
    t.app.send_away(None);
    assert!(!t.app.away.is_empty());
    // What comes now waits too, with the words it had.
    t.app.push_away("x needs you", away::Kind::NeedsYou, away::Words::Of("x"));
    t.app.push_away("y needs you", away::Kind::NeedsYou, away::Words::Read("Which one?"));
    t.app.push_away("z: cache expires", away::Kind::Cache, away::Words::None);
    let words: Vec<_> = t.app.held.iter().map(news::Held::words).collect();
    assert_eq!(words, [away::Words::Of("x"), away::Words::Read("Which one?"), away::Words::None]);
    t.app.handle(Event::Secrets(first, answer(service("old"))), &t.conn);
    assert!(t.app.secrets_pending && t.app.held.iter().count() == 3, "overtaken");
    // The service was removed meanwhile: nothing goes anywhere.
    t.app.handle(Event::Secrets(first + 1, answer(None)), &t.conn);
    assert!(!t.app.secrets_pending && t.app.push.is_none() && t.app.held.iter().next().is_none());
    t.app.send_away(Some(i64::MAX));
    assert!(t.app.away.is_empty());
    // And the overtaken answer, come late, doesn't bring the old one back.
    t.app.handle(Event::Secrets(first, answer(service("old"))), &t.conn);
    assert!(t.app.push.is_none());
    assert_eq!(t.pushed(), [], "nothing went to the old one");
    // Known again: what comes goes to the one from then on.
    t.app.handle(Event::Secrets(first + 1, answer(service("new"))), &t.conn);
    // (A watch of its own: the one before now asks the desktop, which says nothing here.)
    t.app.idle = idle::Watch::spawn();
    t.app.idle.set_secs(Some(3600));
    t.app.push_away("y needs you", away::Kind::NeedsYou, away::Words::None);
    assert_eq!(t.pushed.take().into_iter().map(|p| Some(p.config)).collect::<Vec<_>>(), [service("new")]);
}

/// From the moment the settings window says it saved, also while the settings are still being read
/// and when that fails: no push goes to the service from before.
#[test]
fn pushes_wait_from_the_reload_on() {
    let prefs = Prefs { away: true, away_reply: true, away_done: true, ..Prefs::default() };
    let Some(mut t) = Test::new(prefs.clone()) else { return };
    let answer = |push| Box::new(Secrets { push, ..Secrets::default() });
    t.app.push = service("old");
    t.app.idle = idle::Watch::spawn();
    t.app.idle.set_secs(Some(3600));
    t.app.push_away("shop is done", away::Kind::Done, away::Words::Of("a"));
    let before = t.app.secrets_asked;
    t.app.reload();
    t.app.send_away(Some(i64::MAX));
    t.app.push_away("x needs you", away::Kind::NeedsYou, away::Words::None);
    assert!(!t.app.away.is_empty() && t.app.held.iter().count() == 1);
    // A reading from before the reload comes back: overtaken.
    t.app.handle(Event::Secrets(before, answer(service("old"))), &t.conn);
    assert!(t.app.secrets_pending);
    // The settings can't be read: whether replies may still go isn't known, also once the keyring
    // (asked by Recheck) says where to.
    t.app.settings.reading = false;
    t.app.on_prefs(Err("denied".into()));
    t.app.read_secrets(true);
    t.app.handle(Event::Secrets(t.app.secrets_asked, answer(service("old"))), &t.conn);
    t.app.send_away(Some(i64::MAX));
    assert!(!t.app.secrets_pending && !t.app.away.is_empty() && t.app.held.iter().count() == 1);
    // Tried again after a while, not at once.
    t.app.retry_settings();
    assert!(!t.app.settings.reading);
    t.app.settings.retry = Some(Instant::now());
    t.app.retry_settings();
    assert!(t.app.settings.reading && t.app.settings.unread);
    // Read: away mode was switched off, so what waited is dropped.
    t.app.on_prefs(Ok(Prefs { away: false, ..prefs }));
    t.app.handle(Event::Secrets(t.app.secrets_asked, answer(service("old"))), &t.conn);
    assert!(!t.app.settings.unread && t.app.settings.retry.is_none());
    assert!(t.app.away.is_empty() && t.app.held.iter().next().is_none());
    assert_eq!(t.pushed(), []);
}

#[test]
fn a_limit_free_again_and_the_week_are_told() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    // Nearly used up and warned about, then reset.
    let weekly = usage::Limit { used: 99.0, resets_at: Some(now() + 3 * 86_400) };
    let u = Usage { five_hour: None, weekly: Some(weekly), fable: None };
    t.app.handle(Event::Fetched(Ok(u), refresh::Plan::NotAsked), &t.conn);
    let warned = t.shown(1).len();
    let reset = usage::Limit { used: 99.0, resets_at: Some(now() - 1) };
    t.app.saved.usage = Some(Usage { weekly: Some(reset), ..u });
    t.app.next_fetch = os::steady() + Duration::from_secs(600);
    t.app.announce_freed(&t.conn);
    assert!(t.shown(warned + 1).len() > warned, "free again");
    assert!(t.app.next_fetch <= os::steady(), "then fresh numbers");
    let week = alerts::Week { prompts: 12, sessions: 3, ..alerts::Week::default() };
    t.app.week_pending = Some(0);
    t.app.handle(Event::Week(1_700_000_000, Box::new(week)), &t.conn);
    assert_eq!(t.app.saved.summary_week, Some(1_700_000_000));
    assert_eq!(t.app.week_pending, None);
    assert!(t.shown(warned + 2).len() > warned + 1, "last week's summary");
}

#[test]
fn a_waiting_sessions_cache_is_warned_about_once() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.hook("a", "UserPromptSubmit", None);
    t.hook("a", "Notification", Some("permission_prompt"));
    let before = t.shown(1).len();
    let mut stats = t.app.saved.sessions.get("a").unwrap().stats.clone();
    stats.cache_expires_at = Some(now() + 300);
    t.app.saved.sessions.set_stats("a", stats);
    t.app.warn_caches(&t.conn);
    t.app.warn_caches(&t.conn);
    let shown = t.shown(before + 2);
    assert_eq!(shown.len(), before + 1, "{shown:?}");
    assert!(shown[before].contains("cache expires in 5m"), "{}", shown[before]);
    // Codex's too, by whose it is; not while it works.
    let cached = |id: &str, status| codex::Session { cache_until: Some(now() + 240), ..other(id, status) };
    t.app.codex.sessions = vec![cached("busy", Status::Working), cached("shop", Status::Done)];
    t.app.warn_caches(&t.conn);
    t.app.warn_caches(&t.conn);
    let shown = t.shown(before + 3);
    assert_eq!(shown.len(), before + 2, "{shown:?}");
    assert!(shown[before + 1].contains("Codex · shop: cache expires in 4m"), "{}", shown[before + 1]);
}

#[test]
fn merge_requests_show_in_the_menu_and_by_their_sessions() {
    let prefs = Prefs { forge: true, ..Prefs::default() };
    let Some(mut t) = Test::new(prefs) else { return };
    t.hook("a", "UserPromptSubmit", None);
    let mut snap = forge::Snapshot::default();
    let branch = Branch {
        name: "fix-login".into(),
        change: Some(change(42, forge::State::Open, None)),
        checks: Some(Checks::Failed),
        checks_at: 0,
    };
    snap.sessions.insert("/home/me/a".into(), branch);
    snap.mine.push(change(42, forge::State::Open, Some(Checks::Failed)));
    t.app.handle(Event::Forge(Box::new(snap.clone())), &t.conn);
    let line = t.app.branch_line("/home/me/a", "Work on a").unwrap();
    assert!(line.contains("!42"), "{line}");
    assert!(format!("{:?}", t.app.view().menu).contains("!42"));
    // Merged: said in a notification, unless that's switched off (it is here: nothing opens).
    t.app.prefs.forge_notify = false;
    let mut merged = snap.clone();
    merged.mine[0].state = forge::State::Merged;
    t.app.on_forge(merged.clone(), &t.conn);
    assert_eq!(t.app.forges.last, merged);
    // The window's state: each tool and the line above them.
    let state = t.app.window_state();
    assert_eq!(state.forge.tools.len(), 2);
    assert!(state.dialogs.is_empty());
    // Off: no branch lines, no requests in the menu.
    t.app.prefs.forge = false;
    assert_eq!(t.app.branch_line("/home/me/a", "Work on a"), None);
    // The folders go to the reader once, sorted and without repeats; the same again asks nothing.
    t.app.forges.set_folders(vec!["/b".into(), String::new(), "/a".into(), "/b".into()]);
    t.app.forges.set_folders(vec!["/a".into(), "/b".into()]);
    assert_eq!(*t.app.forges.folders.lock().unwrap(), ["/a", "/b"]);
    assert_eq!(t.app.forges.poke.load(Ordering::Relaxed), 1);
    t.app.request(Request::Recheck);
    assert_eq!(t.app.forges.poke.load(Ordering::Relaxed), 2);
}

#[test]
fn the_menus_clicks_do_what_they_say() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.app.act(Action::Refresh);
    assert!(t.collector.try_recv().is_ok_and(|r| r.force), "read now");
    // No windows' program, no tracking, no web companion: nothing happens, nothing breaks.
    for action in [
        Action::Settings,
        Action::Statistics,
        Action::Pair,
        Action::Live("a".into()),
        Action::Live("../x".into()),
        Action::Hooks,
        Action::Link("http://example.org".into()),
    ] {
        t.app.act(action);
    }
    for request in
        [Request::Web(crate::web::Ask::Pair), Request::LiveLook("a".into()), Request::LiveAnswer("a".into(), 1, None)]
    {
        t.app.request(request);
    }
    assert_eq!(t.app.live.following(), ["a"]);
    // The live view's session waits in no tmux: nothing is read or pressed.
    t.hook("a", "Notification", Some("permission_prompt"));
    t.app.look_live();
    assert!(t.events.try_recv().is_err());
    let dialog = trayward_core::web::screen::Dialog {
        options: vec![trayward_core::web::screen::Choice { number: 1, label: "Yes".into(), typed: false }],
        ..Default::default()
    };
    t.app.handle(Event::LiveDialog("a".into(), Some(Box::new(dialog)), 0), &t.conn);
    t.app.handle(Event::LiveDialog("a".into(), None, 0), &t.conn);
    t.app.handle(
        Event::LiveAnswered(Box::new(("a".into(), "Yes".into(), trayward_core::terminal::Typed::Gone))),
        &t.conn,
    );
    // (After the new session's own "needs you".)
    assert!(t.shown(2).iter().any(|s| s.contains("Not answered: Yes")));
    t.app.act(Action::Quit);
    assert!(t.app.quit);
}

/// Opening the menu counts as having seen what's done, and a session seen stays among the
/// done ones (`Done · now`), as on Windows; its cache is still warned about and told to MQTT.
#[test]
fn a_session_seen_stays_among_the_done_ones() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.hook("a", "Stop", None);
    t.hook("b", "UserPromptSubmit", None);
    t.app.act(Action::Opened);
    assert_eq!(t.app.saved.sessions.get("a").map(|s| s.status), Some(Status::Idle), "seen");
    let menu = format!("{:?}", t.app.view().menu);
    let (working, done) = (menu.find("b · Working · now"), menu.find("a · Done · now"));
    assert!(working.is_some() && done.is_some() && working < done, "{menu}");
    // Its cache runs out soon: it still waits for the user.
    let expires = now() + 120;
    let mut stats = t.app.saved.sessions.get("a").unwrap().stats.clone();
    stats.cache_expires_at = Some(expires);
    t.app.saved.sessions.set_stats("a", stats);
    let report = t.app.mqtt_report();
    assert_eq!(report.caches, [("a".to_string(), expires)]);
    assert_eq!(report.counts, [0, 1, 1]);
    t.app.warn_caches(&t.conn);
    assert!(t.shown(1).iter().any(|s| s.contains("a: cache expires in 2m")), "{:?}", t.shown(1));
}

/// What's done off the loop (a file read or written) comes back to it.
#[test]
fn work_off_the_loop_comes_back_to_it() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.app.off_loop(|| 41 + 1, |app, n, _| app.autostart = n == 42);
    let back = t.events.recv_timeout(Duration::from_secs(5)).unwrap();
    t.app.handle(back, &t.conn);
    assert!(t.app.autostart);
}

#[test]
fn the_mailbox_shows_whats_unread_while_on() {
    use trayward_core::mailbox::{Inbox, Message, Snapshot};
    use trayward_core::status::Tone;
    trayward_core::i18n::set(trayward_core::i18n::Choice::English);
    let Some(mut t) = Test::new(Prefs { mailbox: true, ..Prefs::default() }) else { return };
    // Switched on: looked for until its reader answers.
    assert_eq!(t.app.window_state().mailbox.line.tone, Tone::Busy);
    t.hook("shop", "UserPromptSubmit", None);
    let message =
        Message { path: PathBuf::new(), from: Some("api".into()), topic: "dns".into(), at: now(), reply: false };
    let snap = Snapshot {
        root: Some(PathBuf::from("/m")),
        inboxes: vec![Inbox {
            name: "shop".into(),
            path: PathBuf::from("/m/shop"),
            unread: vec![message],
            unread_count: 1,
            done: 0,
            last_done: None,
        }],
    };
    t.app.handle(Event::Mailbox(Box::new(snap.clone())), &t.conn);
    // The folder found is kept for the next start.
    assert_eq!(t.app.saved.mailbox_found.as_deref(), Some("/m"));
    let menu = format!("{:?}", t.app.view().menu);
    assert!(menu.contains("Mailbox · 1 unread") && menu.contains("shop · Working · now · ✉ 1"), "{menu}");
    let state = t.app.window_state().mailbox;
    assert_eq!((state.line.tone, state.line.text.as_str()), (Tone::Good, "✓ Found: /m"));
    assert_eq!((state.inboxes.len(), state.inboxes[0].session), (1, true));
    // Clicking an inbox opens only a folder that's there.
    t.app.act(Action::Folder(PathBuf::from("/m/shop")));
    t.app.act(Action::Folder(PathBuf::from("relative")));

    // Another folder set: looked for again, nothing of the old one shown meanwhile; one set by
    // hand isn't kept as found.
    let before = t.app.prefs.clone();
    let set = Prefs { mailbox_dir: Some("/n".into()), ..before.clone() };
    t.app.mail.set(&before, &set);
    t.app.prefs = set.clone();
    assert!(t.app.view().menu.iter().all(|e| !format!("{e:?}").contains("Mailbox")));
    let other = Snapshot { root: Some(PathBuf::from("/n")), inboxes: Vec::new() };
    t.app.handle(Event::Mailbox(Box::new(other)), &t.conn);
    assert_eq!(t.app.saved.mailbox_found.as_deref(), Some("/m"));
    assert_eq!(t.app.window_state().mailbox.line.text, "✓ /n");
    t.app.handle(Event::Mailbox(Box::default()), &t.conn);
    assert_eq!(t.app.window_state().mailbox.line.text, "Not there: /n");

    // Off: nothing of it, also not what its reader sends just after.
    let off = Prefs { mailbox: false, ..set.clone() };
    t.app.mail.set(&set, &off);
    t.app.prefs = off;
    assert!(!t.app.mail.on.load(Ordering::Relaxed) && t.app.mail.poke.load(Ordering::Relaxed));
    t.app.handle(Event::Mailbox(Box::new(snap)), &t.conn);
    assert_eq!(t.app.mailbox_shown(), None);
    assert_eq!(t.app.window_state().mailbox, state::Mailbox::default());
    assert!(!format!("{:?}", t.app.view().menu).contains('✉'));
}

#[test]
fn the_users_extensions_show_and_do_nothing_else() {
    use trayward_core::extensions::{File, Snapshot};
    trayward_core::i18n::set(trayward_core::i18n::Choice::English);
    let prefs = Prefs { own_extensions: true, extensions_on: vec!["nas-backup".into()], ..Prefs::default() };
    let Some(mut t) = Test::new(prefs) else { return };
    let file = r#"{"version": 1, "id": "nas-backup", "label": "Backup",
        "flyout": [{"label": "Photos", "type": "text", "value": "Copying", "link": "https://x"}]}"#;
    let other = r#"{"version": 1, "id": "other", "label": "Other",
        "flyout": [{"label": "Lights", "type": "text", "value": "On"}]}"#;
    let snap = Snapshot {
        dir: Some(PathBuf::from("/x")),
        files: vec![
            File { name: "backup.json".into(), read: trayward_core::extensions::parse(file, now()) },
            File { name: "other.json".into(), read: trayward_core::extensions::parse(other, now()) },
            File { name: "bad.json".into(), read: Err("not JSON".into()) },
        ],
        more: 0,
    };
    t.app.handle(Event::Extensions(Box::new(snap.clone())), &t.conn);
    let menu = t.app.view().menu;
    assert!(menu.contains(&view::Entry::Info("Photos: Copying".into())), "{menu:?}");
    // Only the one switched on.
    assert!(!format!("{menu:?}").contains("Lights"));
    // Nothing it says opens, runs or sends anything: no notification, nothing to click.
    assert!(!format!("{menu:?}").contains("https://x"));
    assert!(t.shown(0).is_empty() && t.events.try_recv().is_err());
    let state = t.app.window_state().extensions;
    let ids: Vec<Option<&str>> = state.files.iter().map(|f| f.id.as_deref()).collect();
    assert_eq!(ids, [Some("nas-backup"), Some("other"), None]);
    assert_eq!(state.files[2].detail, "not JSON");
    assert!(state.dir.is_some());

    // The options one offers go to the settings window as they stand.
    assert!(state.files[0].options.is_empty() && state.files[1].options.is_empty());
    let dir = std::env::temp_dir().join(format!("trayward-tray-options-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ci = r#"{"version": 1, "id": "ci", "label": "CI",
        "options": [{"id": "quiet", "label": "Quiet", "type": "switch", "default": true}]}"#;
    let ci = File { name: "ci.json".into(), read: trayward_core::extensions::parse(ci, now()) };
    let with = Snapshot { dir: Some(dir.clone()), files: vec![ci], more: 0 };
    t.app.handle(Event::Extensions(Box::new(with)), &t.conn);
    assert_eq!(t.app.window_state().extensions.files[0].options.len(), 1);
    // Its program is told that it's off, and then that it's on.
    let told = |on: bool| {
        let file = trayward_core::extensions::options::path(&dir, "ci");
        let end = Instant::now() + Duration::from_secs(10);
        while !std::fs::read_to_string(&file).is_ok_and(|t| t.contains(&format!("\"on\": {on}"))) {
            assert!(Instant::now() < end, "not told: {on}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    told(false);
    let before = t.app.prefs.clone();
    t.app.own.set(&before, &Prefs { extensions_on: vec!["ci".into()], ..before.clone() });
    told(true);
    let _ = std::fs::remove_dir_all(&dir);

    // Switched off: the folder is no longer read, nothing of it kept or shown.
    let before = t.app.prefs.clone();
    let off = Prefs { own_extensions: false, ..before.clone() };
    t.app.own.set(&before, &off);
    t.app.prefs = off.clone();
    assert!(!t.app.own.on.load(Ordering::Relaxed) && t.app.own.poke.load(Ordering::Relaxed));
    t.app.handle(Event::Extensions(Box::new(snap)), &t.conn);
    assert!(t.app.extensions_shown().is_empty() && t.app.window_state().extensions.files.is_empty());
    // The same settings again: nothing to look at anew.
    t.app.own.poke.store(false, Ordering::Relaxed);
    t.app.own.set(&off, &off);
    assert!(!t.app.own.poke.load(Ordering::Relaxed));
}

#[test]
fn phones_type_only_where_the_desktop_says_how_long_the_pc_is_idle() {
    use trayward_core::terminal::{Press, Typed};
    let Some(mut t) = Test::new(Prefs { web_send: true, ..Prefs::default() }) else { return };
    t.app.web_pin = web::send::Pin::new("a long enough pin 4711").ok();
    assert!(t.app.idle_wanted(), "asked for phones typing, away mode off");
    // A session in a terminal that takes keys.
    let m = HookMessage {
        event: "UserPromptSubmit".into(),
        session_id: "a".into(),
        cwd: "/home/me/a".into(),
        at_ms: os::now_ms(),
        entrypoint: Some("cli".into()),
        claude_pid: Some(4242),
        claude_started: Some(7),
        ..HookMessage::default()
    };
    t.app.handle(Event::Hook(Box::new(m)), &t.conn);
    t.app.sending.reach.reach(crate::send::Place::of(4242, 7));
    let offered = |t: &Test| t.app.web_status().sessions.iter().find(|s| s.id == "a").is_some_and(|s| s.terminal);
    // Not asked yet, or the desktop says: offered, and "in use" is someone at the PC.
    assert!(offered(&t));
    let in_use = t.app.why_not_typed(Press::Text, &Typed::InUse).unwrap();
    assert!(in_use.contains("in use"), "{in_use}");
    assert_eq!(t.app.window_state().idle, None);
    // KDE Plasma on Wayland, sway: not offered, and why says so.
    t.app.idle.set_known(Some(false));
    assert!(!offered(&t));
    assert_eq!(t.app.window_state().idle, Some(false));
    for press in [Press::Text, Press::Answer] {
        let why = t.app.why_not_typed(press, &Typed::InUse).unwrap();
        assert!(why.contains("doesn't say how long"), "{why}");
    }
    assert_eq!(t.app.why_not_typed(Press::Text, &Typed::Sent), None);
    t.app.idle.set_known(Some(true));
    assert!(offered(&t));
}

/// Nothing shows it (GNOME without its extension): a notification says how to get it shown, even with
/// notifications switched off.
#[test]
fn says_when_nothing_shows_it() {
    let Some(mut t) = Test::new(Prefs { notifications: false, ..Prefs::default() }) else { return };
    t.app.say_hidden(&t.conn);
    let shown = t.shown(1);
    assert!(shown[0].contains("nothing shows it yet") && shown[0].contains("gnome-extensions enable"), "{shown:?}");
}

#[test]
fn a_phones_job_that_cant_be_done_is_refused_and_said() {
    let Some(mut t) = Test::new(Prefs { web_send: true, ..Prefs::default() }) else { return };
    t.app.web_pin = web::send::Pin::new("a long enough pin 4711").ok();
    assert!(t.app.web_sending());
    t.hook("a", "Notification", Some("permission_prompt"));
    let phone = trayward_core::web::router::Phone { id: "d1".into(), name: "Pixel".into() };
    let (reply, answer) = channel();
    let job = web::page::Job::Stop("a".into(), phone);
    // Come too late: the phone was told it failed, so nothing is done, and the PC says so.
    let late = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    t.app.handle(Event::WebJob(Box::new(job.clone()), reply, late), &t.conn);
    assert!(answer.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
    let shown = t.shown(2);
    assert!(shown.iter().any(|s| s.contains("Pixel")), "{shown:?}");
    // Its terminal found to be one that can't be used: said once, with why.
    let place = crate::send::Place::of(4242, 7);
    t.app.sending.reach.refuse(place, "typing into GNU screen needs version 5 or newer");
    let had = t.shown(0).len();
    t.app.say_refused(&t.conn);
    let shown = t.shown(had + 1);
    let said = shown.last().is_some_and(|s| s.contains("Phones can't type into") && s.contains("version 5"));
    assert!(shown.len() == had + 1 && said, "{shown:?}");
    t.app.say_refused(&t.conn);
    assert_eq!(t.shown(had + 1).len(), had + 1, "once");
    // A job's keys that went through: the session may take the next.
    t.app.sending.press("a");
    t.app.handle(Event::WebTyped(Box::new((job, trayward_core::terminal::Typed::Sent))), &t.conn);
    assert!(!t.app.sending.pressing("a"));
    // The PIN gone: phones may type no more.
    t.app.handle(Event::Secrets(t.app.secrets_asked, Box::default()), &t.conn);
    t.app.handle(Event::WebFeed("a".into(), 1, serde_json::Value::Null), &t.conn);
    assert!(!t.app.web_sending());
    t.app.publish_web(&Item::start(&t.conn, t.app.view()).unwrap().0, &t.conn);
}

/// What phones did and tried goes into the activity log, as on Windows: wrong PINs, a right
/// lost (said on the PC too), a request to pair answered, an answer with what it approved;
/// the window clears it, and old entries go by themselves.
#[test]
fn what_phones_did_is_logged() {
    use trayward_core::web::activity::{Entry, Kind};
    use trayward_core::web::companion::Report;
    use trayward_core::web::pairing::Asking;
    use trayward_core::web::router::{Answer, Phone};
    use trayward_core::web::screen::{Choice, Dialog};
    trayward_core::i18n::set(trayward_core::i18n::Choice::English);
    let Some(mut t) = Test::new(Prefs { web: true, ..Prefs::default() }) else { return };
    let report = |t: &mut Test, r: Report| t.app.handle(Event::Web(Box::new(r)), &t.conn);
    // Without the companion (the demo's case) nothing is logged.
    report(&mut t, Report::WrongPin(Phone::default(), 4));
    assert!(t.app.saved.web_activity.is_empty());
    let store = t._dir.path().join("certs");
    t.app.web = Some(crate::web::Web::start_in(&store.to_string_lossy(), Vec::new(), |_| {}));
    let phone = Phone { id: "d1".into(), name: "Pixel".into() };
    report(&mut t, Report::WrongPin(phone.clone(), 2));
    report(&mut t, Report::SendTaken(phone.clone()));
    assert!(t.shown(1).iter().any(|s| s.contains("Pixel may no longer send text: 5 wrong PINs")));
    // A phone asks to pair and is allowed in the window: logged once the companion says it counted.
    let asking =
        Asking { name: "iPad".into(), from: "192.168.1.31".parse().unwrap(), expires: i64::MAX, check: "1".into() };
    report(&mut t, Report::Asking(Some(asking)));
    t.app.request(Request::Web(crate::web::Ask::Answer(true, "1".into())));
    report(&mut t, Report::Asking(None));
    report(&mut t, Report::Answered { allow: true, counted: true });
    // A dialog read for a phone, then answered: what the answer approved.
    t.hook("a", "Notification", Some("permission_prompt"));
    let dialog = Dialog {
        text: vec!["Bash command".into(), "npm test".into()],
        options: vec![Choice { number: 1, label: "Yes".into(), typed: false }],
        ..Default::default()
    };
    let key = dialog.key().unwrap();
    t.app.handle(Event::after(crate::send::After::Read(dialog)), &t.conn);
    let answer = Answer { number: 1, label: "Yes".into(), key, text: None, tab: None };
    let job = web::page::Job::Answer("a".into(), answer, phone);
    t.app.handle(Event::WebTyped(Box::new((job, trayward_core::terminal::Typed::Sent))), &t.conn);
    let log: Vec<(Kind, bool, String)> =
        t.app.saved.web_activity.entries.iter().map(|e| (e.kind, e.done, e.what.clone())).collect();
    assert_eq!(
        log,
        [
            (Kind::WrongPin, false, "2".to_string()),
            (Kind::SendTaken, false, "5".to_string()),
            (Kind::Pair, true, String::new()),
            (Kind::Answered, true, "Yes · Bash command · npm test".to_string()),
        ]
    );
    assert_eq!(t.app.saved.web_activity.entries[3].session, "a", "its name, as on Windows");
    t.app.publish_web(&Item::start(&t.conn, t.app.view()).unwrap().0, &t.conn);
    // Old entries go on the tick; the window's Clear log forgets the rest.
    let old = Entry { device: "Old".into(), ..Entry::new(Kind::Stopped, os::now_ms()) };
    t.app.saved.web_activity.add(old, os::now_ms());
    t.app.saved.web_activity.entries.last_mut().unwrap().at = 0;
    t.app.tick(&t.conn);
    assert_eq!(t.app.saved.web_activity.len(), 4, "a month old: gone");
    t.app.request(Request::Web(crate::web::Ask::ClearLog));
    assert!(t.app.saved.web_activity.is_empty());
    // Forgetting the companion clears it too.
    report(&mut t, Report::WrongPin(Phone::default(), 1));
    t.app.prefs.web = true;
    t.app.prefs.web_send = true;
    t.app.web_pin = web::send::Pin::new("a long enough pin 4711").ok();
    t.app.request(Request::Web(crate::web::Ask::Forget));
    assert!(t.app.saved.web_activity.is_empty());
    assert!(!t.app.prefs.web && !t.app.prefs.web_send && t.app.web_pin.is_none(), "off, and it stays off");
    if let Some(web) = t.app.web.take() {
        web.stop();
    }
}

#[test]
fn the_readers_answers_are_kept() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    let secrets = Secrets { mqtt_password: Some("secret".into()), ..Secrets::default() };
    t.app.handle(Event::Secrets(t.app.secrets_asked, Box::new(secrets)), &t.conn);
    assert_eq!(t.app.mqtt_password.as_deref(), Some("secret"));
    assert!(!t.app.window_state().keyring_locked);
    t.app.handle(Event::KeyringLocked(true), &t.conn);
    assert!(t.app.window_state().keyring_locked, "the windows offer to unlock it");
    t.app.handle(Event::Mqtt(Err("refused".into())), &t.conn);
    t.app.handle(Event::Mqtt(Err("refused".into())), &t.conn);
    assert_eq!(t.app.mqtt_error.as_deref(), Some("refused"));
    // The monitor's second: only while it's on.
    let sample = trayward_core::sysmon::Sample::default();
    t.app.handle(Event::Monitor(Box::new(sample)), &t.conn);
    assert!(t.app.monitor.is_none());
    t.app.prefs.monitor.on = true;
    t.app.prefs.monitor.cpu = true;
    t.app.handle(Event::Monitor(Box::new(sample)), &t.conn);
    assert!(t.app.monitor.is_some());
    // A snapshot of the sessions: taken in, and their folders to the reader of requests.
    let snap = collector::Snapshot { listed_at_ms: os::now_ms(), ..Default::default() };
    t.app.handle(Event::Snapshot(Box::new(snap)), &t.conn);
    t.app.request_snapshot(false);
    assert!(t.collector.try_recv().is_ok_and(|r| !r.force && !r.gpg));
    // Away mode with a push service, but nobody counts as away here: nothing goes.
    t.app.prefs.away = true;
    t.app.push_away("x needs you", away::Kind::NeedsYou, away::Words::Of("a"));
    t.app.send_away(None);
    assert!(t.app.away.is_empty());
    assert_eq!(t.app.sound(Kind::Done), Sound::Play(Kind::Done));
    t.app.prefs.sounds = false;
    assert_eq!(t.app.sound(Kind::NeedsYou), Sound::Silent);
    t.app.configure_web();
    t.app.save();
    // MQTT switched on with a broker: it's handed the broker (with the password) and the state.
    t.app.prefs.mqtt = true;
    t.app.prefs.mqtt_broker = Some("mqtt://me@127.0.0.1:1883".into());
    t.app.configure_mqtt();
    assert!(t.app.mqtt.broker().is_some_and(|b| b.password.as_deref() == Some("secret")));
    assert!(t.mqtt.try_iter().count() >= 2, "the broker, then the state");
}

#[test]
fn opens_the_windows_and_vs_code_with_their_programs() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    // A program that does nothing, in their places.
    t.app.windows = Some(PathBuf::from("/bin/true"));
    t.app.code = Some(PathBuf::from("/bin/true"));
    for action in [Action::Settings, Action::Statistics, Action::Pair, Action::Live("a".into())] {
        t.app.act(action);
    }
    let m = HookMessage {
        event: "UserPromptSubmit".into(),
        session_id: "v".into(),
        cwd: "/home/me/v".into(),
        at_ms: os::now_ms(),
        entrypoint: Some("claude-vscode".into()),
        ..HookMessage::default()
    };
    t.app.handle(Event::Hook(Box::new(m.clone())), &t.conn);
    let s = t.app.saved.sessions.get("v").unwrap();
    assert!(t.app.opens_in_vscode(s));
    assert!(t.app.view().menu.iter().any(|e| matches!(e, view::Entry::Action(_, Action::Open(id)) if id == "v")));
    t.app.act(Action::Open("v".into()));
    // A folder that isn't a whole path: never handed to `code`, which could take it for an option.
    let m = HookMessage { cwd: "--help".into(), ..m };
    t.app.handle(Event::Hook(Box::new(m)), &t.conn);
    assert_eq!(t.app.saved.sessions.get("v").unwrap().cwd, "--help");
    t.app.open_in_vscode("v");
    // The other agents' readers look as the settings say: Copilot's limit is asked for at once.
    let prefs = Prefs { codex: true, copilot: true, copilot_limit: true, ..Prefs::default() };
    t.app.readers.set(&prefs);
    assert!(t.app.readers.poke.load(Ordering::Relaxed) && t.app.readers.codex.load(Ordering::Relaxed));
    t.app.readers.set(&Prefs::default());
}

#[test]
fn last_weeks_summary_is_counted_once_when_due() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    let offsets = timefmt::offsets();
    let this_monday = alerts::week_of(now(), &offsets);
    // Monday at 07:00: not yet; at 10:00, last week's summary is counted.
    t.app.summarize_week_at(this_monday + 7 * 3600);
    assert_eq!(t.app.week_pending, None, "due from 08:00");
    t.app.summarize_week_at(this_monday + 10 * 3600);
    assert_eq!(t.app.week_pending, Some(this_monday));
    let monday = this_monday;
    // Counted once: while it's counted, not again.
    t.app.summarize_week_at(this_monday + 10 * 3600);
    let event = t.events.recv_timeout(Duration::from_secs(10)).unwrap();
    let Event::Week(of, week) = event else { panic!("not a week") };
    assert_eq!(of, monday);
    t.app.handle(Event::Week(of, week), &t.conn);
    assert_eq!(t.app.saved.summary_week, Some(monday));
    t.app.summarize_week_at(this_monday + 20 * 3600);
    assert_eq!(t.app.week_pending, None, "given once a week");
    // Switched off: none.
    t.app.prefs.week_summary = false;
    t.app.summarize_week_at(this_monday + 7 * 86_400 + 10 * 3600);
    assert_eq!(t.app.week_pending, None);
}

#[test]
fn a_snooze_holds_back_and_ends() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.app.act(Action::Snooze(30));
    assert!(t.app.snoozed().is_some_and(|until| until > now() + 1700));
    assert_eq!(t.app.sound(Kind::Done), Sound::Silent);
    // The 5-hour limit resets while it's snoozed, and fresh numbers come.
    let limit = |used, resets_at| Usage {
        five_hour: Some(usage::Limit { used, resets_at: Some(resets_at) }),
        ..Usage::default()
    };
    t.app.saved.usage = Some(limit(95.0, now() - 5));
    t.app.announce_freed(&t.conn);
    t.app.saved.usage = Some(limit(3.0, now() + 5 * 3600));
    t.app.announce_freed(&t.conn);
    assert!(t.shown.lock().unwrap().is_empty());
    // Resumed: told then, as it's still free.
    t.app.act(Action::Resume);
    assert_eq!(t.app.snoozed(), None);
    t.app.announce_freed(&t.conn);
    assert!(t.shown(1).iter().any(|s| s.contains("Claude's 5-hour limit is free again")));
    // One that ran out is forgotten.
    t.app.saved.snoozed_until = Some(now() - 1);
    t.app.end_snooze();
    assert_eq!(t.app.saved.snoozed_until, None);
}

#[test]
fn asks_for_a_newer_release_once_a_day() {
    let release = || Release { version: "99.0.0".into(), url: format!("{}/releases/tag/v99.0.0", update::REPO_URL) };
    // Notifications off: what's told with one is tried in `notify.rs`.
    let Some(mut t) = Test::new(Prefs { notifications: false, ..Prefs::default() }) else { return };
    t.app.ask_update = |_| Err("no network".into());
    t.app.check_update(false);
    assert!(t.app.update_checking);
    let answer = t.events.recv_timeout(Duration::from_secs(5)).unwrap();
    t.app.handle(answer, &t.conn);
    assert_eq!(t.app.update_error.as_deref(), Some("no network"));
    // Asked a moment ago: not again by itself, but when the user asks.
    t.app.check_update(false);
    assert!(!t.app.update_checking);
    t.app.check_update(true);
    assert!(t.app.update_checking);
    let _ = t.events.recv_timeout(Duration::from_secs(5)).unwrap();
    t.app.handle(Event::Update(Box::new(Ok(Some(release())))), &t.conn);
    assert_eq!((t.app.new_update(), t.app.update_error.as_ref()), (Some(&release()), None));
    // Skipped: only shown; switched off: not even that, but kept.
    t.app.act(Action::SkipUpdate("99.0.0".into()));
    assert!(t.app.new_update().is_none() && t.app.shown_update().is_some());
    t.app.prefs.update_check = false;
    assert!(t.app.shown_update().is_none() && t.app.saved.update.is_some());
}

#[test]
fn shows_and_plays_what_the_settings_say() {
    let own = crate::test_bus::Dir::new("own-sound");
    let file = own.path().join("ding.wav");
    std::fs::write(&file, b"RIFF").unwrap();
    let prefs = Prefs {
        done_sound: crate::sounds::SoundChoice::File(file.clone()),
        needs_sound: crate::sounds::SoundChoice::Off,
        simulate_five_hour: true,
        fable: false,
        notify_free: false,
        daily_budget: forecast::Budget::Even,
        ..Prefs::default()
    };
    let Some(mut t) = Test::new(prefs) else { return };
    assert_eq!(t.app.sound(Kind::Done), Sound::File(file));
    assert_eq!(t.app.sound(Kind::NeedsYou), Sound::Silent);
    let limit = |used, left| usage::Limit { used, resets_at: Some(now() + left) };
    t.app.saved.usage = Some(Usage {
        weekly: Some(limit(97.0, 3 * 86_400)),
        fable: Some(usage::ModelLimit { limit: limit(5.0, 86_400), share: None }),
        ..Usage::default()
    });
    let (shown, simulated) = t.app.shown_usage(Provider::Claude);
    assert!(simulated && shown.fable.is_none() && shown.five_hour.is_some());
    // Nearly used up: the top bar counts down instead of saying 97%.
    let label = t.app.view().label;
    assert!(!label.contains("97%") && label.contains('d'), "{label}");
    // An even week: a seventh a day, whatever was used.
    let plan = t.app.week_plan(Provider::Claude, now()).unwrap();
    assert!(plan.days.iter().skip(1).take(5).all(|d| (d.budget - 100.0 / 7.0).abs() < 1.0), "{plan:?}");
    // "Free again" switched off: nothing told, nothing kept for later.
    t.app.saved.usage = Some(Usage { five_hour: Some(limit(95.0, -5)), ..Usage::default() });
    t.app.announce_freed(&t.conn);
    assert!(t.shown.lock().unwrap().is_empty());
}

#[test]
fn keeps_statistics_only_while_thats_on() {
    let Some(mut t) = Test::new(Prefs { keep_stats: false, ..Prefs::default() }) else { return };
    let kept = crate::test_bus::Dir::new("kept");
    keep::use_dir(kept.path());
    t.app.started = Instant::now().checked_sub(KEEP_AFTER * 2).unwrap();
    t.app.keep_stats();
    assert!(t.app.kept_at.is_none());
    t.app.apply_prefs(Prefs::default());
    assert!(keep::enabled());
    t.app.keep_stats();
    let at = t.app.kept_at;
    assert!(at.is_some());
    // Kept a moment ago: not again for hours.
    t.app.keep_stats();
    assert_eq!(t.app.kept_at, at);
}

/// A bubble's click does what it's about, once, and only the last one's.
#[test]
fn a_bubbles_click_does_what_its_about() {
    let prefs = Prefs { popups: Popups::Trayward, ..Prefs::default() };
    let Some(mut t) = Test::new(prefs) else { return };
    let shown = |t: &Test| t.shown.lock().unwrap().len();
    let popup = || Popup::new("shop is done", "", Sound::Silent).click(Action::Quit);
    // Without the extension: the desktop's own, which has no number.
    t.app.say(&t.conn, popup());
    t.conn.channel().flush();
    assert!(wait(|| shown(&t) == 1));
    assert_eq!(t.app.popup, (0, None));
    t.app.shell = true;
    t.app.say(&t.conn, popup());
    t.app.say(&t.conn, popup());
    assert_eq!(t.app.popup, (2, Some(Action::Quit)));
    t.app.act(Action::Popup(1));
    assert!(!t.app.quit, "an older bubble's");
    t.app.act(Action::Popup(2));
    assert!(t.app.quit);
    t.app.quit = false;
    t.app.act(Action::Popup(2));
    assert!(!t.app.quit, "once");
}

/// Several sessions at once: one bubble, the most urgent's (they come in that order).
#[test]
fn several_sessions_at_once_are_one_bubble() {
    let Some(mut t) = Test::new(Prefs { popups: Popups::Trayward, ..Prefs::default() }) else { return };
    t.app.shell = true;
    let news = |id: &str, status| News {
        headline: id.into(),
        body: String::new(),
        status,
        name: None,
        reply_of: Some(id.into()),
        reply: None,
    };
    t.app.tell(&t.conn, vec![news("needs", Status::NeedsInput), news("done", Status::Done)]);
    assert_eq!(t.app.popup, (1, Some(Action::Open("needs".into()))));
}

/// Codex's limits are kept, warned about and told free again by its own settings, whatever
/// Claude's are.
#[test]
fn the_limits_of_codex_go_by_its_own_settings() {
    let prefs = Prefs {
        warn_weekly: 0,
        notify_free: false,
        codex_warn_weekly: 70,
        codex_daily_budget: forecast::Budget::Even,
        codex_simulate_five_hour: true,
        codex_ask: true,
        ..Prefs::default()
    };
    let Some(mut t) = Test::new(prefs) else { return };
    let reset = now() + 2 * 86_400;
    t.app.handle(Event::Codex(Box::new(codex_says(90.0, reset))), &t.conn);
    assert_eq!(t.app.saved.codex_limits.latest().map(|l| l.used), Some(90.0), "its reading is kept");
    assert!(t.app.saved.history.is_empty(), "and isn't Claude's");
    t.app.tick(&t.conn);
    let shown = t.shown(1);
    assert!(shown.iter().any(|s| s.contains("Codex's weekly limit at 90 %")), "{shown:?}");
    assert!(t.app.saved.warned.iter().all(|(key, _)| key.starts_with("codex-")), "{:?}", t.app.saved.warned);
    // Its week split as set for it; a simulated 5-hour limit.
    let plan = t.app.week_plan(Provider::Codex, now()).unwrap();
    assert!((plan.days[1].budget - 100.0 / 7.0).abs() < 1.0, "{plan:?}");
    assert!(t.app.codex_limits().is_some_and(|(l, simulated)| simulated && l.five_hour.is_some()));
    assert!(t.app.week_plan(Provider::Claude, now()).is_none());
    // Claude's own, nearly used up: neither warned about nor told free again, as it's set.
    let limit = |used, resets_at| usage::Limit { used, resets_at: Some(resets_at) };
    t.app.saved.usage = Some(Usage { weekly: Some(limit(99.0, now() - 5)), ..Usage::default() });
    // Codex's week ended, and its next report says so: told before the old numbers go.
    let had = t.shown(0).len();
    t.app.codex.limits = codex_says(99.0, now() - 5).limits;
    t.app.handle(Event::Codex(Box::new(codex_says(1.0, now() + forecast::WEEK))), &t.conn);
    let shown = t.shown(had + 1);
    assert!(shown.len() == had + 1 && shown[had].contains("Codex's weekly limit is free again"), "{shown:?}");
    assert!(shown[had].contains("Codex is ready"), "{}", shown[had]);
    assert!(t.app.readers.codex_ask.now.load(Ordering::Relaxed), "then it's asked anew");
}

/// Claude Code switched off: nothing is asked of Anthropic, nothing of it shows or is told, and
/// Codex's limits take its place; on again, it's asked at once.
#[test]
fn claude_code_can_be_switched_off() {
    trayward_core::i18n::set(trayward_core::i18n::Choice::English);
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    let limit = |used, left| Some(usage::Limit { used, resets_at: Some(now() + left) });
    let u = Usage { five_hour: limit(20.0, 3600), weekly: limit(30.0, 86_400), fable: None };
    t.app.handle(Event::Fetched(Ok(u), refresh::Plan::Asked(Some("Max".into()))), &t.conn);
    t.app.handle(Event::Codex(Box::new(codex_says(41.0, now() + 3 * 86_400))), &t.conn);
    t.hook("a", "UserPromptSubmit", None);
    assert_eq!(t.app.view().label, "20% 30%");
    t.collector.try_iter().count();

    let off = Prefs { claude: false, ..Prefs::default() };
    t.app.apply_prefs(off.clone());
    assert!(t.collector.try_iter().last().is_some_and(|r| !r.claude && r.force));
    t.app.next_fetch = os::steady();
    t.app.tick(&t.conn);
    assert!(!t.app.fetching, "nothing asked");
    // What was still under way says nothing any more: an answer, a pass over the sessions, a hook.
    t.app.handle(Event::Fetched(Ok(u), refresh::Plan::NotAsked), &t.conn);
    t.hook("a", "Notification", Some("permission_prompt"));
    assert!(t.app.saved.usage.is_none() && t.app.saved.sessions.iter().next().is_none());
    assert!(t.shown(0).is_empty(), "{:?}", t.shown(0));
    let view = t.app.view();
    assert_eq!((view.label.as_str(), view.bars), ("41%", [None, Some(41.0)]));
    let text = format!("{:?}{:?}", view.menu, view.tooltip);
    assert!(text.contains("Codex weekly") && !text.contains("5-hour: ") && !text.contains("Claude"), "{text}");
    let status = t.app.web_status();
    assert_eq!(status.limits.iter().map(|l| l.provider).collect::<Vec<_>>(), [Provider::Codex]);
    assert!(status.updated_at.is_some() && status.error.is_none());
    assert_eq!(t.app.mqtt_report().claude_plan, None);
    // Codex off too: nothing but a placeholder, and nothing breaks.
    t.app.apply_prefs(Prefs { codex: false, ..off });
    let view = t.app.view();
    assert_eq!((view.label.as_str(), view.bars), ("–", [None, None]));
    assert!(t.app.web_status().limits.is_empty());

    t.app.next_fetch = os::steady() + Duration::from_secs(600);
    t.app.apply_prefs(Prefs::default());
    assert!(t.app.next_fetch <= os::steady(), "asked at once");
    assert!(t.collector.try_iter().last().is_some_and(|r| r.claude));
    // What its first pass finds isn't news.
    let snap = collector::Snapshot { listed_at_ms: os::now_ms(), ..Default::default() };
    t.app.handle(Event::Snapshot(Box::new(snap)), &t.conn);
    assert!(t.app.sessions_read);
}

/// Refused just as Claude Code was switched off: on again, it's still not asked before the time the
/// server said.
#[test]
fn switched_on_again_waits_as_long_as_the_server_asked() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.app.fetching = true;
    t.app.apply_prefs(Prefs { claude: false, ..Prefs::default() });
    let refused = Err(FetchError::RateLimited(Some(900)));
    t.app.handle(Event::Fetched(refused, refresh::Plan::Asked(None)), &t.conn);
    assert!(t.app.problem.is_none() && !t.app.fetching, "nothing of it shows");
    t.app.apply_prefs(Prefs::default());
    assert!(t.app.next_fetch > os::steady() + Duration::from_secs(880));
    t.app.tick(&t.conn);
    assert!(!t.app.fetching, "not asked yet");
}

/// The same when the server named no time: the back-off goes on, however often it's switched.
#[test]
fn switched_on_again_keeps_backing_off() {
    let Some(mut t) = Test::new(Prefs::default()) else { return };
    t.app.handle(Event::Fetched(Err(FetchError::RateLimited(None)), refresh::Plan::NotAsked), &t.conn);
    let wait = Duration::from_secs(u64::from(Prefs::default().interval_secs));
    for _ in 0..3 {
        t.app.apply_prefs(Prefs { claude: false, ..Prefs::default() });
        t.app.apply_prefs(Prefs::default());
        assert!(t.app.next_fetch > os::steady() + wait);
        t.app.tick(&t.conn);
        assert!(!t.app.fetching, "not asked yet");
    }
}

#[test]
fn the_top_bar_shows_the_agents_picked() {
    let Some(mut t) = Test::new(Prefs { top_bar: TopBar::All, ..Prefs::default() }) else { return };
    let names = |t: &Test| t.app.top_bar().iter().map(|top| top.name).collect::<Vec<_>>();
    assert!(names(&t).is_empty(), "nothing read yet");
    t.app.handle(Event::Codex(Box::new(codex_says(97.0, now() + 3 * 86_400))), &t.conn);
    assert_eq!(names(&t), ["Codex"]);
    t.app.prefs.top_bar = TopBar::Claude;
    assert_eq!(names(&t), ["Codex"], "the one that has limits");
    // Nearly used up: it counts down, as Claude's does.
    let label = t.app.view().label;
    assert!(!label.contains('%') && label.contains('d'), "{label}");
    let weekly = Some(usage::Limit { used: 30.0, resets_at: Some(now() + 86_400) });
    t.app.saved.usage = Some(Usage { weekly, ..Usage::default() });
    assert_eq!(names(&t), ["Claude"]);
    t.app.prefs.top_bar = TopBar::Codex;
    assert_eq!(names(&t), ["Codex"]);
    t.app.prefs.top_bar = TopBar::All;
    assert_eq!(names(&t), ["Claude", "Codex"]);
}
