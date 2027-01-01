//! The Linux app's settings, in `~/.config/trayward/settings.json`: what its menu and its
//! settings window (`trayward-gtk`) change. Both programs read and write the file; the tray
//! reads it again when the window says it changed (`App1.Reload` over D-Bus). A setting
//! that's missing, or not one of its choices, is its default, which is the Windows app's.
//!
//! Each change is made to the file as it is then ([`Prefs::save_change`]): what the other
//! program saved meanwhile stays, and so does what this version doesn't know (a newer one's
//! settings window can save while the older tray still runs, right after an update). A file that isn't JSON is set aside (`settings.bad.json`)
//! rather than written over; one that can't be read is left alone, and nothing is saved over it.

use crate::sounds::SoundChoice;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use trayward_core::alerts::Levels;
use trayward_core::chimes::Volume;
use trayward_core::forecast::{Budget, DAY_BUDGET_MAX, DayBudgets, own_budgets};
use trayward_core::i18n::Choice;
use trayward_core::os;
use trayward_core::sounds::Kind;

pub use trayward_core::alerts::{COUNTDOWN_AT, FIVE_HOUR_LEVELS as WARN_FIVE_HOUR, WEEKLY_LEVELS as WARN_WEEKLY};
pub use trayward_core::away::MINUTES as AWAY_MINUTES;
pub use trayward_core::refresh::{INTERVALS, SESSION_POLLS};

/// Where away mode's push service is kept in the Secret Service (`os::secret`): its address
/// or token is a secret, so it isn't in the settings file.
pub const PUSH_SECRET: &str = "trayward:push";
/// Where the MQTT broker's password is kept in the Secret Service.
pub const MQTT_SECRET: &str = "trayward:mqtt";
/// The PIN phones send text with, as the core keeps it (salted and hashed), in the Secret Service.
pub const PIN_SECRET: &str = "trayward:web-pin";

/// The language: the system's, or one of Trayward's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    English,
    German,
}

impl Language {
    pub fn choice(self) -> Choice {
        match self {
            Language::System => Choice::System,
            Language::English => Choice::English,
            Language::German => Choice::German,
        }
    }
}

/// Where notifications show: as the desktop's own, or as a bubble next to Trayward in GNOME's top
/// bar, as Windows' (its GNOME Shell extension draws it; the desktop's, while it can't).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Popups {
    #[default]
    Desktop,
    Trayward,
}

/// The system monitor (off, as on Windows): which values, and how each shows next to the limits.
pub use trayward_core::sysmon::Monitor;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub notifications: bool,
    pub popups: Popups,
    /// How often the usage is asked for, in seconds: one of [`INTERVALS`].
    pub interval_secs: u32,
    /// When the limit warnings come (percent, 0: never): one of [`WARN_WEEKLY`].
    pub warn_weekly: u8,
    /// One of [`WARN_FIVE_HOUR`].
    pub warn_five_hour: u8,
    /// A notification when a limit that was nearly used up resets.
    pub notify_free: bool,
    /// From which level on a limit shows the time until it resets instead of the percentage: one of
    /// [`COUNTDOWN_AT`] (0: never).
    pub countdown_at: u8,
    /// Fable's own limit is shown, on plans that have one.
    pub fable: bool,
    /// On plans without a 5-hour limit, a simulated one (a day's share of the week).
    pub simulate_five_hour: bool,
    /// How each day's share of the weekly limit is set.
    pub daily_budget: Budget,
    /// The user's own budgets for some weekdays (Monday first, percent of the week).
    pub day_budgets: Option<DayBudgets>,
    /// Whether the week's pace may warn that it would use the limit up early.
    pub warn_pace: bool,
    /// Sessions archived in VS Code stay out of the menu.
    pub hide_archived: bool,
    /// Last week's numbers in a notification, on Monday morning.
    pub week_summary: bool,
    /// A sound with a session's notification (the desktop's sound theme).
    pub sounds: bool,
    /// What each kind sounds like, while sounds are on.
    pub needs_sound: SoundChoice,
    pub done_sound: SoundChoice,
    pub cache_sound: SoundChoice,
    /// How loud Trayward's own sounds are.
    pub volume: Volume,
    /// Sessions' numbers are kept after Claude Code deletes their transcripts.
    pub keep_stats: bool,
    /// How often the session lists are read, in seconds: one of [`SESSION_POLLS`].
    pub session_poll_secs: u32,
    /// Away mode: while nobody uses the PC, what needs the user goes to their phone too.
    pub away: bool,
    /// One of [`AWAY_MINUTES`].
    pub away_minutes: u32,
    /// Sessions that are done go to the phone too, not only those that need the user.
    pub away_done: bool,
    /// A push carries the agent's last reply.
    pub away_reply: bool,
    /// A waiting session's cache that runs out goes to the phone too.
    pub away_cache: bool,
    /// The push services' priority for each kind of push.
    pub priorities: trayward_core::away::Priorities,
    /// Codex CLI's limits and sessions (from `~/.codex`).
    pub codex: bool,
    /// Codex is asked for its limits as they are now (it asks OpenAI).
    pub codex_ask: bool,
    /// The flyout says what Codex's hooks are good for while they're off, until it's put away.
    pub codex_hint: bool,
    /// Copilot's agent's sessions (from `~/.copilot`).
    pub copilot: bool,
    /// Copilot's monthly limit, asked through `gh` with its own login.
    pub copilot_limit: bool,
    /// The web companion (experimental): limits, sessions and live views on the user's phone.
    pub web: bool,
    /// The port it listens on (1024 and up).
    pub web_port: u16,
    /// Phones allowed to send may type into a session whose terminal takes keys (tmux, GNU screen,
    /// kitty, WezTerm; experimental, off; with a PIN in the Secret Service, [`PIN_SECRET`]).
    pub web_send: bool,
    /// Those phones may answer a session's dialogs too (off; only while sending is on).
    pub web_answer: bool,
    /// MQTT: limits and sessions to the user's broker (Home Assistant).
    pub mqtt: bool,
    /// The broker, as `mqtt[s]://[user@]host[:port]`: without its password, which is in the
    /// Secret Service ([`MQTT_SECRET`]).
    pub mqtt_broker: Option<String>,
    /// How long the GPG key that signs git commits stays unlocked, in the menu.
    pub gpg_timer: bool,
    /// Merge and pull requests and their pipelines, through `glab` and `gh` (off: they talk to
    /// GitLab and GitHub).
    pub forge: bool,
    /// A notification when a pipeline of the user's ends or a request of theirs is merged.
    pub forge_notify: bool,
    /// The system monitor: the PC's load next to the limits and in the tooltip.
    pub monitor: Monitor,
    /// The session mailbox (`docs/mailbox.md`): what's unread in the menu.
    pub mailbox: bool,
    /// The mailbox's folder, set by hand; none: looked for above the sessions' folders.
    pub mailbox_dir: Option<String>,
    /// The user's own extensions (`docs/extensions.md`): files Trayward only reads.
    pub own_extensions: bool,
    /// The extensions switched on, by their id (a new one is off).
    pub extensions_on: Vec<String>,
    /// Once a day, GitHub is asked for a newer Trayward (nothing is downloaded).
    pub update_check: bool,
    pub language: Language,
    /// What these settings have been through ([`trayward_core::welcome::SETTINGS_VERSION`]); 0: a first
    /// start, or a Trayward from before it was kept.
    pub settings_version: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        let levels = Levels::default();
        Prefs {
            notifications: true,
            popups: Popups::default(),
            interval_secs: 120,
            warn_weekly: levels.weekly,
            warn_five_hour: levels.five_hour,
            notify_free: true,
            countdown_at: 95,
            fable: true,
            simulate_five_hour: false,
            daily_budget: Budget::default(),
            day_budgets: None,
            warn_pace: levels.pace,
            hide_archived: true,
            week_summary: true,
            sounds: true,
            needs_sound: SoundChoice::Desktop,
            done_sound: SoundChoice::Desktop,
            cache_sound: SoundChoice::Desktop,
            volume: Volume::default(),
            keep_stats: true,
            session_poll_secs: 2,
            away: false,
            away_minutes: 10,
            away_done: true,
            away_reply: false,
            away_cache: false,
            priorities: trayward_core::away::Priorities::default(),
            codex: true,
            codex_ask: false,
            codex_hint: true,
            copilot: true,
            copilot_limit: false,
            web: false,
            web_port: trayward_core::web::server::PORT,
            web_send: false,
            web_answer: false,
            mqtt: false,
            mqtt_broker: None,
            gpg_timer: false,
            forge: false,
            forge_notify: true,
            monitor: Monitor::default(),
            mailbox: false,
            mailbox_dir: None,
            own_extensions: false,
            extensions_on: Vec::new(),
            update_check: true,
            language: Language::System,
            settings_version: 0,
        }
    }
}

impl Prefs {
    fn path() -> Option<PathBuf> {
        Some(os::config_home()?.join("trayward").join("settings.json"))
    }

    /// The saved settings; the defaults for what isn't there, can't be read or isn't a choice.
    pub fn load() -> Prefs {
        Self::read().unwrap_or_default()
    }

    /// The saved settings, or why the file can't be read (it's left as it is then). No file, or
    /// one that isn't JSON (set aside), is the defaults.
    pub fn read() -> Result<Prefs, String> {
        Self::read_from(&Self::path().ok_or_else(no_folder)?)
    }

    /// The settings saved at `path`, as [`Prefs::read`] reads them.
    fn read_from(path: &Path) -> Result<Prefs, String> {
        Self::raw(path).map(Self::understood)
    }

    /// What the file at `path` has, whether this version knows it or not.
    fn raw(path: &Path) -> Result<Settings, String> {
        let text = match std::fs::read(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::new()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if let Ok(serde_json::Value::Object(read)) = serde_json::from_slice(&text) {
            return Ok(read);
        }
        // Not JSON (a typo by hand, a cut-off write): kept for the user to look at, not
        // written over by the next save.
        // (The demo changes nothing of the user's: it leaves the file where it is.)
        if !trayward_core::demo::active() {
            let _ = std::fs::rename(path, path.with_extension("bad.json"));
        }
        Ok(Settings::new())
    }

    /// [`Prefs::read_from`], the defaults when it can't be read.
    #[cfg(test)]
    fn load_from(path: &Path) -> Prefs {
        Self::read_from(path).unwrap_or_default()
    }

    /// The settings in `text` (the defaults when it isn't JSON), as they're read from the file.
    #[cfg(test)]
    fn from_json(text: &[u8]) -> Prefs {
        serde_json::from_slice(text).map(Self::understood).unwrap_or_default()
    }

    /// The settings in `read`: each one that can't be read (another version's choice, a typo) is
    /// its default, and the others are kept.
    fn understood(read: Settings) -> Prefs {
        let mut kept = Settings::new();
        for (key, value) in read {
            let mut one = kept.clone();
            one.insert(key.clone(), value.clone());
            if serde_json::from_value::<Prefs>(serde_json::Value::Object(one)).is_ok() {
                kept.insert(key, value);
            }
        }
        serde_json::from_value::<Prefs>(serde_json::Value::Object(kept)).unwrap_or_default().checked()
    }

    /// Each setting one of its choices: one that isn't is its default.
    fn checked(self) -> Prefs {
        let d = Prefs::default();
        Prefs {
            interval_secs: if INTERVALS.contains(&self.interval_secs) { self.interval_secs } else { d.interval_secs },
            warn_weekly: if WARN_WEEKLY.contains(&self.warn_weekly) { self.warn_weekly } else { d.warn_weekly },
            warn_five_hour: if WARN_FIVE_HOUR.contains(&self.warn_five_hour) {
                self.warn_five_hour
            } else {
                d.warn_five_hour
            },
            countdown_at: if COUNTDOWN_AT.contains(&self.countdown_at) { self.countdown_at } else { d.countdown_at },
            session_poll_secs: if SESSION_POLLS.contains(&self.session_poll_secs) {
                self.session_poll_secs
            } else {
                d.session_poll_secs
            },
            // More than the week for one day is a typo by hand: the days share the week then.
            day_budgets: self
                .day_budgets
                .filter(|days| days.iter().flatten().all(|v| *v <= DAY_BUDGET_MAX))
                .and_then(own_budgets),
            needs_sound: self.needs_sound.checked(),
            done_sound: self.done_sound.checked(),
            cache_sound: self.cache_sound.checked(),
            away_minutes: if AWAY_MINUTES.contains(&self.away_minutes) { self.away_minutes } else { d.away_minutes },
            web_port: if trayward_core::web::companion::PORTS.contains(&self.web_port) {
                self.web_port
            } else {
                d.web_port
            },
            ..self
        }
    }

    /// How the week is split into its days, for the core's plan.
    pub fn split(&self) -> (Budget, Option<DayBudgets>) {
        (self.daily_budget, self.day_budgets)
    }

    /// The sound chosen for `kind`.
    pub fn sound(&self, kind: Kind) -> &SoundChoice {
        match kind {
            Kind::NeedsYou => &self.needs_sound,
            Kind::Done => &self.done_sound,
            Kind::Cache => &self.cache_sound,
        }
    }

    /// Away mode's settings for the core's decisions.
    pub fn away(&self) -> trayward_core::away::Settings {
        trayward_core::away::Settings {
            on: self.away,
            minutes: self.away_minutes,
            done: self.away_done,
            cache: self.away_cache,
        }
    }

    /// The warnings' levels for the core's alerts.
    pub fn levels(&self) -> Levels {
        Levels { weekly: self.warn_weekly, five_hour: self.warn_five_hour, pace: self.warn_pace }
    }

    /// Saves what changed from `before` to `after` into the file as it is now, and gives the
    /// settings as saved: what the other program (the tray, the settings window) saved meanwhile
    /// stays. Nothing is saved over a file that can't be read. Reads and writes a file: not on a
    /// loop that mustn't wait. "Keep statistics" switched off deletes what was kept right here: the
    /// tray may not run, or only read the settings once it's on again.
    pub fn save_change(before: &Prefs, after: &Prefs) -> Result<Prefs, String> {
        Self::save_change_at(&Self::path().ok_or_else(no_folder)?, before, after)
    }

    /// [`Prefs::save_change`] with the file at `path`.
    fn save_change_at(path: &Path, before: &Prefs, after: &Prefs) -> Result<Prefs, String> {
        // One change at a time in this program: two at once would each read the file before the
        // other's save.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut file = Self::raw(path)?;
        let changes = after.changes_from(before);
        let mut merged = Self::understood(file.clone()).by_name()?;
        merged.extend(changes.clone());
        let merged = serde_json::from_value::<Prefs>(serde_json::Value::Object(merged)).map_err(|e| e.to_string())?;
        let merged = merged.checked();
        // What didn't change stays as it is in the file, also what this version doesn't understand.
        for (key, value) in merged.by_name()? {
            if changes.contains_key(&key) || !file.contains_key(&key) {
                file.insert(key, value);
            }
        }
        // First: when that fails, the switch stays on and can be tried again.
        if changes.contains_key("keep_stats") && !merged.keep_stats {
            trayward_core::keep::delete_all()?;
        }
        write(path, &file)?;
        Ok(merged)
    }

    /// The settings by their names in the file.
    fn by_name(&self) -> Result<Settings, String> {
        match serde_json::to_value(self).map_err(|e| e.to_string())? {
            serde_json::Value::Object(all) => Ok(all),
            _ => Ok(Settings::new()),
        }
    }

    /// The settings that differ from `before`, by their names in the file.
    fn changes_from(&self, before: &Prefs) -> Settings {
        let (Ok(now), Ok(then)) = (self.by_name(), before.by_name()) else { return Settings::new() };
        now.into_iter().filter(|(key, value)| then.get(key) != Some(value)).collect()
    }

    /// The file at `path` with these settings alone.
    #[cfg(test)]
    fn save_to(&self, path: &Path) -> Result<(), String> {
        write(path, &self.by_name()?)
    }
}

/// Settings by their names in the file.
type Settings = serde_json::Map<String, serde_json::Value>;

/// Written beside the file and moved over it once on the disk, so an interrupted write (a
/// power cut) leaves the old file whole.
fn write(path: &Path, settings: &Settings) -> Result<(), String> {
    let dir = path.parent().ok_or_else(no_folder)?;
    let text = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    // A file of this program's own: the tray and the settings window may both save.
    let new = path.with_extension(format!("json.{}.new", std::process::id()));
    os::create_private_dir(dir)
        .and_then(|()| os::replace_file(path, &new, &text))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Why there's no settings file to read or write.
fn no_folder() -> String {
    trayward_core::i18n::t("There's no folder for settings (HOME isn't set)").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_settings_are_the_windows_apps_defaults() {
        let p = Prefs::from_json(b"");
        assert_eq!(p, Prefs::default());
        assert!(p.update_check && p.notifications && p.hide_archived && p.warn_pace && p.week_summary && p.sounds);
        assert_eq!((p.interval_secs, p.warn_weekly, p.warn_five_hour), (120, 80, 90));
        // Away mode is off until switched on, and sends no replies.
        assert!(!p.away && p.away_done && !p.away_reply && !p.away_cache && p.away_minutes == 10);
        assert!(!p.mqtt && p.mqtt_broker.is_none());
        // The other agents as on Windows: read when found, Copilot's limit only when asked for.
        assert!(p.codex && p.copilot && !p.copilot_limit && !p.codex_ask);
        assert!(!p.web && p.web_port == trayward_core::web::server::PORT && !p.web_send && !p.web_answer);
        assert_eq!(Prefs::from_json(br#"{"web_port": 80}"#).web_port, p.web_port);
        assert_eq!(p.language, Language::System);
        // The mailbox and the user's own extensions are off, as on Windows; none of them chosen.
        assert!(!p.mailbox && p.mailbox_dir.is_none() && !p.own_extensions && p.extensions_on.is_empty());
        // A file from before the window: only what the menu changed.
        let old = Prefs::from_json(br#"{"notifications": false}"#);
        assert_eq!(old, Prefs { notifications: false, ..Prefs::default() });
    }

    #[test]
    fn a_setting_not_among_its_choices_is_its_default() {
        let p = Prefs::from_json(
            br#"{"interval_secs": 5, "warn_weekly": 99, "warn_five_hour": 0, "language": "elvish", "extra": 1}"#,
        );
        // The language can't be read: it's the default, and the rest is kept (or checked).
        assert_eq!(p.language, Language::System);
        assert_eq!((p.interval_secs, p.warn_weekly, p.warn_five_hour), (120, 80, 0));
        // A value of the wrong kind: that one's default, the others kept.
        let p = Prefs::from_json(br#"{"notifications": "yes", "away": true, "mqtt_broker": "mqtt://ha"}"#);
        assert!(p.notifications && p.away);
        assert_eq!(p.mqtt_broker.as_deref(), Some("mqtt://ha"));
        assert_eq!(Prefs::from_json(b"not json"), Prefs::default());
        let p = Prefs::from_json(
            br#"{"interval_secs": 5, "warn_weekly": 99, "warn_five_hour": 0, "language": "german", "away_minutes": 7}"#,
        );
        assert_eq!((p.interval_secs, p.warn_weekly, p.warn_five_hour), (120, 80, 0));
        assert_eq!(p.away_minutes, 10);
        assert_eq!(p.language.choice(), Choice::German);
        assert_eq!(p.levels(), Levels { weekly: 80, five_hour: 0, pace: true });
    }

    #[test]
    fn budgets_and_sounds_that_cant_be_are_left_out() {
        let p = Prefs::from_json(
            br#"{"day_budgets": [null,null,null,null,null,5,0], "daily_budget": "even", "countdown_at": 7,
                "session_poll_secs": 1, "needs_sound": {"builtin": 2}, "done_sound": {"builtin": 8}}"#,
        );
        assert_eq!(p.split(), (Budget::Even, Some([None, None, None, None, None, Some(5), Some(0)])));
        assert_eq!((p.countdown_at, p.session_poll_secs), (95, 2));
        assert_eq!(p.sound(Kind::NeedsYou), &SoundChoice::Builtin(2));
        assert_eq!((p.sound(Kind::Done), p.sound(Kind::Cache)), (&SoundChoice::Desktop, &SoundChoice::Desktop));
        let days = |json: &[u8]| Prefs::from_json(json).day_budgets;
        assert_eq!(days(br#"{"day_budgets": [101,null,null,null,null,null,null]}"#), None);
        assert_eq!(days(br#"{"day_budgets": [null,null,null,null,null,null,null]}"#), None);
        assert_eq!(days(br#"{"day_budgets": [1,2]}"#), None);
    }

    #[test]
    fn written_as_it_is_read() {
        let p = Prefs {
            interval_secs: 300,
            language: Language::English,
            mailbox_dir: Some("/home/me/.claude-mailbox".into()),
            extensions_on: vec!["nas-backup".into()],
            ..Prefs::default()
        };
        let text = serde_json::to_vec(&p).unwrap();
        assert_eq!(Prefs::from_json(&text), p);
        assert!(String::from_utf8(text).unwrap().contains("\"language\":\"english\""));
    }

    #[test]
    fn saved_and_read_again_from_its_file() {
        let folder = crate::test_bus::Dir::new("prefs");
        let dir = folder.path().to_path_buf();
        let path = dir.join("trayward").join("settings.json");
        assert_eq!(Prefs::load_from(&path), Prefs::default(), "no file: the defaults");
        let prefs = Prefs { interval_secs: 300, away: true, ..Prefs::default() };
        prefs.save_to(&path).unwrap();
        assert_eq!(Prefs::load_from(&path), prefs);
        assert!(std::fs::read_dir(path.parent().unwrap()).unwrap().count() == 1, "nothing left beside it");
        // Where it can't be written: why, and the old file whole.
        std::fs::create_dir_all(dir.join("blocked").join("settings.json")).unwrap();
        assert!(prefs.save_to(&dir.join("blocked").join("settings.json")).is_err());
        // A folder where the file should be can't be read: that's said, and nothing is saved over it.
        let blocked = dir.join("blocked").join("settings.json");
        assert!(Prefs::read_from(&blocked).is_err());
        assert!(Prefs::save_change_at(&blocked, &Prefs::default(), &prefs).is_err());
        assert!(blocked.is_dir());
        assert_eq!(prefs.levels().weekly, prefs.warn_weekly);
        assert_eq!(Language::German.choice(), Choice::German);
    }

    /// The menu and the settings window both save: each saves only what it changed, so neither
    /// puts back what the other changed meanwhile.
    #[test]
    fn a_change_keeps_what_the_other_program_saved() {
        let folder = crate::test_bus::Dir::new("change");
        let dir = folder.path().to_path_buf();
        let path = dir.join("settings.json");
        // The window opened on the defaults; the menu switched notifications off since.
        let window = Prefs::default();
        let menu = Prefs { notifications: false, ..Prefs::default() };
        menu.save_to(&path).unwrap();
        let after = Prefs { sounds: false, ..window.clone() };
        let saved = Prefs::save_change_at(&path, &window, &after).unwrap();
        assert_eq!(saved, Prefs { notifications: false, sounds: false, ..Prefs::default() });
        assert_eq!(Prefs::load_from(&path), saved);
        // Nothing changed: nothing written but what's there.
        assert_eq!(Prefs::save_change_at(&path, &saved, &saved).unwrap(), saved);
    }

    /// Without a tray that hears of it, and also when it's switched on again at once.
    #[test]
    fn switching_keep_statistics_off_deletes_them() {
        let folder = crate::test_bus::Dir::new("keep-off");
        let (path, kept) = (folder.path().join("settings.json"), folder.path().join("kept"));
        trayward_core::keep::use_dir(&kept);
        std::fs::create_dir_all(kept.join("linux")).unwrap();
        std::fs::write(kept.join("linux/a.json"), "{}").unwrap();
        let on = Prefs::default();
        let quiet = Prefs { sounds: false, ..on.clone() };
        let on = Prefs::save_change_at(&path, &on, &quiet).unwrap();
        assert!(kept.exists(), "another setting leaves them");
        let off = Prefs { keep_stats: false, ..on.clone() };
        let off = Prefs::save_change_at(&path, &on, &off).unwrap();
        assert!(!kept.exists());
        assert_eq!(Prefs::save_change_at(&path, &off, &on).unwrap(), on);
        // They can't be deleted (a file in the folder's place): said, and the switch stays on.
        std::fs::write(&kept, "x").unwrap();
        assert!(Prefs::save_change_at(&path, &on, &off).is_err());
        assert_eq!(Prefs::load_from(&path), on);
    }

    /// After an update the older tray still runs while the new settings window saves: what the
    /// tray saves then leaves what it doesn't know as it is.
    #[test]
    fn a_change_keeps_what_a_newer_version_saved() {
        let folder = crate::test_bus::Dir::new("newer");
        let path = folder.path().join("settings.json");
        std::fs::write(&path, br#"{"new_switch": true, "language": "elvish", "sounds": false, "interval_secs": 45}"#)
            .unwrap();
        let before = Prefs::load_from(&path);
        let after = Prefs { notifications: false, ..before.clone() };
        assert_eq!(Prefs::save_change_at(&path, &before, &after).unwrap(), after);
        let saved: Settings = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["new_switch"], true);
        assert_eq!((&saved["language"], &saved["interval_secs"]), (&"elvish".into(), &45.into()));
        assert_eq!((&saved["notifications"], &saved["sounds"]), (&false.into(), &false.into()));
        // Chosen anew, it's this version's choice.
        let german = Prefs { language: Language::German, ..after.clone() };
        Prefs::save_change_at(&path, &after, &german).unwrap();
        assert_eq!(Prefs::load_from(&path).language, Language::German);
    }

    /// A file that isn't JSON is set aside, not written over; the defaults until it's fixed.
    #[test]
    fn a_damaged_file_is_set_aside() {
        let folder = crate::test_bus::Dir::new("bad");
        let dir = folder.path().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, b"{\"notifications\": fal").unwrap();
        assert_eq!(Prefs::read_from(&path).unwrap(), Prefs::default());
        assert!(!path.exists());
        assert_eq!(std::fs::read(dir.join("settings.bad.json")).unwrap(), b"{\"notifications\": fal");
    }
}
