//! User preferences in `HKCU\Software\Trayward`, and "Start with Windows".

use crate::limits::Settings as Limits;
use crate::provider::Provider;
use crate::push::Service;
use crate::welcome::SETTINGS_VERSION;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!("Software\\Trayward");
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Trayward");

/// Refresh interval choices: seconds and menu label.
pub const INTERVALS: [(u32, &str); 5] =
    [(60, "1 minute"), (120, "2 minutes"), (300, "5 minutes"), (600, "10 minutes"), (900, "15 minutes")];
pub const DEFAULT_INTERVAL: u32 = 120;

/// A setting the demo changed.
enum Stored {
    Dword(u32),
    Text(String),
}

/// The demo starts with the user's settings and keeps its changes here, in
/// memory: it changes nothing of the user's, not even "Start with Windows".
static DEMO: std::sync::Mutex<std::collections::BTreeMap<String, Stored>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// What the demo changed of a setting: None if it didn't (or it isn't the demo).
fn demo_value<T>(name: &str, get: impl FnOnce(&Stored) -> Option<T>) -> Option<Option<T>> {
    if !crate::demo::active() {
        return None;
    }
    let store = DEMO.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    store.get(name).map(get)
}

/// Keeps a change in the demo's memory; false if it isn't the demo.
fn demo_store(name: &str, value: Stored) -> bool {
    if crate::demo::active() {
        DEMO.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(name.to_string(), value);
    }
    crate::demo::active()
}

/// A value that says something about the user (an address of theirs): the
/// demo has only what was set in it, never the real one (screenshots).
fn private_string(name: &str) -> Option<String> {
    if crate::demo::active() {
        return demo_value(name, |s| if let Stored::Text(t) = s { Some(t.clone()) } else { None })
            .flatten()
            .filter(|s| !s.is_empty());
    }
    read_string(name)
}

/// Ids kept with commas between them; the user's own, as [`private_string`]'s.
fn private_list(name: &str) -> Vec<String> {
    let kept = private_string(name).unwrap_or_default();
    kept.split(',').filter(|id| !id.is_empty()).map(str::to_string).collect()
}

fn read_dword(name: &str) -> Option<u32> {
    if let Some(v) = demo_value(name, |s| if let Stored::Dword(v) = s { Some(*v) } else { None }) {
        return v;
    }
    let mut v = 0u32;
    let mut size = 4u32;
    // SAFETY: out-pointers to a u32 and its size.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then_some(v)
}

fn write_dword(name: &str, v: u32) {
    if demo_store(name, Stored::Dword(v)) {
        return;
    }
    // SAFETY: pointer to a u32 of the stated size.
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            &HSTRING::from(name),
            REG_DWORD.0,
            Some(&v as *const u32 as *const _),
            4,
        );
    }
}

/// The settings' version kept on this PC (`SettingsVersion`, [`SETTINGS_VERSION`]); 0 for none.
pub fn settings_version() -> u32 {
    read_dword("SettingsVersion").unwrap_or(0)
}

pub fn set_settings_version() {
    write_dword("SettingsVersion", SETTINGS_VERSION);
}

pub fn interval() -> u32 {
    read_dword("IntervalSeconds").filter(|v| INTERVALS.iter().any(|(s, _)| s == v)).unwrap_or(DEFAULT_INTERVAL)
}

pub fn set_interval(secs: u32) {
    write_dword("IntervalSeconds", secs);
}

pub fn autostart() -> bool {
    if let Some(on) = demo_value("Autostart", |s| if let Stored::Dword(v) = s { Some(*v == 1) } else { None }) {
        return on == Some(true);
    }
    let mut size = 0u32;
    // SAFETY: size-only query.
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, Some(&mut size)) == ERROR_SUCCESS
    }
}

/// "Start with Windows" names the exe by its path: after the exe was moved
/// (the file it names is gone), the entry is pointed at where it is now, as
/// the hooks are. Called at start. Another copy that's merely tried out (a
/// download, a build) doesn't take the entry over while the one in it exists, or
/// can't be looked at now. Looks at the disk.
pub fn repair_autostart() {
    if crate::demo::active() {
        return;
    }
    let read = || reg_string(RUN_KEY, &HSTRING::from("Trayward"));
    if takes_over(read, entry_gone) {
        let _ = set_autostart(true);
    }
}

/// Whether the Run entry (as `read` says it) is this copy's to take: it's `gone`, and still the
/// same entry after looking, which can take a while on a slow drive.
fn takes_over(read: impl Fn() -> Option<String>, gone: impl FnOnce(&str) -> bool) -> bool {
    read().is_some_and(|entry| gone(&entry) && read().as_ref() == Some(&entry))
}

/// Whether the Run entry `entry` starts nothing any more: its exe is gone, or it names none.
fn entry_gone(entry: &str) -> bool {
    run_entry_exe(entry).is_none_or(|exe| trayward_core::os::gone(&exe))
}

/// The Trayward that starts with Windows, when that's another copy than this one (a build or a
/// download that's tried out). Looks at the disk.
pub fn installed_copy() -> Option<std::path::PathBuf> {
    if crate::demo::active() {
        return None;
    }
    let entry = reg_string(RUN_KEY, &HSTRING::from("Trayward"))?;
    other_copy(&entry, &std::env::current_exe().ok()?)
}

/// The exe the Run entry `entry` starts, when it's there, a Trayward by its name, and not `mine`.
fn other_copy(entry: &str, mine: &std::path::Path) -> Option<std::path::PathBuf> {
    let exe = run_entry_exe(entry)?;
    let named = exe.file_name()?.to_string_lossy().to_lowercase();
    // Links and short names followed, so the same file isn't taken for another.
    let real = |p: &std::path::Path| std::fs::canonicalize(p).ok();
    let other = named.starts_with("trayward") && named.ends_with(".exe") && exe.is_file() && real(&exe) != real(mine);
    other.then_some(exe)
}

/// The exe a Run entry starts: the quoted path, or the text up to its first space.
fn run_entry_exe(entry: &str) -> Option<std::path::PathBuf> {
    let entry = entry.trim();
    let path = match entry.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => entry.split(' ').next()?,
    };
    (!path.is_empty()).then(|| std::path::PathBuf::from(path))
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    if demo_store("Autostart", Stored::Dword(u32::from(on))) {
        return Ok(());
    }
    // SAFETY: the value buffer is a NUL-terminated UTF-16 string of the stated byte length.
    let r = unsafe {
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain(Some(0)).collect();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(cmd.as_ptr() as *const _),
                (cmd.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE)
        }
    };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(windows::core::Error::from(r.to_hresult()).message()) }
}

/// When the widget shows the small usage bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bars {
    /// Only when there is room before the taskbar buttons.
    Auto,
    Always,
    Never,
}

pub fn bars() -> Bars {
    match read_dword("Bars") {
        Some(1) => Bars::Always,
        Some(2) => Bars::Never,
        _ => Bars::Auto,
    }
}

pub fn set_bars(b: Bars) {
    write_dword(
        "Bars",
        match b {
            Bars::Auto => 0,
            Bars::Always => 1,
            Bars::Never => 2,
        },
    );
}

/// Where the widget sits on a taskbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Left of the tray (or of the clock, on other displays' taskbars).
    Tray,
    /// Over Windows' Widgets button, wherever Windows puts it: Windows keeps
    /// the app buttons away from it. Next to the tray while there is none.
    Widgets,
}

pub fn place() -> Place {
    match read_dword("Place") {
        Some(1) => Place::Widgets,
        _ => Place::Tray,
    }
}

pub fn set_place(p: Place) {
    write_dword("Place", u32::from(p == Place::Widgets));
}

/// Which taskbars show the widget, with several displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taskbars {
    /// The main taskbar only.
    Main,
    /// Every taskbar, including those of displays connected later.
    All,
    /// The taskbars of the displays in [`chosen_displays`].
    Chosen,
}

pub fn taskbars() -> Taskbars {
    match read_dword("Taskbars") {
        Some(1) => Taskbars::All,
        Some(2) => Taskbars::Chosen,
        _ => Taskbars::Main,
    }
}

pub fn set_taskbars(t: Taskbars) {
    write_dword(
        "Taskbars",
        match t {
            Taskbars::Main => 0,
            Taskbars::All => 1,
            Taskbars::Chosen => 2,
        },
    );
}

/// Ids of the displays chosen for [`Taskbars::Chosen`] (see `taskbars::Display::id`).
pub fn chosen_displays() -> Vec<String> {
    read_string("TaskbarDisplays")
        .map(|s| s.split('|').filter(|id| !id.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn set_chosen_displays(ids: &[String]) {
    write_string("TaskbarDisplays", &ids.join("|"));
}

/// Whether the widget draws a solid background that covers taskbar buttons under it.
pub fn solid_background() -> bool {
    read_dword("SolidBackground") == Some(1)
}

pub fn set_solid_background(on: bool) {
    write_dword("SolidBackground", u32::from(on));
}

fn read_string(name: &str) -> Option<String> {
    if let Some(v) = demo_value(name, |s| if let Stored::Text(t) = s { Some(t.clone()) } else { None }) {
        return v.filter(|s| !s.is_empty());
    }
    reg_string(KEY, &HSTRING::from(name))
}

/// A string value of a key under HKEY_CURRENT_USER.
fn reg_string(key: PCWSTR, name: &HSTRING) -> Option<String> {
    let mut size = 0u32;
    // SAFETY: first call asks for the size, the second fills a buffer of that size.
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ, None, None, Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        size = (buf.len() * 2) as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(buf.get(..len).unwrap_or_default())).filter(|s| !s.is_empty())
    }
}

fn write_string(name: &str, value: &str) {
    if demo_store(name, Stored::Text(value.to_string())) {
        return;
    }
    let v: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    // SAFETY: NUL-terminated UTF-16 buffer of the stated byte length.
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            &HSTRING::from(name),
            REG_SZ.0,
            Some(v.as_ptr() as *const _),
            (v.len() * 2) as u32,
        );
    }
}

/// Encrypts with DPAPI for the current Windows account.
fn protect(data: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points into `data` for the call; the output buffer is
    // allocated by Windows, copied, and freed with LocalFree.
    unsafe {
        CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(v)
    }
}

/// Decrypts what `protect` encrypted.
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`.
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(v)
    }
}

/// A secret kept encrypted for this Windows account (as hex text).
fn read_secret(name: &str) -> Option<String> {
    let hex = private_string(name)?;
    let bytes: Option<Vec<u8>> =
        (0..hex.len()).step_by(2).map(|i| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    String::from_utf8(unprotect(&bytes?)?).ok()
}

fn write_secret(name: &str, secret: Option<&str>) {
    let hex = secret
        .and_then(|p| protect(p.as_bytes()))
        .map(|b| {
            use std::fmt::Write;
            b.iter().fold(String::new(), |mut hex, x| {
                let _ = write!(hex, "{x:02x}");
                hex
            })
        })
        .unwrap_or_default();
    write_string(name, &hex);
}

/// The MQTT broker's password, kept encrypted for this Windows account.
pub fn mqtt_password() -> Option<String> {
    read_secret("MqttPassword")
}

/// Whether a broker password is saved (without decrypting it).
pub fn mqtt_password_set() -> bool {
    private_string("MqttPassword").is_some_and(|s| !s.is_empty())
}

pub fn set_mqtt_password(password: Option<&str>) {
    write_secret("MqttPassword", password);
}

/// The PIN phones send before they may send text to sessions: its salted hash
/// (`send::Pin::to_text`, never the PIN), kept encrypted like the password.
pub fn web_pin() -> Option<crate::web::send::Pin> {
    read_secret("WebPin").and_then(|text| crate::web::send::Pin::from_text(&text))
}

pub fn set_web_pin(pin: Option<&crate::web::send::Pin>) {
    write_secret("WebPin", pin.map(crate::web::send::Pin::to_text).as_deref());
}

/// Away mode's push setup, kept encrypted like the password: tokens and a
/// webhook's address are secrets. As JSON (`push::Config::stored`); an address
/// saved by an earlier version, encrypted or as plain text, is taken over.
fn push_config() -> Option<crate::push::Config> {
    let config =
        read_secret("PushAddress").or_else(|| private_string("PushUrl")).and_then(|s| crate::push::Config::load(&s))?;
    // Kept in today's form from now on.
    if read_secret("PushAddress").as_deref() != Some(config.stored().as_str()) && !crate::demo::active() {
        set_push_config(Some(&config));
    }
    Some(config)
}

fn set_push_config(config: Option<&crate::push::Config>) {
    let stored = config.map(crate::push::Config::stored);
    write_secret("PushAddress", stored.as_deref());
    // Should encrypting ever fail, the setup stays as plain text rather than being lost.
    let kept = stored.is_none() || read_secret("PushAddress") == stored;
    write_string("PushUrl", if kept { "" } else { stored.as_deref().unwrap_or_default() });
}

/// A sound choice: off, one of the built-in sounds (1 to 3), or a WAV file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundChoice {
    Off,
    Builtin(u8),
    File(String),
}

impl Prefs {
    /// What plays for `kind`: the sound chosen for it, and which kind's built-in
    /// sounds it's from (the cache's can be the "needs you" sound).
    pub fn sound(&self, kind: crate::sound::Kind) -> (crate::sound::Kind, SoundChoice) {
        use crate::sound::Kind;
        match kind {
            Kind::NeedsYou => (kind, self.needs_sound.clone()),
            Kind::Done => (kind, self.done_sound.clone()),
            Kind::Cache => match &self.cache_sound {
                Some(s) => (kind, s.clone()),
                None => (Kind::NeedsYou, self.needs_sound.clone()),
            },
        }
    }

    /// Away mode's settings, for the core's decisions.
    pub fn away_settings(&self) -> crate::away::Settings {
        crate::away::Settings {
            on: self.away,
            minutes: self.away_minutes,
            done: self.away_done,
            cache: self.away_cache,
        }
    }

    /// The priority for a kind of push to the saved push service.
    pub fn push_priority(&self, kind: Away) -> Option<u8> {
        self.push.as_ref().and_then(|c| self.priorities.get(c.service(), kind))
    }
}

/// Notifications held back on purpose, shown wherever they'd come from: the
/// widget, the flyout's header and the settings' Notifications page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hush {
    #[default]
    None,
    /// Sounds are muted; bubbles still come.
    Muted,
    /// Bubbles, sounds and pushes wait (snoozed; muted or not).
    Snoozed,
}

impl Hush {
    /// Its sign (Segoe Fluent Icons): a crossed-out speaker, or the moon of quiet hours.
    pub fn glyph(self) -> Option<char> {
        match self {
            Hush::None => None,
            Hush::Muted => Some('\u{E74F}'),
            Hush::Snoozed => Some('\u{E708}'),
        }
    }
}

/// How loud the built-in sounds are.
pub use trayward_core::chimes::{VOLUMES, Volume};

/// How often Claude Code's session lists are re-read, in seconds.
pub const SESSION_POLLS: [(u32, &str); 3] = [(2, "2 seconds"), (5, "5 seconds"), (10, "10 seconds")];

/// Preferences that switch features on and off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefs {
    /// Glow, shake and spinner.
    pub animations: bool,
    /// The slim widget: sessions on top, one limit at a time below.
    pub slim: bool,
    /// Seconds each limit is shown before the next one's turn (0: no turns):
    /// today's limit with the 5-hour one, in slim mode all of them.
    pub turn_secs: u8,
    /// How the flyout's weekly bar shows the days.
    pub week_bar: crate::flyout::WeekBar,
    /// Read transcripts for titles, tokens and cache timers.
    pub transcripts: bool,
    /// Look for sessions in running WSL distributions.
    pub wsl: bool,
    pub session_poll_secs: u32,
    pub needs_sound: SoundChoice,
    pub done_sound: SoundChoice,
    /// When a waiting session's cache is about to run out; `None`: the "needs you" sound.
    pub cache_sound: Option<SoundChoice>,
    pub volume: Volume,
    /// Show a bubble when a session is done or needs you.
    pub bubbles: bool,
    /// All sounds off for now; the chosen sounds are kept.
    pub muted: bool,
    /// Leave out sessions archived in the Claude Code extension, unless they need the user.
    pub hide_archived: bool,
    /// Show how long the GPG key for signing commits stays unlocked.
    pub gpg_timer: bool,
    /// Claude's own limit settings (see [`Prefs::limits`]).
    pub claude_limits: Limits,
    /// Codex's.
    pub codex_limits: Limits,
    /// From this percentage on, the widget counts down to the reset instead; 0: never.
    pub countdown_at: u8,
    /// Show Fable's own limit (on plans that have one).
    pub fable: bool,
    /// Show Claude's limits (asked of Anthropic) and Claude Code's sessions.
    pub claude: bool,
    /// Read Codex's limits and sessions (when Codex is used on this PC).
    pub codex: bool,
    /// Ask Codex for its limits as they are now (it asks OpenAI).
    pub codex_ask: bool,
    /// Read Copilot's sessions (when Copilot's agent is used on this PC).
    pub copilot: bool,
    /// Ask GitHub for Copilot's monthly limit (via gh).
    pub copilot_limit: bool,
    /// Whose limits the taskbar shows.
    pub taskbar_shows: Shown,
    /// The language of the app.
    pub language: crate::i18n::Choice,
    /// Merge and pull requests and pipelines from GitLab and GitHub (via glab, gh).
    pub forge: bool,
    /// Bubbles when a pipeline ends or a merge or pull request is merged.
    pub forge_bubbles: bool,
    /// Merge and pull requests and pipelines in the flyout: under each session, and the user's own list.
    pub forge_flyout: bool,
    /// A bubble on Monday morning about last week.
    pub week_summary: bool,
    /// Away mode: notifications go to the phone too while the user is away.
    pub away: bool,
    /// Minutes without input that count as away (see [`AWAY_MINUTES`]; any up to
    /// [`AWAY_MAX`]); 0: away all the time, every notification is pushed.
    pub away_minutes: u32,
    /// Push "done" too, not only "needs you".
    pub away_done: bool,
    /// Push the warning that a waiting session's cache runs out.
    pub away_cache: bool,
    /// Send the agent's last reply along with each push (Claude Code's sessions).
    pub away_reply: bool,
    /// The priority of each kind of push for ntfy (1 min to 5 urgent) and Gotify (0 to 10),
    /// each its own, so that switching services never carries over a value the other doesn't
    /// take; `None` ("Default") sends none: ntfy uses its default (3), Gotify the one set for
    /// the app there.
    pub priorities: crate::away::Priorities,
    /// Where pushes go: the service and what it needs (see `push`).
    pub push: Option<crate::push::Config>,
    /// Once a day, ask GitHub for a newer release.
    pub update_check: bool,
    /// Install that release by itself (only where Trayward can: `updater::offered`).
    pub update_install: bool,
    /// How much goes into the log file (`trayward.log`).
    pub log: crate::log::Level,
    /// The flyout's "Turn on hooks for instant feedback" while they're off; its × puts it
    /// away for good (the switch stays in Settings → Sessions).
    pub hooks_tip: bool,
    /// The flyout says what Codex's hooks are good for while they're off, until its × put it away.
    pub codex_hint: bool,
    /// The flyout is wide: the sessions in a column of their own (its header's button).
    pub flyout_wide: bool,
    /// The flyout's sections collapsed to one line, by id (`flyout::section`).
    pub flyout_collapsed: Vec<String>,
    /// Keep sessions' statistics after Claude Code deletes their transcripts (`keep`).
    pub keep_stats: bool,
    /// Publish to an MQTT broker (`mqtt`).
    pub mqtt: bool,
    /// The broker, without its password (`mqtt://user@host:port`).
    pub mqtt_broker: Option<String>,
    /// The session mailbox (`mailbox.rs`, `docs/mailbox.md`): off by default.
    pub mailbox: bool,
    /// Its folder, if set; otherwise it's looked for.
    pub mailbox_dir: Option<String>,
    /// The user's own extensions (`extensions.rs`, `docs/extensions.md`): off by default.
    pub own_extensions: bool,
    /// Their ids switched on; a new one is off until switched on.
    pub extensions_on: Vec<String>,
    /// Trayward runs the add-on `trayward-ci` (`ci_addon.rs`): off by default. Its rows are
    /// extensions, so it runs only with `own_extensions`.
    pub ci_addon: bool,
    /// The add-on's servers whose cards were switched on by themselves: once each.
    pub ci_seen: Vec<String>,
    /// The live view of a session (`live_window.rs`): off by default. Needs `transcripts`.
    pub live_view: bool,
    /// The web companion (`web_companion.rs`, `trayward_core::web`): experimental, off by
    /// default; switched on only after a warning.
    pub web_companion: bool,
    /// Its port ([`trayward_core::web::companion::PORTS`]).
    pub web_port: u16,
    /// Phones may send text to sessions (`trayward_core::web::send`): experimental, off by
    /// default; on only with a PIN ([`web_pin`]).
    pub web_send: bool,
    /// Phones that may send text may also answer a session's dialogs (a permission, a
    /// question; `trayward_core::web::screen`): experimental, off by default; works only
    /// while [`Prefs::web_send`] is on.
    pub web_answer: bool,
    /// The system monitor in the widget (`sysmon`): which values, and graphs.
    pub monitor: Monitor,
}

/// The system monitor's switches (the core's, shared with Linux).
pub use trayward_core::sysmon::Monitor;

/// The choices for how long without input counts as away (minutes).
pub use crate::away::MINUTES as AWAY_MINUTES;
/// The most minutes a custom time for away can be: 10 hours.
pub const AWAY_MAX: u32 = 600;

/// What away mode pushes: "needs you" always, the others when the Away page says so (the
/// core's).
pub use crate::away::Kind as Away;

/// The push services with a priority for each kind of push.
const PRIORITY_SERVICES: [Service; 2] = [Service::Ntfy, Service::Gotify];

/// Where a service's priority for a kind is kept (see [`priority_stored`]); none
/// for a service that takes none.
fn priority_value(service: Service, kind: Away) -> Option<&'static str> {
    let names = match service {
        Service::Ntfy => ["NtfyPriorityNeedsYou", "NtfyPriorityDone", "NtfyPriorityCache"],
        Service::Gotify => ["GotifyPriorityNeedsYou", "GotifyPriorityDone", "GotifyPriorityCache"],
        Service::Discord | Service::Slack | Service::Webhook => return None,
    };
    names.get(kind as usize).copied()
}

/// What the registry keeps for "Default" (no priority sent): no value, or any
/// the service doesn't take (ntfy 1 to 5, Gotify 0 to 10); written as this one
/// (0xFFFFFFFF).
const PRIORITY_DEFAULT: u32 = u32::MAX;

/// A service's priority as the registry keeps it.
fn priority_stored(service: Service, p: Option<u8>) -> u32 {
    p.filter(|p| service.priorities().is_some_and(|r| r.contains(p))).map_or(PRIORITY_DEFAULT, u32::from)
}

/// A service's priority as read from the registry (`None`: not there).
fn priority_read(service: Service, v: Option<u32>) -> Option<u8> {
    v.and_then(|v| u8::try_from(v).ok()).filter(|p| service.priorities().is_some_and(|r| r.contains(p)))
}

/// A service's priorities, one for each kind, as the registry keeps them.
fn priorities_read(service: Service) -> [Option<u8>; 3] {
    Away::ALL.map(|kind| priority_read(service, priority_value(service, kind).and_then(read_dword)))
}

/// Whose limits the taskbar shows, with Codex on (`Both`: everyone's, Copilot's too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Both,
    Claude,
    Codex,
}

/// Choices for the countdown (0: off).
pub use crate::alerts::COUNTDOWN_AT;

/// Choices for how long each limit is shown when they take turns (0: off).
pub const TURN_SECS: [u8; 5] = [0, 5, 10, 20, 30];

/// The most a day's own budget can be (percent of the week).
pub use crate::forecast::DAY_BUDGET_MAX;

/// Day budgets as stored: seven fields, Monday first, empty where the day shares
/// the rest, e.g. `,,,,,5,0`.
fn budgets_text(b: &crate::forecast::DayBudgets) -> String {
    b.map(|v| v.map(|v| v.to_string()).unwrap_or_default()).join(",")
}

/// Day budgets as stored; anything else (or no day set) is none.
fn parse_budgets(s: &str) -> Option<crate::forecast::DayBudgets> {
    let v: Vec<Option<u8>> = s
        .split(',')
        .map(|n| match n.trim() {
            "" => Some(None),
            n => n.parse().ok().filter(|n| *n <= DAY_BUDGET_MAX).map(Some),
        })
        .collect::<Option<_>>()?;
    crate::forecast::own_budgets(v.try_into().ok()?)
}

/// Choices for the weekly and 5-hour warnings (0: off).
pub use crate::alerts::{FIVE_HOUR_LEVELS as WARN_FIVE_HOUR, WEEKLY_LEVELS as WARN_WEEKLY};

/// A stored warning level, if it's one of the choices.
fn warn_level(name: &str, choices: &[u8], default: u8) -> u8 {
    read_dword(name).and_then(|v| u8::try_from(v).ok()).filter(|v| choices.contains(v)).unwrap_or(default)
}

/// What an agent's limit settings are stored under: Claude's plain names are from before there
/// were others.
fn limit_name(who: Provider, name: &str) -> String {
    match who {
        Provider::Claude => name.to_string(),
        _ => format!("{}{name}", who.name()),
    }
}

/// `who`'s limit settings, as stored.
fn read_limits(who: Provider) -> Limits {
    limits_from(who, &read_dword, &read_string)
}

/// The same, from what `number` and `text` have under a name.
fn limits_from(who: Provider, number: &dyn Fn(&str) -> Option<u32>, text: &dyn Fn(&str) -> Option<String>) -> Limits {
    use crate::forecast::Budget;
    // Warnings nobody set for it yet come as Claude's do: who switched those off gets no new ones
    // from Codex with an update.
    let own = |name: &str| number(&limit_name(who, name));
    let dword = |name: &str| match name {
        "WarnWeekly" | "WarnFiveHour" | "WarnPace" | "NotifyFree" => own(name).or_else(|| number(name)),
        _ => own(name),
    };
    let level = |name: &str, default| dword(name).and_then(|v| u8::try_from(v).ok()).unwrap_or(default);
    let d = Limits::default();
    Limits {
        daily_budget: if dword("DailyBudget") == Some(1) { Budget::Even } else { Budget::Adaptive },
        day_budgets: text(&limit_name(who, "DayBudgets")).and_then(|s| parse_budgets(&s)),
        warn_weekly: level("WarnWeekly", d.warn_weekly),
        warn_five_hour: level("WarnFiveHour", d.warn_five_hour),
        warn_pace: dword("WarnPace") != Some(0),
        notify_free: dword("NotifyFree") != Some(0),
        simulate_five_hour: dword("SimulateFiveHour") == Some(1),
    }
    .checked()
}

fn write_limits(who: Provider, l: &Limits) {
    let dword = |name, v| write_dword(&limit_name(who, name), v);
    dword("DailyBudget", u32::from(l.daily_budget == crate::forecast::Budget::Even));
    write_string(&limit_name(who, "DayBudgets"), &l.day_budgets.map(|b| budgets_text(&b)).unwrap_or_default());
    dword("WarnWeekly", u32::from(l.warn_weekly));
    dword("WarnFiveHour", u32::from(l.warn_five_hour));
    dword("WarnPace", u32::from(l.warn_pace));
    dword("NotifyFree", u32::from(l.notify_free));
    dword("SimulateFiveHour", u32::from(l.simulate_five_hour));
}

fn read_sound(name: &str, default: u8) -> SoundChoice {
    match read_dword(name).unwrap_or(u32::from(default)) {
        0 => SoundChoice::Off,
        n @ 1..=3 => SoundChoice::Builtin(n as u8),
        // The user's own file: not the demo's to show or play.
        _ => match private_string(&format!("{name}File")) {
            Some(path) => SoundChoice::File(path),
            None => SoundChoice::Builtin(default),
        },
    }
}

/// A sound stored as "the same as another's" (the cache's: the "needs you" sound).
const SAME_SOUND: u32 = 5;

fn write_sound(name: &str, s: &SoundChoice) {
    match s {
        SoundChoice::Off => write_dword(name, 0),
        SoundChoice::Builtin(n) => write_dword(name, u32::from(*n)),
        SoundChoice::File(path) => {
            write_string(&format!("{name}File"), path);
            write_dword(name, 4);
        }
    }
}

impl Prefs {
    /// `who`'s own limit settings. Copilot has none: its one limit warns at Claude's level, or at
    /// Codex's while only that is on.
    pub fn limits(&self, who: Provider) -> &Limits {
        match who {
            Provider::Codex => &self.codex_limits,
            Provider::Copilot if self.codex && !self.claude => &self.codex_limits,
            Provider::Claude | Provider::Copilot => &self.claude_limits,
        }
    }

    pub fn limits_mut(&mut self, who: Provider) -> &mut Limits {
        match who {
            Provider::Codex => &mut self.codex_limits,
            Provider::Claude | Provider::Copilot => &mut self.claude_limits,
        }
    }

    /// The agent is switched on.
    pub fn agent_on(&self, who: Provider) -> bool {
        match who {
            Provider::Claude => self.claude,
            Provider::Codex => self.codex,
            Provider::Copilot => self.copilot,
        }
    }

    /// The taskbar shows `who`'s limits: it's on, and not left out by the choice of one of them,
    /// which only counts while both are on.
    pub fn in_taskbar(&self, who: Provider) -> bool {
        let chosen = match self.taskbar_shows {
            _ if !(self.claude && self.codex) => true,
            Shown::Both => true,
            Shown::Claude => who == Provider::Claude,
            Shown::Codex => who == Provider::Codex,
        };
        self.agent_on(who) && chosen
    }

    /// The preferences of a fresh install (what [`prefs`] reads with nothing stored).
    #[cfg(test)]
    pub fn defaults() -> Prefs {
        Prefs {
            animations: true,
            slim: false,
            turn_secs: 10,
            week_bar: crate::flyout::WeekBar::Days,
            transcripts: true,
            wsl: true,
            session_poll_secs: 2,
            needs_sound: SoundChoice::Builtin(1),
            done_sound: SoundChoice::Builtin(1),
            cache_sound: None,
            volume: Volume::Medium,
            bubbles: true,
            muted: false,
            hide_archived: true,
            gpg_timer: false,
            claude_limits: Limits::default(),
            codex_limits: Limits::default(),
            countdown_at: 95,
            fable: true,
            claude: true,
            codex: true,
            codex_ask: false,
            copilot: true,
            copilot_limit: false,
            taskbar_shows: Shown::Both,
            language: crate::i18n::Choice::System,
            forge: false,
            forge_bubbles: true,
            forge_flyout: true,
            week_summary: true,
            away: false,
            away_minutes: 10,
            away_done: true,
            away_cache: false,
            away_reply: false,
            priorities: crate::away::Priorities::default(),
            push: None,
            update_check: true,
            update_install: false,
            log: crate::log::Level::default(),
            hooks_tip: true,
            codex_hint: true,
            flyout_wide: false,
            flyout_collapsed: Vec::new(),
            keep_stats: true,
            mqtt: false,
            mqtt_broker: None,
            mailbox: false,
            mailbox_dir: None,
            own_extensions: false,
            extensions_on: Vec::new(),
            ci_addon: false,
            ci_seen: Vec::new(),
            live_view: false,
            web_companion: false,
            web_port: crate::web::server::PORT,
            web_send: false,
            web_answer: false,
            monitor: Monitor {
                on: false,
                cpu: false,
                ram: false,
                gpu: false,
                net: false,
                disk: false,
                graphs: true,
                ram_gb: false,
                gpu_memory: false,
                disk_rates: false,
            },
        }
    }
}

/// A list of extensions' ids, which have no commas (`extensions::parse`).
fn ids(name: &str) -> Vec<String> {
    let list = private_string(name).unwrap_or_default();
    list.split(',').filter(|id| !id.is_empty()).map(str::to_string).collect()
}

pub fn prefs() -> Prefs {
    let on = |name: &str| read_dword(name) != Some(0);
    // The demo shows its own sessions only: no WSL, no GPG key of yours.
    let demo = crate::demo::active();
    Prefs {
        animations: on("Animations"),
        slim: read_dword("Slim") == Some(1),
        turn_secs: warn_level("TurnSeconds", &TURN_SECS, 10),
        week_bar: match read_dword("WeekBar") {
            Some(1) => crate::flyout::WeekBar::Budgets,
            _ => crate::flyout::WeekBar::Days,
        },
        transcripts: demo || on("Transcripts"),
        wsl: !demo && on("WslSessions"),
        session_poll_secs: read_dword("SessionPollSeconds")
            .filter(|v| SESSION_POLLS.iter().any(|(s, _)| s == v))
            .unwrap_or(2),
        needs_sound: read_sound("NeedsSound", 1),
        done_sound: read_sound("DoneSound", 1),
        cache_sound: read_dword("CacheSound").filter(|n| *n != SAME_SOUND).map(|_| read_sound("CacheSound", 1)),
        volume: match read_dword("SoundVolume") {
            Some(0) => Volume::Quiet,
            Some(2) => Volume::Loud,
            _ => Volume::Medium,
        },
        bubbles: on("Bubbles"),
        muted: read_dword("Muted") == Some(1),
        hide_archived: on("HideArchived"),
        // An extension: off until switched on.
        gpg_timer: !demo && read_dword("GpgTimer") == Some(1),
        claude_limits: read_limits(Provider::Claude),
        codex_limits: read_limits(Provider::Codex),
        countdown_at: warn_level("CountdownAt", &COUNTDOWN_AT, 95),
        fable: on("FableLimit"),
        claude: on("Claude"),
        codex: on("Codex"),
        codex_ask: read_dword("CodexAsk") == Some(1),
        copilot: on("Copilot"),
        // Off unless switched on: it contacts GitHub.
        copilot_limit: read_dword("CopilotLimit") == Some(1),
        // Off unless switched on: it contacts GitLab and GitHub.
        forge: read_dword("Forge") == Some(1),
        forge_bubbles: on("ForgeBubbles"),
        // Never neither: merge requests would show nowhere while still asked for.
        forge_flyout: on("ForgeFlyout") || !on("ForgeBubbles"),
        week_summary: on("WeekSummary"),
        // Off unless switched on: it sends to the push service.
        away: read_dword("Away") == Some(1),
        away_minutes: read_dword("AwayMinutes").filter(|m| *m <= AWAY_MAX).unwrap_or(10),
        away_done: on("AwayDone"),
        away_cache: read_dword("AwayCache") == Some(1),
        away_reply: read_dword("AwayReply") == Some(1),
        // Default (none sent) unless one is chosen.
        priorities: crate::away::Priorities {
            ntfy: priorities_read(Service::Ntfy),
            gotify: priorities_read(Service::Gotify),
        },
        push: push_config(),
        update_check: on("UpdateCheck"),
        // Off unless switched on: it replaces the exe.
        update_install: read_dword("UpdateInstall") == Some(1),
        log: read_dword("LogLevel").map(crate::log::Level::from_number).unwrap_or_default(),
        hooks_tip: on("HooksTip"),
        codex_hint: on("CodexHooksTip"),
        flyout_wide: read_dword("FlyoutWide") == Some(1),
        flyout_collapsed: private_list("FlyoutCollapsed"),
        keep_stats: on("KeepStats"),
        // Off unless switched on: it connects to the broker.
        mqtt: read_dword("Mqtt") == Some(1),
        mqtt_broker: private_string("MqttBroker"),
        // Off unless switched on: a use of the user's own.
        mailbox: read_dword("Mailbox") == Some(1),
        mailbox_dir: private_string("MailboxDir"),
        // Off unless switched on, and each extension too.
        own_extensions: read_dword("OwnExtensions") == Some(1),
        extensions_on: ids("ExtensionsOn"),
        // Off unless switched on: it starts a program.
        ci_addon: read_dword("CiAddon") == Some(1),
        ci_seen: ids("CiSeen"),
        // Off unless switched on.
        live_view: read_dword("LiveView") == Some(1),
        // Off unless switched on: the one server Trayward runs.
        web_companion: read_dword("WebCompanion") == Some(1),
        web_port: read_dword("WebPort")
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| crate::web::companion::PORTS.contains(p))
            .unwrap_or(crate::web::server::PORT),
        // Off unless switched on, and only with a PIN.
        web_send: read_dword("WebSend") == Some(1),
        // Off unless switched on, and only with sending.
        web_answer: read_dword("WebAnswer") == Some(1),
        // Off unless switched on: an extra next to what Trayward is about.
        monitor: Monitor {
            // Before the switch existed, the values alone decided.
            on: read_dword("Monitor").map_or_else(
                || {
                    ["MonitorCpu", "MonitorRam", "MonitorGpu", "MonitorNet", "MonitorDisk"]
                        .iter()
                        .any(|v| read_dword(v) == Some(1))
                },
                |v| v == 1,
            ),
            cpu: read_dword("MonitorCpu") == Some(1),
            ram: read_dword("MonitorRam") == Some(1),
            gpu: read_dword("MonitorGpu") == Some(1),
            net: read_dword("MonitorNet") == Some(1),
            disk: read_dword("MonitorDisk") == Some(1),
            graphs: on("MonitorGraphs"),
            ram_gb: read_dword("MonitorRamGb") == Some(1),
            gpu_memory: read_dword("MonitorGpuMemory") == Some(1),
            disk_rates: read_dword("MonitorDiskRates") == Some(1),
        },
        language: match read_dword("Language") {
            Some(1) => crate::i18n::Choice::English,
            Some(2) => crate::i18n::Choice::German,
            _ => crate::i18n::Choice::System,
        },
        taskbar_shows: match read_dword("TaskbarShows") {
            Some(1) => Shown::Claude,
            Some(2) => Shown::Codex,
            _ => Shown::Both,
        },
    }
}

pub fn set_prefs(p: &Prefs) {
    write_dword("Animations", u32::from(p.animations));
    write_dword("Slim", u32::from(p.slim));
    write_dword("TurnSeconds", u32::from(p.turn_secs));
    for who in crate::limits::AGENTS {
        write_limits(who, p.limits(who));
    }
    write_dword("WeekBar", u32::from(p.week_bar == crate::flyout::WeekBar::Budgets));
    write_dword("Transcripts", u32::from(p.transcripts));
    write_dword("WslSessions", u32::from(p.wsl));
    write_dword("SessionPollSeconds", p.session_poll_secs);
    write_sound("NeedsSound", &p.needs_sound);
    write_sound("DoneSound", &p.done_sound);
    match &p.cache_sound {
        Some(s) => write_sound("CacheSound", s),
        None => write_dword("CacheSound", SAME_SOUND),
    }
    write_dword("Bubbles", u32::from(p.bubbles));
    write_dword("Muted", u32::from(p.muted));
    write_dword("HideArchived", u32::from(p.hide_archived));
    write_dword("GpgTimer", u32::from(p.gpg_timer));
    write_dword("CountdownAt", u32::from(p.countdown_at));
    write_dword("FableLimit", u32::from(p.fable));
    write_dword("Claude", u32::from(p.claude));
    write_dword("Codex", u32::from(p.codex));
    write_dword("CodexAsk", u32::from(p.codex_ask));
    write_dword("Copilot", u32::from(p.copilot));
    write_dword("CopilotLimit", u32::from(p.copilot_limit));
    write_dword("Forge", u32::from(p.forge));
    write_dword("ForgeBubbles", u32::from(p.forge_bubbles));
    write_dword("ForgeFlyout", u32::from(p.forge_flyout));
    write_dword("WeekSummary", u32::from(p.week_summary));
    write_dword("Away", u32::from(p.away));
    write_dword("AwayMinutes", p.away_minutes);
    write_dword("AwayDone", u32::from(p.away_done));
    write_dword("AwayCache", u32::from(p.away_cache));
    write_dword("AwayReply", u32::from(p.away_reply));
    for service in PRIORITY_SERVICES {
        for kind in Away::ALL {
            if let Some(name) = priority_value(service, kind) {
                write_dword(name, priority_stored(service, p.priorities.get(service, kind)));
            }
        }
    }
    set_push_config(p.push.as_ref());
    write_dword("UpdateCheck", u32::from(p.update_check));
    write_dword("UpdateInstall", u32::from(p.update_install));
    write_dword("LogLevel", u32::from(p.log.number()));
    write_dword("HooksTip", u32::from(p.hooks_tip));
    write_dword("CodexHooksTip", u32::from(p.codex_hint));
    write_dword("FlyoutWide", u32::from(p.flyout_wide));
    // Extensions' ids are in it: they have no commas (`extensions::parse`).
    write_string("FlyoutCollapsed", &p.flyout_collapsed.join(","));
    write_dword("KeepStats", u32::from(p.keep_stats));
    write_dword("Mqtt", u32::from(p.mqtt));
    let m = &p.monitor;
    for (name, on) in [
        ("Monitor", m.on),
        ("MonitorCpu", m.cpu),
        ("MonitorRam", m.ram),
        ("MonitorGpu", m.gpu),
        ("MonitorNet", m.net),
        ("MonitorDisk", m.disk),
        ("MonitorGraphs", m.graphs),
        ("MonitorRamGb", m.ram_gb),
        ("MonitorGpuMemory", m.gpu_memory),
        ("MonitorDiskRates", m.disk_rates),
    ] {
        write_dword(name, u32::from(on));
    }
    write_string("MqttBroker", p.mqtt_broker.as_deref().unwrap_or_default());
    write_dword("Mailbox", u32::from(p.mailbox));
    write_string("MailboxDir", p.mailbox_dir.as_deref().unwrap_or_default());
    write_dword("OwnExtensions", u32::from(p.own_extensions));
    // Ids have no commas (`extensions::parse`).
    write_string("ExtensionsOn", &p.extensions_on.join(","));
    write_dword("CiAddon", u32::from(p.ci_addon));
    write_string("CiSeen", &p.ci_seen.join(","));
    write_dword("LiveView", u32::from(p.live_view));
    write_dword("WebCompanion", u32::from(p.web_companion));
    write_dword("WebPort", u32::from(p.web_port));
    write_dword("WebSend", u32::from(p.web_send));
    write_dword("WebAnswer", u32::from(p.web_answer));
    write_dword(
        "Language",
        match p.language {
            crate::i18n::Choice::System => 0,
            crate::i18n::Choice::English => 1,
            crate::i18n::Choice::German => 2,
        },
    );
    write_dword(
        "TaskbarShows",
        match p.taskbar_shows {
            Shown::Both => 0,
            Shown::Claude => 1,
            Shown::Codex => 2,
        },
    );
    write_dword(
        "SoundVolume",
        match p.volume {
            Volume::Quiet => 0,
            Volume::Medium => 1,
            Volume::Loud => 2,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_exe_of_a_run_entry() {
        let exe = |e: &str| run_entry_exe(e).map(|p| p.display().to_string());
        assert_eq!(exe(r#""C:\Apps\Tray ward\trayward.exe""#).as_deref(), Some(r"C:\Apps\Tray ward\trayward.exe"));
        assert_eq!(exe(r#""C:\a.exe" --flag"#).as_deref(), Some(r"C:\a.exe"));
        assert_eq!(exe(r"C:\a.exe --flag").as_deref(), Some(r"C:\a.exe"));
        assert_eq!(exe("  "), None);
    }

    #[test]
    fn finds_the_copy_that_starts_with_windows() {
        let dir = std::env::temp_dir().join(format!("trayward-copies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, "x").unwrap();
            path
        };
        let (mine, other, foreign) = (file("mine.exe"), file("Trayward.exe"), file("other.exe"));
        let found = |exe: &std::path::Path, mine: &std::path::Path| other_copy(&format!("\"{}\"", exe.display()), mine);
        assert_eq!(found(&other, &mine), Some(other.clone()));
        assert_eq!(found(&dir.join("trayward.exe"), &other), None, "the same file, written otherwise");
        assert_eq!((found(&foreign, &mine), found(&dir.join("trayward-gone.exe"), &mine)), (None, None));
        assert_eq!(other_copy(" ", &mine), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_start_entry_is_taken_over_only_once_its_exe_is_gone() {
        let here = std::env::current_exe().unwrap();
        let entry = |exe: &std::path::Path| format!("\"{}\"", exe.display());
        assert!(!entry_gone(&entry(&here)));
        assert!(entry_gone(&entry(&here.with_file_name("trayward-moved.exe"))));
        assert!(entry_gone(" "), "it names no exe");
        // On a drive that isn't there now: it can come back.
        if let Some(free) = ('D'..='Z').map(|d| format!("{d}:\\")).find(|d| !std::path::Path::new(d).is_dir()) {
            assert!(!entry_gone(&format!("\"{free}trayward.exe\"")));
        }
    }

    /// The user switches it off, or another copy takes it, while its drive is slow to answer.
    #[test]
    fn a_start_entry_changed_while_looking_is_left_alone() {
        let entry = std::cell::RefCell::new(Some("old".to_string()));
        let read = || entry.borrow().clone();
        assert!(takes_over(read, |e| e == "old"));
        assert!(!takes_over(read, |_| false), "its exe is there");
        for now in [Some("new".to_string()), None] {
            *entry.borrow_mut() = Some("old".into());
            let slow = |_: &str| {
                entry.borrow_mut().clone_from(&now);
                true
            };
            assert!(!takes_over(read, slow), "{now:?}");
        }
        assert!(!takes_over(read, |_| true), "none");
    }

    #[test]
    fn secrets_come_back_as_they_went_in() {
        let secret = "https://hooks.example.com/services/T0/B0/xyz ü";
        let kept = protect(secret.as_bytes()).unwrap();
        assert!(!kept.windows(8).any(|w| w == b"example."));
        assert_eq!(unprotect(&kept).unwrap(), secret.as_bytes());
        assert_eq!(unprotect(b"not encrypted"), None);
    }

    /// A value name nothing stores: reading it reads nothing of the user's settings.
    const NOT_STORED: &str = "TestValueNothingStores";

    /// Values that aren't stored read as their defaults (read only: tests never
    /// write the registry, and outside the demo nothing is kept in memory).
    #[test]
    fn what_is_not_stored_reads_as_its_default() {
        assert!(!crate::demo::active());
        assert_eq!(read_dword(NOT_STORED), None);
        assert_eq!(read_string(NOT_STORED), None);
        assert_eq!(private_string(NOT_STORED), None);
        assert!(private_list(NOT_STORED).is_empty());
        assert_eq!(read_secret(NOT_STORED), None);
        assert_eq!(reg_string(KEY, &HSTRING::from(NOT_STORED)), None);
        assert_eq!(warn_level(NOT_STORED, &WARN_WEEKLY, 80), 80);
        let own = [None, None, None, None, None, Some(5), Some(0)];
        assert_eq!(parse_budgets(",,,,,5,0"), Some(own));
        assert_eq!(parse_budgets(" , ,,,, 5, 0 "), Some(own));
        assert_eq!(budgets_text(&own), ",,,,,5,0");
        // Not seven, not numbers, too big, or no day set: none.
        for bad in ["", ",,,", ",,,,,5,0,4", "a,,,,,5,0", "200,,,,,,", "-1,,,,,,", ",,,,,,"] {
            assert_eq!(parse_budgets(bad), None, "{bad}");
        }
        assert_eq!(priority_read(Service::Gotify, read_dword(NOT_STORED)), None);
        assert_eq!(priority_read(Service::Ntfy, read_dword(NOT_STORED)), None);
        assert_eq!(read_sound(NOT_STORED, 2), SoundChoice::Builtin(2));
        assert_eq!(read_sound(NOT_STORED, 0), SoundChoice::Off);
        // Outside the demo, nothing is kept in memory: a write would go to the registry.
        assert_eq!(demo_value(NOT_STORED, |_| Some(1)), None);
    }

    #[test]
    fn the_monitor_shows_what_is_chosen_while_on() {
        use crate::sysmon::{CPU, DISK, GPU, NET, RAM};
        let none = Prefs::defaults().monitor;
        assert_eq!((none.chosen(), none.bits()), (0, 0));
        let some = Monitor { cpu: true, net: true, ..none };
        assert_eq!((some.chosen(), some.bits()), (CPU | NET, 0));
        let all = Monitor { on: true, cpu: true, ram: true, gpu: true, net: true, disk: true, ..none };
        assert_eq!(all.bits(), CPU | RAM | GPU | NET | DISK);
    }

    /// Codex's warnings start as Claude's are set, and are its own once they're stored; how its week
    /// is split never comes from Claude's.
    #[test]
    fn codex_warnings_start_like_those_of_claude() {
        let stored = |numbers: &'static [(&'static str, u32)]| {
            limits_from(
                Provider::Codex,
                &move |name| numbers.iter().find(|(n, _)| *n == name).map(|(_, v)| *v),
                &|name| (name == "DayBudgets").then(|| "40,,,,,,".to_string()),
            )
        };
        assert_eq!(stored(&[]), Limits::default());
        let off =
            stored(&[("WarnWeekly", 0), ("WarnFiveHour", 0), ("WarnPace", 0), ("NotifyFree", 0), ("DailyBudget", 1)]);
        assert_eq!((off.warn_weekly, off.warn_five_hour, off.warn_pace, off.notify_free), (0, 0, false, false));
        assert_eq!(off.split(), Limits::default().split());
        let own = stored(&[("WarnWeekly", 0), ("CodexWarnWeekly", 90), ("WarnPace", 0), ("CodexWarnPace", 1)]);
        assert_eq!((own.warn_weekly, own.warn_pace), (90, true));
    }

    /// A fresh install: everything that contacts anything is off.
    #[test]
    fn defaults_keep_to_themselves() {
        let p = Prefs::defaults();
        assert!(!p.forge && !p.away && !p.mqtt && !p.mailbox && !p.own_extensions && !p.ci_addon && !p.copilot_limit);
        assert!(!p.codex_ask);
        assert!(!p.live_view && !p.web_companion);
        assert_eq!(p.web_port, 47832);
        assert!(!p.monitor.on && p.push.is_none() && p.mqtt_broker.is_none());
        // Pushes carry no reply until that's switched on.
        assert!(!p.away_reply);
        // Gotify gets no priority: the app's own in Gotify; ntfy none either: its default, 3.
        assert!(Away::ALL.iter().all(|k| p.priorities.get(Service::Gotify, *k).is_none()));
        assert!(Away::ALL.iter().all(|k| p.priorities.get(Service::Ntfy, *k).is_none()));
        // Merge requests show somewhere when they're switched on.
        assert!(p.forge_flyout || p.forge_bubbles);
        assert!(
            crate::limits::AGENTS.iter().all(|who| p.agent_on(*who) && p.limits(*who).checked() == *p.limits(*who))
        );
        assert!(COUNTDOWN_AT.contains(&p.countdown_at) && TURN_SECS.contains(&p.turn_secs));
        assert!(AWAY_MINUTES.contains(&p.away_minutes));
        assert!(SESSION_POLLS.iter().any(|(s, _)| *s == p.session_poll_secs));
        assert!(INTERVALS.iter().any(|(s, _)| *s == DEFAULT_INTERVAL));
        assert_eq!(INTERVALS.map(|(s, _)| s), crate::refresh::INTERVALS, "the ones both apps offer");
        assert_eq!(SESSION_POLLS.map(|(s, _)| s), crate::refresh::SESSION_POLLS, "the ones both apps offer");
        assert_eq!(VOLUMES.map(|(v, _)| v), [Volume::Quiet, Volume::Medium, Volume::Loud]);
    }

    /// Each agent's limit settings have names of their own; Claude's are the ones from before.
    #[test]
    fn each_agent_keeps_its_own_limit_settings() {
        assert_eq!(limit_name(Provider::Claude, "WarnWeekly"), "WarnWeekly");
        assert_eq!(limit_name(Provider::Codex, "WarnWeekly"), "CodexWarnWeekly");
        let mut p = Prefs::defaults();
        p.limits_mut(Provider::Codex).warn_weekly = 0;
        assert_eq!((p.limits(Provider::Claude).warn_weekly, p.limits(Provider::Codex).warn_weekly), (80, 0));
    }

    #[test]
    fn the_taskbar_shows_who_is_on() {
        let of = |claude, codex, taskbar_shows| {
            let p = Prefs { claude, codex, taskbar_shows, ..Prefs::defaults() };
            [Provider::Claude, Provider::Codex, Provider::Copilot].map(|who| p.in_taskbar(who))
        };
        assert_eq!(of(true, true, Shown::Both), [true; 3]);
        assert_eq!(of(true, true, Shown::Claude), [true, false, false]);
        assert_eq!(of(true, true, Shown::Codex), [false, true, false]);
        // One of them switched off: what's on shows, whatever was chosen before.
        assert_eq!(of(false, true, Shown::Claude), [false, true, true]);
        assert_eq!(of(true, false, Shown::Codex), [true, false, true]);
        assert_eq!(of(false, false, Shown::Both), [false, false, true]);
    }

    /// Gotify's priorities: 0 to 10 as they are, Default as a value that's none of them;
    /// a value that isn't 0 to 10 (or none) reads as Default.
    #[test]
    fn keeps_gotify_priorities() {
        let gotify = Service::Gotify;
        for p in [None, Some(0), Some(5), Some(10)] {
            assert_eq!(priority_read(gotify, Some(priority_stored(gotify, p))), p);
        }
        assert_eq!(priority_stored(gotify, None), 0xFFFF_FFFF);
        assert_eq!(priority_stored(gotify, Some(11)), PRIORITY_DEFAULT);
        for odd in [None, Some(11), Some(256), Some(u32::MAX)] {
            assert_eq!(priority_read(gotify, odd), None);
        }
        let mut prefs = Prefs::defaults();
        prefs.priorities.set(gotify, Away::Done, Some(8));
        prefs.priorities.set(gotify, Away::Cache, Some(42));
        assert_eq!(Away::ALL.map(|k| prefs.priorities.get(gotify, k)), [None, Some(8), None]);
        // Each kind of each service has its own value.
        let names: Vec<_> =
            PRIORITY_SERVICES.iter().flat_map(|s| Away::ALL.map(|k| priority_value(*s, k).unwrap())).collect();
        assert_eq!(names.len(), 6);
        assert!(names.iter().enumerate().all(|(i, n)| !names.iter().skip(i + 1).any(|m| m == n)));
        assert_eq!(names.first(), Some(&"NtfyPriorityNeedsYou"));
    }

    /// ntfy's priorities: 1 to 5 as they are; 0, 6 or more (or none) read as Default, and
    /// they're ntfy's own: Gotify's don't carry over, nor the other way round.
    #[test]
    fn keeps_ntfy_priorities() {
        let ntfy = Service::Ntfy;
        for p in [None, Some(1), Some(3), Some(5)] {
            assert_eq!(priority_read(ntfy, Some(priority_stored(ntfy, p))), p);
        }
        for odd in [Some(0), Some(6), Some(10)] {
            assert_eq!(priority_stored(ntfy, odd), PRIORITY_DEFAULT);
        }
        for odd in [None, Some(0), Some(6), Some(10), Some(u32::MAX)] {
            assert_eq!(priority_read(ntfy, odd), None);
        }
        let mut prefs = Prefs::defaults();
        prefs.priorities.set(ntfy, Away::NeedsYou, Some(5));
        prefs.priorities.set(ntfy, Away::Done, Some(2));
        prefs.priorities.set(ntfy, Away::Cache, Some(8));
        assert_eq!(Away::ALL.map(|k| prefs.priorities.get(ntfy, k)), [Some(5), Some(2), None]);
        prefs.priorities.set(Service::Gotify, Away::NeedsYou, Some(9));
        assert_eq!(prefs.priorities.get(ntfy, Away::NeedsYou), Some(5));
        // A push goes with the saved service's priority for its kind; the others take none.
        prefs.push = crate::push::Config::from_address("https://ntfy.sh/my-phone");
        assert_eq!(Away::ALL.map(|k| prefs.push_priority(k)), [Some(5), Some(2), None]);
        prefs.push = Some(crate::push::Config::Gotify { server: "https://g.example.org".into(), token: "A".into() });
        assert_eq!(prefs.push_priority(Away::NeedsYou), Some(9));
        prefs.push = Some(crate::push::Config::Slack { address: "https://hooks.slack.com/services/a".into() });
        assert_eq!(prefs.push_priority(Away::NeedsYou), None);
        prefs.priorities.set(Service::Slack, Away::NeedsYou, Some(3));
        assert_eq!(prefs.priorities.get(Service::Slack, Away::NeedsYou), None);
        assert_eq!(priority_value(Service::Discord, Away::Done), None);
    }

    #[test]
    fn encrypts_for_this_account() {
        let secret = b"s3cr@t password";
        let sealed = protect(secret).unwrap();
        assert!(!sealed.windows(secret.len()).any(|w| w == secret));
        assert_eq!(unprotect(&sealed).unwrap(), secret);
        assert_eq!(unprotect(b"not sealed"), None);
    }
}
