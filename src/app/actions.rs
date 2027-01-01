//! What the settings and statistics windows' actions do, and what runs outside event handling (message
//! boxes, the browser, Claude Code's hooks).

use super::{
    APP_NAME, App, Event, POSTED_LIVE, POSTED_MAILBOX_DIR, POSTED_TRACKING, T_HOUSEKEEPING, dispatch, now, with,
};
use crate::win::{self, SendHwnd, post_boxed};
use crate::{
    copilot, extensions, forge, i18n, live_window, mailbox, settings, settings_window, sound, stats_window, tracking,
    transcripts, usage,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW,
    SW_SHOWNORMAL, SetTimer,
};
use windows::core::{HSTRING, PCWSTR, w};

impl App {
    /// The cards of the add-on's new servers are switched on, once: its own switch is the yes to them.
    pub(super) fn show_new_ci_servers(&mut self) {
        if !self.prefs.ci_addon || crate::demo::active() {
            return;
        }
        let new = trayward_core::addon::new_servers(&self.extensions, &self.prefs.ci_seen);
        if new.is_empty() {
            return;
        }
        let mut p = self.prefs.clone();
        p.extensions_on.extend(new.iter().filter(|id| !self.prefs.extensions_on.contains(id)).cloned());
        p.ci_seen.extend(new);
        self.set_prefs(p);
    }

    pub(super) fn set_prefs(&mut self, p: settings::Prefs) {
        settings::set_prefs(&p);
        crate::i18n::set(p.language);
        crate::log::set_level(p.log);
        let poll_changed = p.session_poll_secs != self.prefs.session_poll_secs;
        self.codex_on.store(p.codex, Ordering::Relaxed);
        self.codex_ask.on.store(p.codex && p.codex_ask, Ordering::Relaxed);
        self.copilot_on.store(p.copilot, Ordering::Relaxed);
        self.mailbox_on.store(p.mailbox, Ordering::Relaxed);
        self.extensions_on.store(p.own_extensions, Ordering::Relaxed);
        // The programs of those with options are told which are switched on.
        self.extensions.tell(p.own_extensions, &p.extensions_on);
        self.ci_addon_on.store(p.own_extensions && p.ci_addon, Ordering::Relaxed);
        if p.ci_addon != self.prefs.ci_addon {
            // The servers it knows from before get their cards switched on.
            self.extensions_poke.store(true, Ordering::Relaxed);
        }
        if p.own_extensions != self.prefs.own_extensions {
            self.extensions = extensions::Snapshot::default();
            self.extensions_poke.store(true, Ordering::Relaxed);
        }
        if let Ok(mut dir) = self.mailbox_dir.lock() {
            dir.clone_from(&p.mailbox_dir);
        }
        // Switched on or off, or another folder: read again now; when on, with a
        // turning arrow in the settings until the reader answered.
        if p.mailbox != self.prefs.mailbox || p.mailbox_dir != self.prefs.mailbox_dir {
            self.mailbox = mailbox::Snapshot::default();
            self.mailbox_search = p.mailbox.then(|| (Instant::now(), false));
            self.mailbox_poke.store(true, Ordering::Relaxed);
        }
        copilot::set_on(p.copilot);
        trayward_core::codex_stats::set_on(p.codex);
        crate::stats::set_claude_on(p.claude);
        self.copilot_quota_on.store(p.copilot && p.copilot_limit, Ordering::Relaxed);
        // Codex's and Copilot's last readings stay while switched off (every
        // view checks the switch): switched on again before their readers
        // noticed, they'd have nothing new to say.
        self.monitor_on.store(p.monitor.bits(), Ordering::Relaxed);
        crate::sysmon::forget_off(p.monitor.bits());
        // Switched off, they neither fail nor work.
        for (on, area) in [(p.away && p.push.is_some(), "push"), (p.update_check, "update")] {
            if !on {
                crate::log::forget(area);
            }
        }
        if p.monitor.bits() == 0 {
            self.monitor.clear();
        }
        self.forge_on.store(p.forge, Ordering::Relaxed);
        if !p.forge {
            self.forge = forge::Snapshot::default();
        }
        let language_changed = p.language != self.prefs.language;
        let claude_switched = p.claude != self.prefs.claude;
        let codex_switched = p.codex != self.prefs.codex;
        let agents_switched = claude_switched || codex_switched || p.copilot != self.prefs.copilot;
        self.save_ended_weeks();
        let transcripts_off = self.prefs.transcripts && !p.transcripts;
        let web_changed = (p.web_companion, p.web_port, p.web_send, p.web_answer)
            != (self.prefs.web_companion, self.prefs.web_port, self.prefs.web_send, self.prefs.web_answer);
        self.prefs = p;
        if web_changed {
            self.configure_web();
        }
        if claude_switched {
            self.claude_switched();
        }
        if codex_switched {
            self.codex_free_held = crate::alerts::Held::default();
        }
        // The statistics that show count with the agents that are on now.
        if let Some(page) = self.stats.shown().filter(|_| agents_switched) {
            self.compute_stats(page);
        }
        // Codex switched on again: its last reading may be one it was off for.
        self.note_codex();
        if language_changed {
            self.stats.retranslate();
            self.live.retranslate();
            self.settings.retitle();
        }
        if poll_changed {
            // SAFETY: our own window; re-setting a timer id replaces it.
            unsafe { SetTimer(Some(self.ctl), T_HOUSEKEEPING, self.prefs.session_poll_secs * 1000, None) };
        }
        if transcripts_off {
            let ids: Vec<String> = self.sessions.iter().map(|s| s.id.clone()).collect();
            for id in ids {
                self.sessions.set_stats(&id, transcripts::Stats::default());
            }
            self.save();
        }
        if !self.prefs.bubbles {
            self.hide_bubble();
        }
        self.configure_mqtt();
        self.request_snapshot(true);
        self.refresh_views();
    }

    /// Opens the statistics window on `page`.
    pub(super) fn open_stats(&mut self, page: stats_window::Page) {
        self.stats_closed_at = None;
        self.flyout.hide();
        let (anchor, dpi) = self.widgets.anchor().unwrap_or((RECT::default(), 96));
        self.stats.open(self.stats_model(), page.clone(), anchor, dpi);
        self.compute_stats(page.data_key());
    }

    /// Whether the live view is there: switched on, and the transcripts it reads are read.
    pub(super) fn live_on(&self) -> bool {
        self.prefs.live_view && self.prefs.transcripts
    }

    /// Opens the live view of the Claude Code or Codex session `id`, and has its transcript
    /// read while it's open (Copilot's sessions have none).
    pub(super) fn open_live(&mut self, id: &str) {
        if !self.live_on() {
            return;
        }
        let Some(find) = self.transcript_finder(id) else { return };
        let Some(model) = self.live_model_of(id) else { return };
        self.flyout.hide();
        let (anchor, dpi) = self.widgets.anchor().unwrap_or((RECT::default(), 96));
        let same = self.live.session() == Some(id) && self.live_watch.is_some();
        self.live.open(model, anchor, dpi);
        if same {
            return;
        }
        // Another session: the watch of the one before ends, its feeds are dropped.
        self.live_gen += 1;
        let (generation, ctl) = (self.live_gen, SendHwnd::new(self.ctl));
        let post = move |feed| post_boxed(ctl, POSTED_LIVE, (generation, feed));
        self.live_watch = Some(crate::live::watch(id.to_string(), find, post));
    }

    /// Where the transcript of session `id` is, looked for when asked (on a
    /// live view's thread: a WSL distribution's folders take a while); `None` if there's
    /// no such session.
    pub(super) fn transcript_finder(
        &self,
        id: &str,
    ) -> Option<impl Fn() -> Option<std::path::PathBuf> + Send + 'static + use<>> {
        let codex = self.codex.sessions.iter().any(|s| s.id == id);
        let (cwd, distro) = match self.sessions.get(id) {
            Some(s) => (s.cwd.clone(), s.distro.clone()),
            None => codex.then(Default::default)?,
        };
        let (config_dir, wsl) = (self.config_dir.clone(), self.prefs.wsl && !crate::demo::active());
        let session = id.to_string();
        Some(move || match &distro {
            _ if codex => trayward_core::codex_stats::file_of(&session),
            None => crate::transcripts::find(&config_dir, &session, &cwd),
            Some(_) if wsl => {
                crate::stats::locate(&super::stats_roots(config_dir.clone(), true), &session).map(|(_, path)| path)
            }
            Some(_) => None,
        })
    }

    /// Does what the live view asks.
    pub(super) fn live_command(&mut self, cmd: Option<live_window::Command>) {
        match cmd {
            Some(live_window::Command::Copy(text)) => win::set_clipboard_text(self.ctl, &text),
            Some(live_window::Command::Open(id)) => self.open_session(&id),
            Some(live_window::Command::Closed) => self.live_watch = None,
            Some(live_window::Command::Answer(id, number)) => self.answer_live(&id, number),
            None => {}
        }
    }

    pub(super) fn stats_command(&self, cmd: Option<stats_window::Command>) {
        match cmd {
            Some(stats_window::Command::Load(page)) => self.compute_stats(page),
            Some(stats_window::Command::Open(path)) => stats_window::explore(&path, false),
            Some(stats_window::Command::Reveal(path)) => stats_window::explore(&path, true),
            Some(stats_window::Command::Copy(text)) => win::set_clipboard_text(self.ctl, &text),
            Some(stats_window::Command::Live(id)) => dispatch(Event::OpenLive(id)),
            Some(stats_window::Command::Projects(change, page)) => self.count_page(page, vec![change]),
            Some(stats_window::Command::Export(export)) => {
                // On a thread: a long list takes a moment to write out, Downloads can be a slow or redirected folder, and
                // a message box is modal.
                std::thread::spawn(move || {
                    let Some((name, csv)) = export.csv() else { return };
                    let path = win::downloads_folder().join(name);
                    match std::fs::write(&path, csv) {
                        Ok(()) => stats_window::show_in_explorer(&path, true),
                        Err(e) => {
                            let text = i18n::f("Couldn't save {0}:\n{1}", &[&path.display(), &e]);
                            message(&text, MB_ICONWARNING | MB_OK);
                        }
                    }
                });
            }
            None => {}
        }
    }
}

// ---------- outside event handling (modal UI) ----------

pub fn message(text: &str, style: MESSAGEBOX_STYLE) -> windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_RESULT {
    // SAFETY: plain modal message box.
    unsafe { MessageBoxW(None, &HSTRING::from(text), APP_NAME, style | MB_SETFOREGROUND) }
}

/// Opens a web page in the default browser (https only: links come from
/// GitLab's and GitHub's answers).
pub fn open_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    shell_open(HSTRING::from(url));
}

/// Opens an address, or a file of Trayward's own, with the program Windows has for it.
fn shell_open(url: HSTRING) {
    // On a thread: starting the browser can take seconds, and can show a dialog of its own.
    std::thread::spawn(move || {
        use windows::Win32::System::Com::CoUninitialize;
        use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
        // SAFETY: COM for this thread, as ShellExecute wants, released after;
        // the info struct and the URL outlive the call. NOASYNC: the thread
        // ends right after, so the shell must be done when it returns.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let mut info = SHELLEXECUTEINFOW {
                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC,
                lpVerb: w!("open"),
                lpFile: PCWSTR(url.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            let _ = ShellExecuteExW(&mut info);
            if com {
                CoUninitialize();
            }
        }
    });
}

/// Says what switching to the copy `exe` does, and asks whether to.
pub(super) fn confirm_switch(exe: &std::path::Path) -> bool {
    let folder = |p: Option<&std::path::Path>| p.map(|d| d.display().to_string()).unwrap_or_default();
    let mine = std::env::current_exe().ok();
    let text = i18n::f(
        "This Trayward closes, and the one that starts with Windows starts in its place:\n{0}\n\nYour settings and statistics stay: both use the same ones. To come back to this one, start it again from its folder:\n{1}\n\nSwitch now?",
        &[&folder(exe.parent()), &folder(mine.as_deref().and_then(std::path::Path::parent))],
    );
    message(&text, MB_YESNO | MB_ICONINFORMATION) == IDYES
}

/// Says that another copy of Trayward, `exe`, didn't start.
pub(super) fn not_started(exe: &std::path::Path, why: &str) {
    let text = i18n::f("Couldn't start the other Trayward:\n{0}\n\n{1}", &[&exe.display(), &why]);
    message(&text, MB_OK | MB_ICONWARNING);
}

/// Turns Claude Code hooks on or off after asking. Runs outside event handling.
pub fn set_tracking(on: bool) {
    let dir = usage::config_dir();
    let path = tracking::settings_path(&dir);
    if on {
        let text = i18n::f(
            "Trayward adds hooks to Claude Code's settings file:\n{0}\n\nThey report when a session starts working, needs you or is done, and never change what Claude does. Nothing else in the file is touched, and turning them off removes them again.\n\nNew sessions report from their first prompt. Sessions that are already open may need to be restarted first.\n\nTurn on Claude Code hooks?",
            &[&crate::demo::shown_path(&path)],
        );
        if message(&text, MB_YESNO | MB_ICONINFORMATION) != IDYES {
            return;
        }
    }
    // The settings file is changed on a thread (it can be on a slow drive),
    // and the app hears how the hooks are afterwards.
    let Some(ctl) = with(|a| SendHwnd::new(a.ctl)) else { return };
    std::thread::spawn(move || {
        if let Err(e) = tracking::set(&dir, on) {
            message(&i18n::f("Couldn't change the Claude Code hooks:\n\n{0}", &[&e]), MB_OK | MB_ICONWARNING);
        }
        post_boxed(ctl, POSTED_TRACKING, tracking::current(&dir));
    });
}

/// A question asked from a thread is on its way or open: a second click doesn't ask again.
pub(super) struct Asking(&'static AtomicBool);

impl Asking {
    /// None while `asked` is still being asked.
    pub(super) fn start(asked: &'static AtomicBool) -> Option<Asking> {
        // (`then_some` would make one here in any case, and dropping it ends the question's turn.)
        (!asked.swap(true, Ordering::Relaxed)).then(|| Asking(asked))
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Turns Codex's hooks on or off after asking. On a thread: its folder can be on a slow drive.
pub fn set_codex_hooks(on: bool) {
    static ASKED: AtomicBool = AtomicBool::new(false);
    let Some(heard) = with(|a| a.codex_heard.clone()) else { return };
    let Some(asking) = Asking::start(&ASKED) else { return };
    std::thread::spawn(move || {
        let _asking = asking;
        let Some(home) = crate::codex::home() else { return };
        if on && !confirm_codex_hooks(&tracking::codex::path(&home)) {
            return;
        }
        let set = tracking::exe_path().and_then(|exe| tracking::codex::set(&home, on, &exe));
        if let Err(e) = set {
            message(&i18n::f("Couldn't change the Codex hooks:\n\n{0}", &[&e]), MB_OK | MB_ICONWARNING);
        }
        // How they stand now comes with what the reader posts.
        heard.wake();
    });
}

fn confirm_codex_hooks(path: &std::path::Path) -> bool {
    let text = i18n::f(
        "Trayward adds hooks to Codex's hooks file:\n{0}\n\nThey report when a session starts working, asks you to approve something or is done, and never change what Codex does. Nothing else in the file is touched, and turning them off removes them again.\n\nCodex runs them only once you trust them: start Codex afterwards and trust them when it asks, or enter /hooks there.\n\nTurn on Codex hooks?",
        &[&crate::demo::shown_path(path)],
    );
    message(&text, MB_YESNO | MB_ICONINFORMATION) == IDYES
}

/// Hands `command` to the web companion; the demo only says what it would do.
fn web_or_demo(command: crate::web::companion::Command, demo: &str) {
    if crate::demo::active() {
        message(demo, MB_OK | MB_ICONINFORMATION);
    } else {
        dispatch(Event::WebCommand(command));
    }
}

/// Fills the open form's fields from an address on the clipboard (the broker's
/// parts, or the push service's); nothing is saved until Save.
fn paste_into_form() {
    use settings_window::{Field, Form};
    let Some(Some(form)) = with(|a| a.settings.form) else { return };
    let clip = win::clipboard_text().unwrap_or_default();
    match form {
        Form::Broker { .. } => match crate::mqtt::parse(&clip) {
            Ok(b) => {
                let default = if b.tls { 8883 } else { 1883 };
                dispatch(Event::SettingsForm(Some(Form::Broker { tls: b.tls })));
                dispatch(Event::SettingsFill(vec![
                    (Field::MqttHost, b.host.clone()),
                    (Field::MqttPort, if b.port == default { String::new() } else { b.port.to_string() }),
                    (Field::MqttUser, b.user.clone().unwrap_or_default()),
                    (Field::MqttPassword, b.password.clone().unwrap_or_default()),
                ]));
                dispatch(Event::MqttNote(None));
            }
            Err(e) => dispatch(Event::MqttNote(Some(e.text().into()))),
        },
        Form::Push { .. } => match crate::push::Config::from_address(&clip) {
            Some(config) => {
                use crate::push::Config;
                dispatch(Event::SettingsForm(Some(Form::Push { service: config.service() })));
                let fill = match config {
                    Config::Ntfy { server, topic, token } => vec![
                        (Field::PushServer, server),
                        (Field::PushTopic, topic),
                        (Field::PushToken, token.unwrap_or_default()),
                    ],
                    Config::Gotify { server, token } => vec![(Field::PushServer, server), (Field::PushToken, token)],
                    Config::Discord { address } | Config::Slack { address } | Config::Webhook { address } => {
                        vec![(Field::PushAddress, address)]
                    }
                };
                dispatch(Event::SettingsFill(fill));
                dispatch(Event::PushStatus(None));
            }
            None => {
                let why = i18n::t("No http:// or https:// address on the clipboard");
                dispatch(Event::PushStatus(Some(settings_window::Status::bad(why))));
            }
        },
        // Their forms have no Paste: there's nothing to take from an address.
        Form::AwayMinutes
        | Form::DayBudgets(_)
        | Form::WebPort
        | Form::WebPin
        | Form::WebActivity(_)
        | Form::WebDevices(_)
        | Form::ExtensionOptions(_) => {}
    }
}

/// Saves what's typed into the open form's fields, and closes it; or says
/// what's wrong and leaves it open.
fn save_form(mut p: settings::Prefs) {
    use settings_window::{Field, Form};
    let Some(Some(form)) = with(|a| a.settings.form) else { return };
    let text = |f: Field| with(|a| a.settings.field_text(f)).unwrap_or_default();
    let done = |p: settings::Prefs| {
        dispatch(Event::SetPrefs(Box::new(p)));
        dispatch(Event::SettingsForm(None));
    };
    match form {
        Form::Broker { tls } => {
            let typed = Some(text(Field::MqttPassword)).filter(|t| !t.is_empty());
            let (host, port, user) = (text(Field::MqttHost), text(Field::MqttPort), text(Field::MqttUser));
            let mut made = crate::mqtt::Broker::new(tls, &host, &port, &user, typed.as_deref());
            // No password typed (nor in an address typed into the host's field): the saved one
            // stays, for the same broker only. It never goes to another.
            let old = p.mqtt_broker.as_deref().and_then(|b| crate::mqtt::parse(b).ok());
            let keeps = made.as_ref().is_ok_and(|n| n.user.is_some() && n.password.is_none());
            if let (Ok(new), Some(saved)) = (&mut made, settings::mqtt_password().filter(|_| keeps)) {
                if !old.is_some_and(|o| crate::mqtt::same_broker(&o, new)) {
                    let why = i18n::t("Type the password again: the broker is another one");
                    dispatch(Event::MqttNote(Some(why.into())));
                    return;
                }
                new.password = Some(saved);
            }
            match made {
                Ok(b) => {
                    settings::set_mqtt_password(b.password.as_deref());
                    p.mqtt_broker = Some(b.shown());
                    done(p);
                    // Connects again with the new broker or password.
                    dispatch(Event::MqttNote(None));
                }
                Err(e) => dispatch(Event::MqttNote(Some(e.text().into()))),
            }
        }
        Form::AwayMinutes => {
            // Digits only; more than the most is the most, nothing typed keeps it as it was.
            if let Ok(minutes) = text(Field::AwayMinutes).trim().parse::<u64>() {
                p.away_minutes = u32::try_from(minutes).unwrap_or(u32::MAX).min(settings::AWAY_MAX);
            }
            done(p);
        }
        Form::WebPort => {
            // Digits only; nothing typed is the default port.
            let typed = text(Field::WebPort);
            let port = match typed.trim() {
                "" => Some(crate::web::server::PORT),
                typed => typed.parse::<u16>().ok().filter(|p| crate::web::companion::PORTS.contains(p)),
            };
            match port {
                Some(port) => {
                    p.web_port = port;
                    done(p);
                    dispatch(Event::WebNote(None));
                }
                None => {
                    let (low, high) = (crate::web::companion::PORTS.start(), crate::web::companion::PORTS.end());
                    dispatch(Event::WebNote(Some(i18n::f("Not a port: {0} to {1}", &[low, high]))));
                }
            }
        }
        // Nothing typed there: Enter closes it.
        Form::WebActivity(_) | Form::WebDevices(_) | Form::ExtensionOptions(_) => dispatch(Event::SettingsForm(None)),
        Form::WebPin => {
            use crate::web::send::{BadPin, PIN_MAX, PIN_MIN, Pin};
            match Pin::new(&text(Field::WebPin)) {
                Ok(pin) => {
                    settings::set_web_pin(Some(&pin));
                    // A new PIN, while on: every phone sends it again.
                    if p.web_send {
                        dispatch(Event::WebCommand(crate::web::companion::Command::Sending(Some(pin))));
                    }
                    done(p);
                    dispatch(Event::WebNote(None));
                }
                Err(bad) => {
                    let why = match bad {
                        BadPin::Length => i18n::f("A PIN of {0} to {1} characters", &[&PIN_MIN, &PIN_MAX]),
                        BadPin::Characters => i18n::t("A PIN on one line, without tabs").into(),
                        BadPin::Failed => i18n::t("Couldn't keep the PIN: Windows gave no random numbers").into(),
                    };
                    dispatch(Event::WebNote(Some(why)));
                }
            }
        }
        Form::DayBudgets(who) => {
            // Digits only, each up to the most; an empty field (or not a number) shares the rest.
            let typed: crate::forecast::DayBudgets = std::array::from_fn(|d| {
                let n = text(Field::DayBudget(d)).trim().parse::<u64>().ok()?;
                Some(u8::try_from(n.min(u64::from(settings::DAY_BUDGET_MAX))).unwrap_or(settings::DAY_BUDGET_MAX))
            });
            p.limits_mut(who).day_budgets = crate::forecast::own_budgets(typed);
            done(p);
        }
        Form::Push { service } => {
            let fields = crate::push::Fields {
                server: text(Field::PushServer),
                topic: text(Field::PushTopic),
                token: text(Field::PushToken),
                address: text(Field::PushAddress),
            };
            // Secrets left empty stay as saved.
            match crate::push::Config::build(service, &fields, p.push.as_ref()) {
                Ok(config) => {
                    p.push = Some(config);
                    done(p);
                    dispatch(Event::PushStatus(None));
                }
                Err(why) => dispatch(Event::PushStatus(Some(settings_window::Status::bad(why)))),
            }
        }
    }
}

/// Carries out a click in the settings window. Runs outside event handling,
/// because some settings ask first or open a file picker.
pub(super) fn settings_click(hwnd: HWND, action: settings_window::Action) {
    use settings::SoundChoice;
    use settings_window::Action;
    let Some(Some(m)) = with(|a| a.settings.model().cloned()) else { return };
    let mut p = m.prefs.clone();
    let set = |p: settings::Prefs| dispatch(Event::SetPrefs(Box::new(p)));
    // The settings as they are after a question or the file picker: while it was
    // open, the widget's menu may have changed some (Mute, Slim), and the copy from
    // before would undo that.
    let after_dialog = |p: settings::Prefs| with(|a| a.prefs.clone()).unwrap_or(p);
    let sound_of = |p: &settings::Prefs, kind: sound::Kind| p.sound(kind).1;
    let set_sound = |p: &mut settings::Prefs, kind: sound::Kind, choice: Option<SoundChoice>| match (kind, choice) {
        (sound::Kind::Cache, choice) => p.cache_sound = choice,
        (sound::Kind::NeedsYou, Some(choice)) => p.needs_sound = choice,
        (sound::Kind::Done, Some(choice)) => p.done_sound = choice,
        (_, None) => {}
    };
    // Plays what `p` has for `kind`, as a preview.
    let preview = |p: &settings::Prefs, kind: sound::Kind| {
        let (from, choice) = p.sound(kind);
        sound::play(from, &choice, p.volume, true);
    };
    match action {
        Action::Page(i) => dispatch(Event::SettingsPage(i)),
        Action::ShowWelcome => dispatch(Event::SettingsPage(settings_window::page::WELCOME)),
        Action::AllSettings => dispatch(Event::SettingsPage(settings_window::page::GENERAL)),
        Action::WelcomeDone => dispatch(Event::SettingsClose),
        Action::Autostart => {
            if let Err(e) = settings::set_autostart(!m.autostart) {
                message(&i18n::f("Couldn't change \"Start with Windows\":\n\n{0}", &[&e]), MB_OK | MB_ICONWARNING);
            }
            dispatch(Event::AutostartChanged(settings::autostart()));
        }
        Action::Interval(secs) => dispatch(Event::SetInterval(secs)),
        Action::Bars(b) => dispatch(Event::SetBars(b)),
        Action::Solid => dispatch(Event::SetSolidBackground(!m.solid)),
        Action::Place(p) => dispatch(Event::SetPlace(p)),
        Action::Taskbars(t) => dispatch(Event::SetTaskbars(t)),
        Action::Display(id) => dispatch(Event::ToggleDisplay(id)),
        Action::Hooks => set_tracking(m.tracking != tracking::State::On),
        Action::CodexHooks => set_codex_hooks(m.codex_hooks.state != tracking::State::On),
        Action::Slim(slim) => {
            p.slim = slim;
            set(p);
        }
        Action::TurnSecs(secs) => {
            p.turn_secs = secs;
            set(p);
        }
        Action::LimitsOf(who) => dispatch(Event::SettingsAgent(who)),
        Action::DailyBudget(who, budget) => {
            p.limits_mut(who).daily_budget = budget;
            set(p);
        }
        Action::WeekBar(bar) => {
            p.week_bar = bar;
            set(p);
        }
        Action::Animations => {
            p.animations = !p.animations;
            set(p);
        }
        Action::Transcripts => {
            p.transcripts = !p.transcripts;
            set(p);
        }
        Action::Wsl => {
            p.wsl = !p.wsl;
            set(p);
        }
        Action::HideArchived => {
            p.hide_archived = !p.hide_archived;
            set(p);
        }
        Action::MonitorOn => {
            let m = &mut p.monitor;
            m.on = !m.on;
            // Switched on with nothing chosen: CPU and memory to start with.
            if m.on && m.chosen() == 0 {
                m.cpu = true;
                m.ram = true;
            }
            set(p);
        }
        Action::Monitor(bit) => {
            use crate::sysmon::{CPU, DISK, GPU, NET, RAM};
            let m = &mut p.monitor;
            match bit {
                CPU => m.cpu = !m.cpu,
                RAM => m.ram = !m.ram,
                GPU => m.gpu = !m.gpu,
                NET => m.net = !m.net,
                DISK => m.disk = !m.disk,
                _ => {}
            }
            set(p);
        }
        Action::MonitorShow(bit, way) => {
            use crate::sysmon::{DISK, GPU, RAM};
            let m = &mut p.monitor;
            let (on, other) = match bit {
                RAM => (&mut m.ram, &mut m.ram_gb),
                GPU => (&mut m.gpu, &mut m.gpu_memory),
                DISK => (&mut m.disk, &mut m.disk_rates),
                _ => return,
            };
            *on = way.is_some();
            if let Some(w) = way {
                *other = w;
            }
            set(p);
        }
        Action::MonitorGraphs => {
            p.monitor.graphs = !p.monitor.graphs;
            set(p);
        }
        Action::GpgTimer => {
            p.gpg_timer = !p.gpg_timer;
            set(p);
        }
        Action::SimulateFiveHour { claude, codex } => {
            p.claude_limits.simulate_five_hour = claude;
            p.codex_limits.simulate_five_hour = codex;
            set(p);
        }
        Action::Bubbles => {
            p.bubbles = !p.bubbles;
            set(p);
        }
        Action::Poll(secs) => {
            p.session_poll_secs = secs;
            set(p);
        }
        Action::WarnWeekly(who, v) => {
            p.limits_mut(who).warn_weekly = v;
            set(p);
        }
        Action::WarnFiveHour(who, v) => {
            p.limits_mut(who).warn_five_hour = v;
            set(p);
        }
        Action::WarnPace(who) => {
            let l = p.limits_mut(who);
            l.warn_pace = !l.warn_pace;
            set(p);
        }
        Action::CountdownAt(v) => {
            p.countdown_at = v;
            set(p);
        }
        Action::NotifyFree(who) => {
            let l = p.limits_mut(who);
            l.notify_free = !l.notify_free;
            set(p);
        }
        Action::Fable => {
            p.fable = !p.fable;
            set(p);
        }
        Action::Claude => {
            p.claude = !p.claude;
            set(p);
        }
        Action::Codex => {
            p.codex = !p.codex;
            set(p);
        }
        Action::CodexAsk => {
            p.codex_ask = !p.codex_ask;
            set(p);
        }
        Action::Copilot(sessions, limit) => {
            p.copilot = sessions;
            p.copilot_limit = limit;
            set(p);
        }
        Action::Forge => {
            p.forge = !p.forge;
            set(p);
        }
        Action::PasteToken(forge, host) => {
            let note = |tone, text: String| {
                dispatch(Event::ForgeNote(Some((host.clone(), settings_window::Status::new(tone, text)))))
            };
            let text = win::clipboard_text().unwrap_or_default();
            let token = text.trim();
            if crate::demo::active() {
                note(settings_window::Tone::Plain, i18n::t("The demo keeps no tokens").into());
            } else if !forge::looks_like_token(token) {
                note(settings_window::Tone::Warn, i18n::t("No token on the clipboard").into());
            } else {
                match forge::save_token(forge, &host, token) {
                    Ok(()) => {
                        // Not left lying around for the next paste.
                        win::empty_clipboard(hwnd);
                        note(settings_window::Tone::Busy, i18n::t("Token saved, checking…").into());
                    }
                    Err(e) => note(settings_window::Tone::Bad, i18n::f("Not saved: {0}", &[&e])),
                }
            }
        }
        Action::RemoveToken(forge, host) => {
            let ask = i18n::f(
                "Remove Trayward's token for {0}? {1} then uses its own login there again.",
                &[&host, &forge::program(forge)],
            );
            if message(&ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                use settings_window::{Status, Tone};
                // The demo's host is made up, but a token saved for one of that name would be real.
                let status = if crate::demo::active() {
                    Status::new(Tone::Plain, i18n::t("The demo keeps no tokens"))
                } else {
                    match forge::remove_token(forge, &host) {
                        Ok(()) => Status::new(Tone::Busy, i18n::t("Token removed, checking…")),
                        Err(e) => Status::new(Tone::Bad, e),
                    }
                };
                dispatch(Event::ForgeNote(Some((host, status))));
            }
        }
        Action::ForgeBubbles => {
            p.forge_bubbles = !p.forge_bubbles;
            // Not neither: without bubbles, merge requests show in the flyout.
            p.forge_flyout |= !p.forge_bubbles;
            set(p);
        }
        Action::ForgeShows { flyout, bubbles } => {
            p.forge_flyout = flyout;
            p.forge_bubbles = bubbles;
            set(p);
        }
        Action::WeekSummary => {
            p.week_summary = !p.week_summary;
            set(p);
        }
        Action::Away => {
            p.away = !p.away;
            set(p);
        }
        Action::AwayAfter(m) => {
            p.away_minutes = m;
            set(p);
        }
        Action::AwayDone => {
            p.away_done = !p.away_done;
            set(p);
        }
        Action::AwayCache => {
            p.away_cache = !p.away_cache;
            set(p);
        }
        Action::AwayReply => {
            // Switching it on sends what the agent writes elsewhere: asked first.
            let ask = i18n::t(
                "Pushes about agent sessions will carry what the agent wrote last. A reply can hold your code, file paths, project names and secrets the agent printed. Your push service gets it and keeps it, and your phone may show it on its lock screen.\n\nInclude the last reply?",
            );
            if p.away_reply || message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                let mut p = after_dialog(p);
                p.away_reply = !p.away_reply;
                set(p);
            }
        }
        Action::Priority(service, kind, priority) => {
            p.priorities.set(service, kind, priority);
            set(p);
        }
        Action::DayBudgetsAuto(who) => {
            p.limits_mut(who).day_budgets = None;
            set(p);
            dispatch(Event::SettingsForm(None));
        }
        Action::TestPush => dispatch(Event::TestPush),
        Action::RemovePush => {
            let ask =
                i18n::t("Remove the push service? Its token or address is forgotten; to use it again, enter it again.");
            if message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                let mut p = after_dialog(p);
                p.push = None;
                set(p);
                dispatch(Event::PushStatus(None));
            }
        }
        Action::RemoveBroker => {
            let ask = i18n::t("Remove the MQTT broker? Its address and password are forgotten; Trayward disconnects.");
            if message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                settings::set_mqtt_password(None);
                let mut p = after_dialog(p);
                p.mqtt_broker = None;
                set(p);
                dispatch(Event::MqttNote(None));
            }
        }
        Action::FormService(service) => {
            dispatch(Event::SettingsForm(Some(settings_window::Form::Push { service })));
            dispatch(Event::PushStatus(None));
        }
        Action::Mqtt => {
            p.mqtt = !p.mqtt;
            set(p);
        }
        Action::Mailbox => {
            p.mailbox = !p.mailbox;
            set(p);
        }
        Action::OwnExtensions => {
            p.own_extensions = !p.own_extensions;
            set(p);
        }
        Action::CiAddon => {
            // Its rows are extensions: without those there's nothing it could show.
            p.ci_addon = !(p.ci_addon && p.own_extensions);
            p.own_extensions |= p.ci_addon;
            set(p);
        }
        Action::LiveView => {
            p.live_view = !p.live_view;
            set(p);
        }
        Action::WebCompanion => {
            // Switching it on opens a page on the network: asked first, with what it shows.
            let ask = i18n::t(
                "The web companion (experimental) is a page on your local network for the phones you pair with it. Paired phones see your limits, your sessions' names and states, and their live views: what the agents write, which can hold your code, file paths and secrets an agent printed.

Trayward listens only on private networks (not on public ones, like a café's), over HTTPS with a certificate of its own, and answers only phones you pair by QR code. Windows Firewall will ask whether to allow Trayward on private networks.

It's an early, experimental feature: it may have security flaws or other bugs. Use it only on a network you trust and that's secured (your home Wi-Fi with a strong password, no guests), never on a shared or public one, and only with your own phones.

Switch on the web companion?",
            );
            if p.web_companion || message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                let mut p = after_dialog(p);
                p.web_companion = !p.web_companion;
                set(p);
            }
        }
        Action::PairPhone => dispatch(Event::OpenPair),
        Action::WebSend(false) => {
            p.web_send = false;
            set(p);
        }
        Action::WebSend(true) if !m.web.pin_set => {
            // A PIN first: then it can be switched on.
            dispatch(Event::WebNote(Some(i18n::t("Set a PIN first, then switch it on").into())));
            dispatch(Event::SettingsForm(Some(settings_window::Form::WebPin)));
        }
        Action::WebSend(true) => {
            let ask = i18n::t(
                "Sending from the phone (experimental) lets the phones you allow type a line of text into your Claude Code sessions that run in a terminal on this PC, and press Enter, while a session waits for a prompt. It's an early, experimental feature and may have security flaws or other bugs: anyone who got around them could run commands on this PC through a session. Use it only with your own phone, on a network you trust and that's secured.

What a session does with a text, it does with its permissions on this PC: in auto mode, or with permissions skipped, without asking you.

Trayward types only when nobody used this PC for 10 seconds and the session's terminal shows its input line empty (other windows in front of it don't matter: it reads the terminal's text), and presses Enter only when the line then shows the text whole. It can't see more of the terminal than that: what you have open there, it may type into.

A phone needs your OK for each device below and the PIN, which it asks for again every 10 minutes; five wrong PINs take its right away. Every text shows a notification here.

Switch on sending from the phone?",
            );
            if p.web_send || message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                let mut p = after_dialog(p);
                p.web_send = true;
                set(p);
            }
        }
        Action::WebAnswer(false) => {
            p.web_answer = false;
            set(p);
        }
        Action::WebAnswer(true) => {
            let ask = i18n::t(
                "Answering from the phone (experimental) lets the phones that may send text also answer a dialog a session shows while it waits for you: allow or refuse a command or an edit once, or pick an option of its question, or type an answer of your own. It works while sending from the phone is on, with the same PIN.

An allowed command runs with your permissions on this PC. The phone shows the dialog as the terminal shows it, and only its one-time options: never one that allows something for good or switches modes. An answer of your own is one line, typed into the question's field and sent only once it shows there whole.

Trayward presses the option's number only when nobody used this PC for 10 seconds and the same dialog still shows. Every answer shows a notification here.

Like sending, it's early and experimental, with the same risks: use it only on a network you trust and that's secured.

Switch on answering from the phone?",
            );
            if p.web_answer || message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                let mut p = after_dialog(p);
                p.web_answer = true;
                set(p);
            }
        }
        Action::MaySend(id, allow) => {
            let name = m.web.devices.iter().find(|d| d.id == id).map(|d| d.name.clone()).unwrap_or_default();
            let ask = i18n::f(
                "Let {0} send text to your sessions? It types into a session that waits for a prompt, after the PIN.",
                &[&name],
            );
            if !allow || message(&ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                web_or_demo(
                    crate::web::companion::Command::MaySend(id, allow),
                    i18n::t("Demo mode: this would now change what the phone may do."),
                );
            }
        }
        Action::RemoveDevice(id) => {
            let name = m.web.devices.iter().find(|d| d.id == id).map(|d| d.name.clone()).unwrap_or_default();
            let ask = i18n::f("Remove {0}? It can't open the page any more until it's paired again.", &[&name]);
            if message(&ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                web_or_demo(
                    crate::web::companion::Command::Revoke(id),
                    i18n::t("Demo mode: this would now remove the phone."),
                );
            }
        }
        Action::RemoveAllDevices => {
            let ask = i18n::t("Remove every paired phone? None can open the page any more until it's paired again.");
            if message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                web_or_demo(
                    crate::web::companion::Command::RevokeAll,
                    i18n::t("Demo mode: this would now remove every paired phone."),
                );
            }
        }
        Action::RenewCertificate => {
            let ask = i18n::t(
                "Make a new certificate? Every phone has to trust the new one: open the page, install its certificate again and remove the old one. Paired phones stay paired.",
            );
            if message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                web_or_demo(
                    crate::web::companion::Command::Renew,
                    i18n::t("Demo mode: this would now make a new certificate."),
                );
            }
        }
        Action::Entry => {}
        Action::ShowActivity(at) => {
            dispatch(Event::SettingsForm(Some(settings_window::Form::WebActivity(at))));
        }
        Action::ShowDevices(at) => {
            dispatch(Event::SettingsForm(Some(settings_window::Form::WebDevices(at))));
        }
        Action::ClearActivity => {
            let ask = i18n::t(
                "Clear the activity log? What phones sent, answered and tried so far is forgotten; it can't be brought back.",
            );
            if message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                if crate::demo::active() {
                    message(i18n::t("Demo mode: this would now clear the activity log."), MB_OK | MB_ICONINFORMATION);
                } else {
                    dispatch(Event::ClearWebActivity);
                }
            }
        }
        Action::ForgetWeb => {
            let ask = i18n::t(
                "Forget the web companion? Every paired phone is removed, the certificate and its keys are deleted, the activity log is cleared, and the web companion is switched off. Remove the certificate from phones that installed it.",
            );
            if message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                if crate::demo::active() {
                    message(
                        i18n::t("Demo mode: this would now forget the web companion's phones and certificate."),
                        MB_OK | MB_ICONINFORMATION,
                    );
                } else {
                    dispatch(Event::WebCommand(crate::web::companion::Command::Forget));
                    dispatch(Event::ClearWebActivity);
                    settings::set_web_pin(None);
                    let mut p = after_dialog(p);
                    p.web_companion = false;
                    p.web_send = false;
                    p.web_answer = false;
                    set(p);
                }
            }
        }
        Action::Extension(id) => {
            match p.extensions_on.iter().position(|on| *on == id) {
                Some(i) => drop(p.extensions_on.remove(i)),
                None => p.extensions_on.push(id),
            }
            set(p);
        }
        Action::PickOption(id, option, pick) => dispatch(Event::PickOption(id, option, pick)),
        Action::ExtensionsFolder => {
            if let Some(dir) = extensions::dir() {
                let _ = std::fs::create_dir_all(&dir);
                stats_window::explore(&dir, false);
            }
        }
        // The demo's path is made up: it opens nothing of the user's.
        Action::ShowExe => {
            if let Some(exe) = std::env::current_exe().ok().filter(|_| !crate::demo::active()) {
                stats_window::explore(&exe, true);
            }
        }
        Action::ShowInstalled => {
            if let Some(exe) = with(|a| a.installed.clone()).flatten() {
                stats_window::explore(&exe, true);
            }
        }
        Action::SwitchCopy => super::procs::switch_to_installed(),
        Action::PasteMailbox => {
            // A path as Explorer copies it ("Copy as path" puts quotes around it).
            let path = mailbox::pasted(&win::clipboard_text().unwrap_or_default());
            // Looked at on a thread: a network folder can take a minute to answer (a NAS
            // that's off), and one in WSL starts its distribution.
            let Some(ctl) = with(|a| SendHwnd::new(a.ctl)) else { return };
            std::thread::spawn(move || {
                let folder = (!path.is_empty() && std::path::Path::new(&path).is_dir()).then_some(path);
                post_boxed(ctl, POSTED_MAILBOX_DIR, folder);
            });
        }
        Action::FindMailbox => {
            p.mailbox_dir = None;
            set(p);
            dispatch(Event::MailboxNote(None));
        }
        Action::TestMqtt => dispatch(Event::MqttTest),
        Action::Edit(form) => {
            dispatch(Event::MqttNote(None));
            dispatch(Event::PushStatus(None));
            dispatch(Event::WebNote(None));
            dispatch(Event::SettingsForm(Some(form)));
        }
        Action::FormTls(tls) => dispatch(Event::SettingsForm(Some(settings_window::Form::Broker { tls }))),
        Action::CancelForm => {
            dispatch(Event::SettingsForm(None));
            dispatch(Event::MqttNote(None));
            dispatch(Event::PushStatus(None));
            dispatch(Event::WebNote(None));
        }
        Action::PasteForm => paste_into_form(),
        Action::SaveForm => save_form(p),
        Action::UpdateCheck => {
            p.update_check = !p.update_check;
            set(p);
        }
        Action::Updates { check, install } => {
            (p.update_check, p.update_install) = (check, install);
            set(p);
        }
        Action::CheckNow => dispatch(Event::CheckUpdate),
        Action::UpdateNow => dispatch(Event::UpdateNow),
        Action::LogLevel(level) => {
            p.log = level;
            set(p);
        }
        Action::OpenLog => {
            if let Some(log) = crate::log::path() {
                // On a thread: it waits for the disk.
                std::thread::spawn(move || {
                    crate::log::flush();
                    // None yet (it was never on): the folder it would be in.
                    match log.exists() {
                        true => shell_open(HSTRING::from(log.as_path())),
                        false => stats_window::show_in_explorer(&log, true),
                    }
                });
            }
        }
        Action::KeepStats => {
            // Switching it off deletes what can't be made again: asked first.
            let ask = i18n::t(
                "Switch off \"Keep statistics\"? What Trayward kept is deleted now: the numbers of sessions whose transcripts Claude Code has already deleted are gone for good. Sessions that still have their transcripts stay in the statistics.",
            );
            if !p.keep_stats || message(ask, MB_YESNO | MB_ICONWARNING) == IDYES {
                let mut p = after_dialog(p);
                p.keep_stats = !p.keep_stats;
                if !p.keep_stats {
                    crate::keep::set_enabled(false);
                    std::thread::spawn(|| {
                        if let Err(e) = crate::keep::delete_all() {
                            message(&e, MB_OK | MB_ICONWARNING);
                        }
                    });
                }
                set(p);
            }
        }
        Action::Open(url) => open_url(&url),
        // Handled by the window: it opens and closes the list.
        Action::Select(_) => {}
        Action::Shows(s) => {
            p.taskbar_shows = s;
            set(p);
        }
        Action::Language(l) => {
            p.language = l;
            set(p);
        }
        Action::Volume(v) => {
            p.volume = v;
            p.muted = false;
            // Let the user hear the new volume.
            sound::play(sound::Kind::Done, &p.done_sound, v, true);
            set(p);
        }
        Action::Mute => {
            p.muted = true;
            set(p);
        }
        Action::Snooze(minutes) => dispatch(Event::Snooze(minutes.map(|m| crate::snooze::until(m, now())))),
        Action::Sound(kind, n) => {
            let choice = match n {
                0 => Some(Some(SoundChoice::Off)),
                1..=3 => Some(Some(SoundChoice::Builtin(n))),
                // The cache's: the same as "needs you".
                settings_window::SAME_SOUND => Some(None),
                // Custom: keep the chosen file, or ask for one.
                _ => match (kind, sound_of(&p, kind)) {
                    (sound::Kind::Cache, file @ SoundChoice::File(_)) if p.cache_sound.is_some() => Some(Some(file)),
                    (sound::Kind::NeedsYou | sound::Kind::Done, file @ SoundChoice::File(_)) => Some(Some(file)),
                    _ => settings_window::pick_wav(hwnd).map(|path| Some(SoundChoice::File(path))),
                },
            };
            if let Some(choice) = choice {
                let mut p = after_dialog(p);
                set_sound(&mut p, kind, choice);
                preview(&p, kind);
                set(p);
            }
        }
        Action::ChooseFile(kind) => {
            if let Some(path) = settings_window::pick_wav(hwnd) {
                let mut p = after_dialog(p);
                set_sound(&mut p, kind, Some(SoundChoice::File(path)));
                preview(&p, kind);
                set(p);
            }
        }
        Action::Play(kind) => preview(&p, kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_asked_once_at_a_time() {
        static ASKED: AtomicBool = AtomicBool::new(false);
        let asking = Asking::start(&ASKED);
        assert!(asking.is_some());
        for click in 2..5 {
            assert!(Asking::start(&ASKED).is_none(), "click {click}");
        }
        // Answered or cancelled: the next click asks again.
        drop(asking);
        assert!(Asking::start(&ASKED).is_some());
    }
}
