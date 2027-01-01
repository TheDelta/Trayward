//! Start-up, the message loop and the window procedures: they turn messages into events.

use super::actions::{set_tracking, settings_click};
use super::views::spawn_stats;
use super::{
    APP, APP_NAME, App, Event, POSTED_BUTTONS, POSTED_CI_ADDON, POSTED_CODEX, POSTED_COPILOT, POSTED_COPILOT_QUOTA,
    POSTED_DOWNLOADED, POSTED_EXTENSIONS, POSTED_FETCHED, POSTED_FORGE, POSTED_INSTALLED, POSTED_LIVE,
    POSTED_LIVE_ANSWERED, POSTED_LIVE_DIALOG, POSTED_MAILBOX, POSTED_MAILBOX_DIR, POSTED_MQTT, POSTED_PROVIDERS,
    POSTED_PUSH, POSTED_SNAPSHOT, POSTED_STATS, POSTED_SWITCHED, POSTED_SYSMON, POSTED_TRACKING, POSTED_UPDATE,
    POSTED_WEB, POSTED_WEB_DIALOG, POSTED_WEB_FEED, POSTED_WEB_SENT, POSTED_WEB_TYPED, POSTED_WEEK, SETTINGS_FOCUS,
    STATE_WRITER, T_ANIMATION, T_BUBBLE, T_FETCH, T_HOUSEKEEPING, T_LAYOUT, T_TIP, WM_APP_ENABLE_TRACKING,
    WM_APP_HIDE_FLYOUT, control_class, dispatch, now, with,
};
use crate::a11y;
use crate::bubble::{self, Bubble};
use crate::flyout::{self, Flyout};
use crate::frame::key_repeats;
use crate::hits::Step;
use crate::hook::{self, HookMessage};
use crate::live_window::{self, LiveWindow};
use crate::pair_window::{self, PairWindow};
use crate::provider::Provider;
use crate::settings_window::{self, SettingsWindow};
use crate::stats_window::{self, StatsWindow};
use crate::widget::{self, Widgets};
use crate::win::{self, SendHwnd, post_boxed};
use crate::{
    codex, collector, copilot, extensions, forge, log, mailbox, menu, settings, store, theme, tip, tracking, uia, usage,
};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, GetMessageW,
    GetWindowThreadProcessId, HTCLIENT, IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW, LoadIconW, MA_NOACTIVATE, MSG,
    PBT_APMRESUMEAUTOMATIC, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetCursor, SetTimer,
    TranslateMessage, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_COPYDATA, WM_DESTROY, WM_DPICHANGED,
    WM_ENDSESSION, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_GETOBJECT, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOLORCHANGE, WM_THEMECHANGED, WM_TIMER, WM_XBUTTONUP, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// Whether this is the only Trayward (or the only demo: the demo may run
/// next to the real app). Holds a mutex until the process ends, or another copy takes over
/// ([`start_next`]).
pub fn single_instance(demo: bool) -> bool {
    let name = if demo { w!("Local\\Trayward.Demo") } else { w!("Local\\Trayward.Singleton") };
    // SAFETY: a plain call; the handle is kept on purpose, not closed here.
    unsafe {
        let mutex = CreateMutexW(None, false, name);
        let only = mutex.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS;
        INSTANCE.store(mutex.map_or(0, |m| m.0 as isize), Ordering::Relaxed);
        only
    }
}

/// The handle of [`single_instance`]'s mutex.
static INSTANCE: AtomicIsize = AtomicIsize::new(0);
/// The copy of Trayward to start once this one is done.
static NEXT: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Looks for the copy that starts with Windows on a thread (it can be on a slow drive).
pub(super) fn find_installed(ctl: HWND) {
    let ctl = SendHwnd::new(ctl);
    std::thread::spawn(move || win::post_boxed(ctl, POSTED_INSTALLED, settings::installed_copy()));
}

/// Ends this Trayward and starts the copy that starts with Windows, after asking: on a thread, as
/// that copy can be on a slow drive.
pub fn switch_to_installed() {
    let Some((ctl, Some(exe))) = with(|a| (SendHwnd::new(a.ctl), a.installed.clone())) else { return };
    static ASKED: AtomicBool = AtomicBool::new(false);
    let Some(asking) = super::actions::Asking::start(&ASKED) else { return };
    std::thread::spawn(move || {
        let _asking = asking;
        if !exe.is_file() {
            super::actions::not_started(&exe, crate::i18n::t("the file isn't there any more"));
        } else if super::actions::confirm_switch(&exe) {
            *NEXT.lock().unwrap_or_else(PoisonError::into_inner) = Some(exe);
            // The same as Exit.
            // SAFETY: a plain message to our own window; gone meanwhile, it just fails.
            let _ = unsafe { PostMessageW(Some(ctl.get()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    });
}

/// Starts the copy that takes over, if one was picked ([`switch_to_installed`]); this one again
/// when Windows won't start it. Called when nothing of this one runs any more.
pub fn start_next() {
    let Some(exe) = NEXT.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
    let mutex = INSTANCE.swap(0, Ordering::Relaxed);
    if mutex != 0 {
        // SAFETY: our own handle, closed once: the next one finds no Trayward running.
        let _ = unsafe { CloseHandle(HANDLE(mutex as *mut _)) };
    }
    if let Err(e) = start_copy(&exe) {
        super::actions::not_started(&exe, &e.to_string());
        let _ = std::env::current_exe().and_then(|mine| start_copy(&mine));
    }
}

/// Starts `exe` in its own folder: this one's may be a build's, which it would keep in use.
fn start_copy(exe: &Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(exe);
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
}

/// The processes with the control window of a running Trayward (or of a demo).
pub fn control_windows(demo: bool) -> Vec<u32> {
    let class = if demo { super::DEMO_CONTROL_CLASS } else { super::CONTROL_CLASS };
    let (mut found, mut last) = (Vec::new(), None);
    // SAFETY: plain queries: the class is a constant string, the out-pointer valid; a window gone
    // meanwhile ends the search.
    unsafe {
        while let Ok(window) = FindWindowExW(None, last, class, PCWSTR::null()) {
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            found.push(pid);
            last = Some(window);
        }
    }
    found
}

/// Message id Explorer broadcasts when the taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

// ---------- startup and the message loop ----------

pub fn run() {
    // SAFETY: process start-up: single-instance mutex, COM, window classes, windows.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // First of all, so what goes wrong from here on is logged. The demo keeps none.
        if !crate::demo::active() {
            let by_exe = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from));
            let folders: Vec<PathBuf> = by_exe.into_iter().chain(trayward_core::os::data_dir()).collect();
            log::start(&folders, settings::prefs().log, super::ABOUT);
        }
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        for (class, proc_, style) in [
            (control_class(), ctl_proc as WndProc, Default::default()),
            (widget::CLASS, widget_proc as WndProc, Default::default()),
            (flyout::CLASS, flyout_proc as WndProc, CS_DROPSHADOW),
            (bubble::CLASS, bubble_proc as WndProc, CS_DROPSHADOW),
            (tip::CLASS, tip_proc as WndProc, CS_DROPSHADOW),
            (settings_window::CLASS, settings_proc as WndProc, Default::default()),
            (stats_window::CLASS, stats_proc as WndProc, Default::default()),
            (live_window::CLASS, live_proc as WndProc, Default::default()),
            (pair_window::CLASS, pair_proc as WndProc, Default::default()),
        ] {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: instance.into(),
                lpszClassName: class,
                hCursor: arrow,
                hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
                style,
                ..Default::default()
            };
            RegisterClassW(&wc);
        }
        let Ok(ctl) =
            CreateWindowExW(WS_EX_TOOLWINDOW, control_class(), APP_NAME, WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        else {
            log::error("app", "its window couldn't be made, so it can't run");
            log::end();
            return;
        };

        if !crate::demo::active() {
            // On a thread: the exe it names can be on a slow drive.
            std::thread::spawn(settings::repair_autostart);
        }
        let config_dir = usage::config_dir();
        // Our hooks point at this exe; if it moved, point them at the new place.
        if tracking::current(&config_dir) == tracking::State::Outdated {
            // (The error's own text could hold a path.)
            let set = tracking::set(&config_dir, true);
            log::state("hooks", set.is_err().then_some("they couldn't be pointed at where this exe is now"));
        }
        // The Welcome page on the first start and after an update from a Trayward without
        // it; the demo never shows it on its own (nor keeps the version).
        let welcome = match crate::demo::active() {
            true => crate::welcome::Welcome { show: false, mark: false },
            false => crate::welcome::welcome(settings::settings_version()),
        };
        if welcome.mark {
            settings::set_settings_version();
        }
        let saved = store::load();
        let came_back = crate::updater::failed(std::env::args());
        if came_back.is_some() {
            log::error("updating", "the new version didn't start: this one was put back");
        }
        let mailbox_found = saved.mailbox_found.clone();
        let mut flyout = Flyout::new();
        flyout.create();
        let mut bubble = Bubble::new();
        bubble.create();
        let mut tip = tip::Tip::new();
        tip.create();
        let widget_options = widget::Options {
            bars: settings::bars(),
            solid: settings::solid_background(),
            place: settings::place(),
            taskbars: settings::taskbars(),
            chosen: settings::chosen_displays(),
        };
        let uia_active = Arc::new(AtomicBool::new(
            needs_uia(&widget_options) || widget_options.taskbars != settings::Taskbars::Main,
        ));
        let prefs = settings::prefs();
        crate::i18n::set(prefs.language);
        let codex_on = Arc::new(AtomicBool::new(prefs.codex));
        let codex_ask = trayward_core::codex_ask::Ask::default();
        let codex_heard = trayward_core::codex_heard::Heard::default();
        codex_ask.on.store(prefs.codex && prefs.codex_ask, Ordering::Relaxed);
        let copilot_on = Arc::new(AtomicBool::new(prefs.copilot));
        let mailbox_on = Arc::new(AtomicBool::new(prefs.mailbox));
        let mailbox_dir = Arc::new(Mutex::new(prefs.mailbox_dir.clone()));
        let mailbox_poke = Arc::new(AtomicBool::new(false));
        let extensions_on = Arc::new(AtomicBool::new(prefs.own_extensions));
        let extensions_poke = Arc::new(AtomicBool::new(false));
        let ci_addon_on = Arc::new(AtomicBool::new(prefs.own_extensions && prefs.ci_addon));
        copilot::set_on(prefs.copilot);
        crate::stats::set_claude_on(prefs.claude);
        trayward_core::codex_stats::set_on(prefs.codex);
        let copilot_quota_on = Arc::new(AtomicBool::new(prefs.copilot && prefs.copilot_limit));
        let copilot_poke = Arc::new(AtomicBool::new(false));
        let forge_on = Arc::new(AtomicBool::new(prefs.forge));
        let forge_poke = Arc::new(AtomicU64::new(0));
        let forge_folders: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let poll_ms = prefs.session_poll_secs * 1000;
        let mqtt_ctl = SendHwnd::new(ctl);
        // The web companion's thread, off until configured; the demo has none: it never
        // listens on the network and never touches the certificate store. Its page is
        // shared: the server's threads read it, the app writes it.
        let web_page = Arc::new(crate::web::page::Page::new(crate::web::site::FILES));
        // What a phone sends a session goes to the UI thread, which has it typed (or not); the
        // request's thread waits for what became of it.
        let sent_ctl = SendHwnd::new(ctl);
        web_page.set_sender(Box::new(move |job| {
            let (reply, answer) = std::sync::mpsc::channel();
            let deadline = std::time::Instant::now() + trayward_core::terminal::jobs::START_BY;
            post_boxed(sent_ctl, POSTED_WEB_SENT, (job, reply, deadline));
            answer
                .recv_timeout(trayward_core::terminal::jobs::SEND_WAIT)
                .unwrap_or(Err(crate::web::router::NotNow::Failed))
        }));
        let web = (!crate::demo::active()).then(|| {
            let web_ctl = SendHwnd::new(ctl);
            let site: Arc<dyn crate::web::router::Site> = Arc::clone(&web_page) as _;
            crate::web::companion::spawn(
                crate::web::companion::System::new(crate::web::cert::STORE, site),
                saved.web_devices.clone(),
                move |report| post_boxed(web_ctl, POSTED_WEB, report),
            )
        });
        let monitor_ctl = SendHwnd::new(ctl);
        // A contrast theme's colours, before anything is drawn.
        theme::refresh();
        let app = App {
            ctl,
            widgets: Widgets::new(),
            flyout,
            dark: theme::system_dark(),
            apps_dark: theme::apps_dark(),
            usage: saved.usage,
            fetched_at: saved.fetched_at,
            error: None,
            fetching: false,
            refresh: Default::default(),
            interval: settings::interval(),
            plan: saved.plan,
            history: saved.history,
            warned: saved.warned,
            snoozed_until: saved.snoozed_until,
            pinned: saved.pinned,
            summary_week: saved.summary_week,
            weeks: saved.weeks,
            limit_weeks: saved.limit_weeks,
            codex_limits: saved.codex_limits,
            settings_agent: Provider::Claude,
            week_bubble: None,
            week_pending: None,
            push_status: None,
            away_pending: crate::away::Waiting::default(),
            read_at: None,
            // A release found before the restart, unless this is it (or newer) now.
            // The demo never asks: it makes one up, to show where it appears.
            update: match crate::demo::active() {
                true => crate::demo::release(super::VERSION),
                false => saved.update.filter(|r| crate::update::still_newer(r, super::VERSION)),
            },
            kept_at: None,
            mqtt: crate::mqtt::Publisher::new(crate::mqtt::spawn(move |s| post_boxed(mqtt_ctl, POSTED_MQTT, s))),
            mqtt_status: None,
            mqtt_note: None,
            mqtt_stopped: None,
            keeping: Arc::new(AtomicBool::new(false)),
            update_checked: saved.update_checked,
            update_announced: saved.update_announced,
            update_skipped: saved.update_skipped,
            update_checking: false,
            update_error: None,
            updater: crate::updater::State {
                error: came_back.as_deref().map(crate::updater::came_back),
                ..Default::default()
            },
            update_failed: came_back.or(saved.update_failed),
            free_held: Default::default(),
            codex_free_held: Default::default(),
            codex: codex::Snapshot::default(),
            codex_on: codex_on.clone(),
            codex_ask: codex_ask.clone(),
            codex_heard: codex_heard.clone(),
            copilot: Vec::new(),
            copilot_on: copilot_on.clone(),
            copilot_quota: None,
            copilot_error: None,
            copilot_quota_on: copilot_quota_on.clone(),
            copilot_poke: copilot_poke.clone(),
            providers_found: None,
            claude_absent: false,
            extensions: extensions::Snapshot::default(),
            extensions_on: extensions_on.clone(),
            extensions_poke: extensions_poke.clone(),
            // The demo starts nothing, and shows it running.
            ci_addon: if crate::demo::active() {
                trayward_core::addon::State::Running
            } else {
                trayward_core::addon::State::Checking
            },
            ci_addon_on: ci_addon_on.clone(),
            mailbox: mailbox::Snapshot::default(),
            mailbox_on: mailbox_on.clone(),
            mailbox_dir: mailbox_dir.clone(),
            mailbox_note: None,
            forge_note: None,
            mailbox_poke: mailbox_poke.clone(),
            mailbox_search: None,
            mailbox_found: mailbox_found.clone(),
            autostart: false,
            installed: None,
            writer: {
                let w = store::Writer::spawn();
                STATE_WRITER.with(|s| *s.borrow_mut() = Some(w.clone()));
                w
            },
            forge: forge::Snapshot::default(),
            forge_on: forge_on.clone(),
            forge_poke: forge_poke.clone(),
            forge_folders: forge_folders.clone(),
            sessions: saved.sessions,
            tracking: tracking::current(&config_dir),
            collector: collector::spawn(&config_dir, win::poster(SendHwnd::new(ctl), POSTED_SNAPSHOT)),
            stats_jobs: spawn_stats(SendHwnd::new(ctl)),
            config_dir,
            widget_options,
            vscode_exe: None,
            refresh_started: None,
            awaiting_snapshot: false,
            animating: false,
            focus: None,
            vscode_pids: HashMap::new(),
            monitor_on: {
                let on = crate::sysmon::spawn(move |s| post_boxed(monitor_ctl, POSTED_SYSMON, s));
                on.store(prefs.monitor.bits(), Ordering::Relaxed);
                on
            },
            monitor: VecDeque::new(),
            started: Instant::now(),
            sessions_read: false,
            gpg: crate::gpg::Timer::new(saved.gpg_unlocked),
            gpg_check: None,
            prefs,
            bubble,
            tip,
            settings: SettingsWindow::new(),
            stats: StatsWindow::new(),
            live: LiveWindow::new(),
            live_watch: None,
            live_gen: 0,
            stats_closed_at: None,
            web,
            web_state: Default::default(),
            web_devices: saved.web_devices,
            web_note: None,
            live_dialogs: Default::default(),
            jobs: Default::default(),
            web_activity: saved.web_activity,
            web_log: Default::default(),
            pair: PairWindow::new(),
            pairing: None,
            pair_known: Vec::new(),
            web_feeds: crate::web::page::Feeds::new(Arc::clone(&web_page)),
            web_page,
            uia_active: uia_active.clone(),
            sounds: crate::sounds::Gate::default(),
            cache_warned: HashMap::new(),
        };
        uia::spawn(SendHwnd::new(ctl), POSTED_BUTTONS, uia_active);
        find_installed(ctl);
        codex::spawn(
            win::poster(SendHwnd::new(ctl), POSTED_CODEX),
            codex_on,
            codex_ask,
            codex_heard,
            tracking::exe_path().ok(),
        );
        copilot::spawn(win::poster(SendHwnd::new(ctl), POSTED_COPILOT), copilot_on);
        // The sessions' folders (as for merge requests) say where the mailbox is.
        mailbox::spawn(
            win::poster(SendHwnd::new(ctl), POSTED_MAILBOX),
            mailbox_on,
            mailbox_poke,
            mailbox_dir,
            forge_folders.clone(),
            mailbox_found.map(PathBuf::from),
        );
        extensions::spawn(win::poster(SendHwnd::new(ctl), POSTED_EXTENSIONS), extensions_on, extensions_poke);
        if !crate::demo::active() {
            crate::ci_addon::spawn(win::poster(SendHwnd::new(ctl), POSTED_CI_ADDON), ci_addon_on);
        }
        copilot::spawn_quota(win::poster(SendHwnd::new(ctl), POSTED_COPILOT_QUOTA), copilot_quota_on, copilot_poke);
        forge::spawn(win::poster(SendHwnd::new(ctl), POSTED_FORGE), forge_on, forge_poke, forge_folders);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        APP.with(|cell| *cell.borrow_mut() = Some(app));

        SetTimer(Some(ctl), T_LAYOUT, 1000, None);
        SetTimer(Some(ctl), T_HOUSEKEEPING, poll_ms, None);
        dispatch(Event::Housekeeping);
        dispatch(Event::FetchDue);
        // Connects to the MQTT broker, if one is set up.
        dispatch(Event::MqttNote(None));
        // Starts the web companion, if it's on.
        with(|a| a.configure_web());
        if welcome.show || crate::welcome::asked(std::env::args().skip(1)) {
            dispatch(Event::OpenSettings);
            dispatch(Event::SettingsPage(crate::settings_window::page::WELCOME));
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // However the loop ended (Exit, WM_CLOSE): what's waiting reaches the disk.
        if let Some(app) = APP.with(|cell| cell.borrow_mut().take()) {
            app.save();
            app.writer.flush();
            if let Some(at) = app.mqtt_stopped {
                std::thread::sleep(super::MQTT_GOODBYE.saturating_sub(at.elapsed()));
            }
        }
        log::end();
    }
}

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// Whether the widget needs UI Automation for its own settings: the room for
/// the bars, or the Widgets button's place.
pub(super) fn needs_uia(o: &widget::Options) -> bool {
    o.bars == settings::Bars::Auto || o.place == settings::Place::Widgets
}

/// Saves the state now and waits until it's on disk (Windows is ending the session).
fn flush_state() {
    // Busy: its latest save (half a minute old at most) is written all the same.
    with(|a| a.save());
    STATE_WRITER.with(|s| {
        if let Some(w) = s.borrow().as_ref() {
            w.flush();
        }
    });
}

/// Whether `wp` (a WM_KEYDOWN's) is one of `keys`.
fn key_in(wp: WPARAM, keys: &[VIRTUAL_KEY]) -> bool {
    keys.iter().any(|k| wp.0 == usize::from(k.0))
}

/// A text field (an edit control) sends this (in WM_COMMAND) when it gets the keyboard focus.
const EN_SETFOCUS: usize = 0x0100;

fn mouse_pos(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

fn track_leave(hwnd: HWND) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: valid struct for our own window.
    let _ = unsafe { TrackMouseEvent(&mut tme) };
}

unsafe extern "system" fn ctl_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            match wp.0 {
                T_LAYOUT => dispatch(Event::LayoutTick),
                T_HOUSEKEEPING => dispatch(Event::Housekeeping),
                T_ANIMATION => dispatch(Event::AnimationTick),
                T_BUBBLE => {
                    // SAFETY: our own one-shot timer.
                    let _ = unsafe { KillTimer(Some(hwnd), T_BUBBLE) };
                    dispatch(Event::BubbleTimeout);
                }
                T_TIP => {
                    // SAFETY: our own one-shot timer.
                    let _ = unsafe { KillTimer(Some(hwnd), T_TIP) };
                    dispatch(Event::TipDue);
                }
                T_FETCH => {
                    // SAFETY: our own one-shot timer.
                    let _ = unsafe { KillTimer(Some(hwnd), T_FETCH) };
                    dispatch(Event::FetchDue);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_COPYDATA => {
            // Any program can send this message, and with nothing in it.
            if lp.0 == 0 {
                return LRESULT(0);
            }
            // SAFETY: for WM_COPYDATA, Windows copies the sender's COPYDATASTRUCT and its
            // data into this process; lParam (checked above) points to it during this call.
            let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            if cds.dwData != win::HOOK_COPYDATA_TAG || cds.cbData as usize > hook::MAX_MESSAGE || cds.lpData.is_null() {
                return LRESULT(0);
            }
            // SAFETY: the sender guarantees cbData bytes at lpData for the duration of the call.
            let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
            match serde_json::from_slice::<HookMessage>(bytes) {
                Ok(m) if !hook::valid_session_id(&m.session_id) => LRESULT(0),
                Ok(m) => {
                    dispatch(Event::Hook(Box::new(m)));
                    LRESULT(1)
                }
                Err(_) => LRESULT(0),
            }
        }
        win::WM_POSTED => {
            if let Some((kind, value)) = win::take_posted(hwnd) {
                posted(kind, value);
            }
            LRESULT(0)
        }
        WM_APP_ENABLE_TRACKING => {
            set_tracking(true);
            LRESULT(0)
        }
        // A contrast theme switched on or off, or its colours changed: WM_SYSCOLORCHANGE.
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            dispatch(Event::ThemeChanged);
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if wp.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                dispatch(Event::Resumed);
            }
            LRESULT(1)
        }
        // Windows shuts down, restarts or logs off: the state goes to disk now,
        // the process may end without the message loop finishing.
        WM_QUERYENDSESSION => {
            flush_state();
            LRESULT(1)
        }
        WM_ENDSESSION => {
            // 0: the shutdown was called off, and Trayward runs on (and logs on).
            if wp.0 != 0 {
                flush_state();
                log::end();
            }
            LRESULT(0)
        }
        // Asked to close (`npm run stop` posts WM_CLOSE here): as Exit in the menu.
        // taskkill without /F doesn't reach this hidden window.
        WM_CLOSE => {
            dispatch(Event::Exit);
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends our message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
            if taskbar_created != 0 && msg == taskbar_created {
                dispatch(Event::TaskbarCreated);
                return LRESULT(0);
            }
            // SAFETY: default handling.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
    }
}

/// What a background thread sent with `post_boxed`, by its kind. A value of
/// another type than its kind's is dropped.
fn posted(kind: u32, value: Box<dyn std::any::Any + Send>) {
    fn boxed<T: 'static>(value: Box<dyn std::any::Any + Send>) -> Option<Box<T>> {
        value.downcast().ok()
    }
    let event = match kind {
        POSTED_FETCHED => boxed(value).map(Event::Fetched),
        POSTED_SNAPSHOT => boxed(value).map(Event::Snapshot),
        POSTED_STATS => boxed(value).map(Event::StatsData),
        POSTED_LIVE => boxed(value).map(Event::LiveFeed),
        POSTED_WEB => boxed(value).map(Event::Web),
        POSTED_WEB_FEED => boxed(value).map(Event::WebFeed),
        POSTED_WEB_SENT => boxed(value).map(Event::WebJob),
        POSTED_WEB_TYPED => boxed(value).map(Event::WebTyped),
        POSTED_LIVE_DIALOG => boxed(value).map(Event::LiveDialog),
        POSTED_LIVE_ANSWERED => boxed(value).map(Event::LiveAnswered),
        POSTED_WEB_DIALOG => boxed(value).map(Event::WebDialog),
        POSTED_MQTT => boxed(value).map(Event::MqttStatus),
        POSTED_UPDATE => boxed(value).map(Event::Update),
        POSTED_DOWNLOADED => boxed(value).map(Event::Downloaded),
        POSTED_SYSMON => boxed(value).map(|s| Event::Monitor(*s)),
        POSTED_PUSH => boxed(value).map(Event::Pushed),
        POSTED_WEEK => boxed(value).map(Event::Week),
        POSTED_FORGE => boxed(value).map(Event::Forge),
        POSTED_MAILBOX => boxed(value).map(Event::Mailbox),
        POSTED_EXTENSIONS => boxed(value).map(Event::Extensions),
        POSTED_CI_ADDON => boxed(value).map(|s| Event::CiAddon(*s)),
        POSTED_MAILBOX_DIR => boxed::<Option<String>>(value).map(|path| Event::MailboxPasted(*path)),
        POSTED_COPILOT => boxed(value).map(|s| Event::Copilot(*s)),
        POSTED_COPILOT_QUOTA => boxed(value).map(|q| Event::CopilotQuota(*q)),
        POSTED_CODEX => boxed(value).map(Event::Codex),
        POSTED_BUTTONS => boxed(value).map(|e| Event::Edges(*e)),
        POSTED_PROVIDERS => boxed::<crate::settings_window::Agents>(value).map(|a| Event::ProvidersFound(*a)),
        POSTED_INSTALLED => boxed(value).map(|exe| Event::Installed(*exe)),
        POSTED_TRACKING => boxed(value).map(|s| Event::TrackingChanged(*s)),
        POSTED_SWITCHED => boxed::<Result<(), String>>(value).and_then(|r| r.err()).map(Event::NotSwitched),
        _ => None,
    };
    if let Some(event) = event {
        dispatch(event);
    }
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            dispatch(Event::WidgetHover(hwnd, true));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            dispatch(Event::WidgetHover(hwnd, false));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            dispatch(Event::WidgetClick(hwnd));
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            dispatch(Event::WidgetMenu(hwnd));
            dispatch(Event::FlyoutHide);
            if let Some((ctl, prefs, snoozed, update)) =
                with(|a| (a.ctl, a.prefs.clone(), a.snoozed_until.filter(|u| *u > now()), a.shown_update().cloned()))
            {
                let other = with(|a| a.installed.is_some()).unwrap_or_default();
                menu::show(ctl, &prefs, snoozed, update.as_ref(), other);
            }
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn flyout_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // Alt+F4: hidden like any other way of closing it, never destroyed (it's made once).
        WM_CLOSE => {
            dispatch(Event::FlyoutHide);
            LRESULT(0)
        }
        WM_PAINT => {
            if with(|a| a.flyout.paint(hwnd)).is_none() {
                // Busy: validate now, repaint once the current event is handled.
                // SAFETY: our own window.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
                dispatch(Event::FlyoutPaint);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            dispatch(Event::FlyoutMouse(Some(mouse_pos(lp))));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            dispatch(Event::FlyoutMouse(None));
            LRESULT(0)
        }
        WM_SETCURSOR if with(|a| a.flyout.hovering()) == Some(true) => {
            // SAFETY: system cursor.
            unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_pos(lp);
            dispatch(Event::FlyoutClick(x, y));
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = mouse_pos(lp);
            dispatch(Event::FlyoutRightClick(x, y));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            dispatch(Event::FlyoutWheel((wp.0 >> 16) as u16 as i16));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_ESCAPE.0) => {
            dispatch(Event::FlyoutHide);
            LRESULT(0)
        }
        // Tab and Shift+Tab: from area to area; Up and Down: from row to row.
        WM_KEYDOWN if key_in(wp, &[VK_TAB, VK_UP, VK_DOWN]) => {
            let (step, rows) = match VIRTUAL_KEY(wp.0 as u16) {
                VK_TAB => (Step::of(win::shift_down()), false),
                VK_UP => (Step::Back, true),
                _ => (Step::Next, true),
            };
            dispatch(Event::FlyoutFocus(step, rows));
            LRESULT(0)
        }
        WM_KEYDOWN if key_in(wp, &[VK_RETURN, VK_SPACE]) => {
            if !key_repeats(lp) {
                dispatch(Event::FlyoutEnter);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if u32::from(wp.0 as u16) == WA_INACTIVE {
                // Activation changes arrive in the middle of other calls; hide afterwards.
                // SAFETY: posting to our own window.
                let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_HIDE_FLYOUT, WPARAM(0), LPARAM(0)) };
            }
            LRESULT(0)
        }
        WM_APP_HIDE_FLYOUT => {
            dispatch(Event::FlyoutHide);
            LRESULT(0)
        }
        // Screen readers: the provider, and what they do with an area.
        // SAFETY: default handling.
        WM_GETOBJECT => a11y::answer(hwnd, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
        a11y::WM_INVOKE => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                dispatch(Event::FlyoutInvoke(i, key));
            }
            LRESULT(0)
        }
        a11y::WM_FOCUS => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                dispatch(Event::FlyoutFocusOn(i, key));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            a11y::forget(hwnd);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn tip_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            if with(|a| a.tip.paint(hwnd)).is_none() {
                // SAFETY: our own window; it is repainted when shown again.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // Asked to close (by another program): it stays, hidden when the pointer
        // leaves; destroyed, no tooltip could show again until the next start.
        WM_CLOSE => LRESULT(0),
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn bubble_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            if with(|a| a.bubble.paint(hwnd)).is_none() {
                // SAFETY: our own window; it is repainted when shown again.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // Asked to close (by another program): hidden, not destroyed, or no
        // bubble could show again until the next start.
        WM_CLOSE => {
            dispatch(Event::BubbleTimeout);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            dispatch(Event::BubbleMouse);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            dispatch(Event::BubbleLeave);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            // SAFETY: system cursor.
            unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            dispatch(Event::BubbleClick);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            dispatch(Event::BubbleDismiss);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn stats_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            if with(|a| a.stats.paint(hwnd)).is_none() {
                // SAFETY: our own window.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
                dispatch(Event::StatsPaint);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            dispatch(Event::StatsMouse(Some(mouse_pos(lp))));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            dispatch(Event::StatsMouse(None));
            LRESULT(0)
        }
        WM_SETCURSOR if with(|a| a.stats.hovering()) == Some(true) && (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            // SAFETY: system cursor.
            unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_pos(lp);
            dispatch(Event::StatsClick(x, y));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            dispatch(Event::StatsWheel((wp.0 >> 16) as u16 as i16));
            LRESULT(0)
        }
        WM_TIMER if wp.0 == stats_window::SCROLL_TIMER => {
            dispatch(Event::StatsTick);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == stats_window::LOAD_TIMER => {
            dispatch(Event::StatsPaint);
            LRESULT(0)
        }
        // The mouse's back button.
        WM_XBUTTONUP if (wp.0 >> 16) & 0xFFFF == 1 => {
            dispatch(Event::StatsBack);
            LRESULT(1)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_BACK.0) => {
            dispatch(Event::StatsBackspace);
            LRESULT(0)
        }
        // Ctrl+V pastes into the search.
        WM_KEYDOWN if wp.0 == usize::from(b'V') && win::ctrl_down() => {
            if let Some(text) = win::clipboard_text() {
                dispatch(Event::StatsType(text));
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_TAB.0) => {
            dispatch(Event::StatsFocus(Step::of(win::shift_down())));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_RETURN.0) => {
            if !key_repeats(lp) {
                dispatch(Event::StatsEnter);
            }
            LRESULT(0)
        }
        // Space clicks the focused area, or is typed into the search (held down: typed).
        WM_CHAR if wp.0 == usize::from(b' ') && !key_repeats(lp) => {
            dispatch(Event::StatsSpace);
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                dispatch(Event::StatsType(ch.to_string()));
            }
            LRESULT(0)
        }
        WM_KEYDOWN if [VK_PRIOR, VK_NEXT, VK_HOME, VK_END, VK_UP, VK_DOWN].iter().any(|k| wp.0 == usize::from(k.0)) => {
            let page = stats_window::StatsWindow::page_height();
            let dy = match VIRTUAL_KEY(wp.0 as u16) {
                VK_PRIOR => -page,
                VK_NEXT => page,
                VK_HOME => -1e6,
                VK_END => 1e6,
                VK_UP => -40.0,
                _ => 40.0,
            };
            dispatch(Event::StatsScroll(dy));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_ESCAPE.0) => {
            dispatch(Event::StatsEscape);
            LRESULT(0)
        }
        WM_CLOSE => {
            dispatch(Event::StatsClose);
            LRESULT(0)
        }
        // Screen readers: the provider, and what they do with an area.
        // SAFETY: default handling.
        WM_GETOBJECT => a11y::answer(hwnd, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
        a11y::WM_INVOKE => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                dispatch(Event::StatsInvoke(i, key));
            }
            LRESULT(0)
        }
        a11y::WM_FOCUS => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                dispatch(Event::StatsFocusOn(i, key));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            a11y::forget(hwnd);
            // SAFETY: default handling.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_DPICHANGED => {
            crate::frame::take_suggested(hwnd, lp);
            dispatch(Event::StatsPaint);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// The live view's window: its messages become [`live_window::Input`]s.
unsafe extern "system" fn live_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use live_window::Input;
    let live = |input: Input| dispatch(Event::Live(input));
    match msg {
        WM_PAINT => {
            if with(|a| a.live.paint(hwnd)).is_none() {
                // Busy: validate now, repaint once the current event is handled.
                // SAFETY: our own window.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
                live(Input::Paint);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            live(Input::Resized);
            LRESULT(0)
        }
        // Never smaller than its content needs.
        WM_GETMINMAXINFO if lp.0 != 0 => {
            // SAFETY: GetDpiForWindow on our own window.
            let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) }.max(96);
            let (w, h) = crate::frame::outer_size(live_window::MIN_W, live_window::MIN_H, dpi, live_window::STYLE);
            // SAFETY: for WM_GETMINMAXINFO, lParam (checked above) points to a MINMAXINFO to fill in.
            let info = unsafe { &mut *(lp.0 as *mut windows::Win32::UI::WindowsAndMessaging::MINMAXINFO) };
            info.ptMinTrackSize.x = w;
            info.ptMinTrackSize.y = h;
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            live(Input::Mouse(Some(mouse_pos(lp))));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            live(Input::Mouse(None));
            LRESULT(0)
        }
        WM_SETCURSOR if with(|a| a.live.hovering()) == Some(true) && (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            // SAFETY: system cursor.
            unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_pos(lp);
            live(Input::Click(x, y));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            live(Input::Wheel((wp.0 >> 16) as u16 as i16));
            LRESULT(0)
        }
        WM_TIMER if wp.0 == live_window::SCROLL_TIMER => {
            live(Input::Tick);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_TAB.0) => {
            live(Input::Focus(Step::of(win::shift_down())));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_RETURN.0) => {
            if !key_repeats(lp) {
                live(Input::Enter);
            }
            LRESULT(0)
        }
        WM_CHAR if wp.0 == usize::from(b' ') => {
            if !key_repeats(lp) {
                live(Input::Enter);
            }
            LRESULT(0)
        }
        WM_KEYDOWN if key_in(wp, &[VK_PRIOR, VK_NEXT, VK_HOME, VK_END, VK_UP, VK_DOWN]) => {
            let page = with(|a| a.live.page_height()).unwrap_or(400.0);
            let dy = match VIRTUAL_KEY(wp.0 as u16) {
                VK_PRIOR => -page,
                VK_NEXT => page,
                VK_HOME => -1e9,
                VK_END => 1e9,
                VK_UP => -40.0,
                _ => 40.0,
            };
            live(Input::Scroll(dy));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_ESCAPE.0) => {
            live(Input::Close);
            LRESULT(0)
        }
        WM_CLOSE => {
            live(Input::Close);
            LRESULT(0)
        }
        // Screen readers: the provider, and what they do with an area.
        // SAFETY: default handling.
        WM_GETOBJECT => a11y::answer(hwnd, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
        a11y::WM_INVOKE => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                live(Input::Invoke(i, key));
            }
            LRESULT(0)
        }
        a11y::WM_FOCUS => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                live(Input::FocusOn(i, key));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            a11y::forget(hwnd);
            // SAFETY: default handling.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_DPICHANGED => {
            crate::frame::take_suggested(hwnd, lp);
            live(Input::Resized);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn pair_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use pair_window::Input;
    let pair = |input: Input| dispatch(Event::Pair(input));
    match msg {
        WM_PAINT => {
            if with(|a| a.pair.paint(hwnd)).is_none() {
                // Busy: validate now, repaint once the current event is handled.
                // SAFETY: our own window.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
                pair(Input::Paint);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            pair(Input::Mouse(Some(mouse_pos(lp))));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            pair(Input::Mouse(None));
            LRESULT(0)
        }
        WM_SETCURSOR if with(|a| a.pair.hovering()) == Some(true) && (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            // SAFETY: system cursor.
            unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_pos(lp);
            pair(Input::Click(x, y));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_TAB.0) => {
            pair(Input::Focus(Step::of(win::shift_down())));
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_RETURN.0) => {
            if !key_repeats(lp) {
                pair(Input::Enter);
            }
            LRESULT(0)
        }
        WM_CHAR if wp.0 == usize::from(b' ') => {
            if !key_repeats(lp) {
                pair(Input::Enter);
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_ESCAPE.0) => {
            pair(Input::Close);
            LRESULT(0)
        }
        WM_CLOSE => {
            pair(Input::Close);
            LRESULT(0)
        }
        // Screen readers: the provider, and what they do with an area.
        // SAFETY: default handling.
        WM_GETOBJECT => a11y::answer(hwnd, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
        a11y::WM_INVOKE => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                pair(Input::Invoke(i, key));
            }
            LRESULT(0)
        }
        a11y::WM_FOCUS => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                pair(Input::FocusOn(i, key));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            a11y::forget(hwnd);
            // SAFETY: default handling.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_DPICHANGED => {
            crate::frame::take_suggested(hwnd, lp);
            pair(Input::Paint);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            if with(|a| a.settings.paint(hwnd)).is_none() {
                // Busy: validate now, repaint once the current event is handled.
                // SAFETY: our own window.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None) };
                dispatch(Event::SettingsPaint);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            dispatch(Event::SettingsMouse(Some(mouse_pos(lp))));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            dispatch(Event::SettingsMouse(None));
            LRESULT(0)
        }
        // Over the window itself (a text field shows its own cursor).
        WM_SETCURSOR
            if wp.0 == hwnd.0 as usize
                && with(|a| a.settings.hovering()) == Some(true)
                && (lp.0 & 0xFFFF) as u32 == HTCLIENT =>
        {
            // SAFETY: system cursor.
            unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_pos(lp);
            with(|a| a.settings.press(x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_pos(lp);
            if let Some(Some(action)) = with(|a| a.settings.release(x, y)) {
                settings_click(hwnd, action);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            dispatch(Event::SettingsWheel((wp.0 >> 16) as u16 as i16));
            LRESULT(0)
        }
        WM_TIMER if wp.0 == settings_window::SCROLL_TIMER => {
            dispatch(Event::SettingsTick);
            LRESULT(0)
        }
        WM_KEYDOWN if key_in(wp, &[VK_PRIOR, VK_NEXT, VK_HOME, VK_END]) => {
            let page = settings_window::SettingsWindow::page_height();
            dispatch(Event::SettingsScroll(match VIRTUAL_KEY(wp.0 as u16) {
                VK_PRIOR => -page,
                VK_NEXT => page,
                VK_HOME => -1e6,
                _ => 1e6,
            }));
            LRESULT(0)
        }
        WM_KEYDOWN if key_in(wp, &[VK_TAB, VK_UP, VK_DOWN]) => {
            let (step, tab) = match VIRTUAL_KEY(wp.0 as u16) {
                VK_TAB => (Step::of(win::shift_down()), true),
                VK_UP => (Step::Back, false),
                _ => (Step::Next, false),
            };
            dispatch(Event::SettingsFocus(step, tab));
            LRESULT(0)
        }
        // Tab in a text field: on to the next stop, a field or a drawn area.
        crate::edit::TAB => {
            dispatch(Event::SettingsFocus(Step::of(wp.0 == 1), true));
            LRESULT(0)
        }
        WM_KEYDOWN if key_in(wp, &[VK_RETURN, VK_SPACE]) => {
            if !key_repeats(lp) {
                if let Some(Some(action)) = with(|a| a.settings.activate()) {
                    settings_click(hwnd, action);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND if (wp.0 >> 16) & 0xFFFF == EN_SETFOCUS && lp.0 != 0 => {
            dispatch(Event::SettingsFieldFocus);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_ESCAPE.0) => {
            // An open form is cancelled first, as Escape in its fields does: the
            // window closes with the next one.
            if with(|a| a.settings.form.is_some()) == Some(true) {
                settings_click(hwnd, settings_window::Action::CancelForm);
            } else {
                dispatch(Event::SettingsEscape);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
            use windows::Win32::UI::WindowsAndMessaging::IsChild;
            // SAFETY: plain queries and a focus change among our own windows.
            unsafe {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    let focused = GetFocus();
                    SETTINGS_FOCUS.set(IsChild(hwnd, focused).as_bool().then_some(focused));
                } else if let Some(field) = SETTINGS_FOCUS.take().filter(|f| IsChild(hwnd, *f).as_bool()) {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(field));
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        // A text field's colours.
        windows::Win32::UI::WindowsAndMessaging::WM_CTLCOLOREDIT => {
            crate::edit::ctl_color(windows::Win32::Graphics::Gdi::HDC(wp.0 as *mut _))
                // SAFETY: default handling.
                .unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
        }
        // Enter or Escape in a text field: save or cancel.
        crate::edit::SUBMIT => {
            let action =
                if wp.0 == 1 { settings_window::Action::SaveForm } else { settings_window::Action::CancelForm };
            with(|a| a.settings.keys_used());
            settings_click(hwnd, action);
            LRESULT(0)
        }
        WM_CLOSE => {
            // Hide instead of destroying; the window is reused.
            dispatch(Event::SettingsClose);
            LRESULT(0)
        }
        // Screen readers: the provider, and what they do with an area.
        // SAFETY: default handling.
        WM_GETOBJECT => a11y::answer(hwnd, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
        a11y::WM_INVOKE => {
            let posted = a11y::posted(hwnd, wp, lp);
            if let Some(Some(action)) = posted.and_then(|(i, key)| with(|a| a.settings.invoke(i, &key))) {
                settings_click(hwnd, action);
            }
            LRESULT(0)
        }
        a11y::WM_FOCUS => {
            if let Some((i, key)) = a11y::posted(hwnd, wp, lp) {
                dispatch(Event::SettingsFocusOn(i, key));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            a11y::forget(hwnd);
            // SAFETY: default handling.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_DPICHANGED => {
            crate::frame::take_suggested(hwnd, lp);
            // Its text fields too: they are windows of their own, at the old size.
            dispatch(Event::SettingsRescale);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
