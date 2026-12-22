//! The Linux app's settings, in `~/.config/trayward/settings.json`: what its menu and its
//! settings window (`trayward-gtk`) change. Both programs read and write the file; the tray
//! reads it again when the window says it changed (`App1.Reload` over D-Bus). A setting
//! that's missing, or not one of its choices, is its default, which is the Windows app's.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use trayward_core::alerts::Levels;
use trayward_core::i18n::Choice;
use trayward_core::os;

/// How often the usage can be asked for (seconds), as on Windows.
pub const INTERVALS: [u32; 5] = [60, 120, 300, 600, 900];
/// The weekly limit's warning levels (0: none), as on Windows.
pub const WARN_WEEKLY: [u8; 4] = [0, 70, 80, 90];
/// The 5-hour limit's warning levels (0: none), as on Windows.
pub const WARN_FIVE_HOUR: [u8; 4] = [0, 75, 90, 95];
/// After how many idle minutes away mode counts the user as away, as on Windows.
pub const AWAY_MINUTES: [u32; 4] = [5, 10, 15, 30];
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

/// The system monitor (off, as on Windows): which values, and how each shows next to the limits.
pub use trayward_core::sysmon::Monitor;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub notifications: bool,
    /// How often the usage is asked for, in seconds: one of [`INTERVALS`].
    pub interval_secs: u32,
    /// When the limit warnings come (percent, 0: never): one of [`WARN_WEEKLY`].
    pub warn_weekly: u8,
    /// One of [`WARN_FIVE_HOUR`].
    pub warn_five_hour: u8,
    /// Whether the week's pace may warn that it would use the limit up early.
    pub warn_pace: bool,
    /// Sessions archived in VS Code stay out of the menu.
    pub hide_archived: bool,
    /// Last week's numbers in a notification, on Monday morning.
    pub week_summary: bool,
    /// A sound with a session's notification (the desktop's sound theme).
    pub sounds: bool,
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
    pub language: Language,
}

impl Default for Prefs {
    fn default() -> Self {
        let levels = Levels::default();
        Prefs {
            notifications: true,
            interval_secs: 120,
            warn_weekly: levels.weekly,
            warn_five_hour: levels.five_hour,
            warn_pace: levels.pace,
            hide_archived: true,
            week_summary: true,
            sounds: true,
            away: false,
            away_minutes: 10,
            away_done: true,
            away_reply: false,
            away_cache: false,
            priorities: trayward_core::away::Priorities::default(),
            codex: true,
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
            language: Language::System,
        }
    }
}

impl Prefs {
    fn path() -> Option<PathBuf> {
        Some(os::config_home()?.join("trayward").join("settings.json"))
    }

    /// The saved settings; the defaults for what isn't there, can't be read or isn't a choice.
    pub fn load() -> Prefs {
        Self::path().map(|p| Self::load_from(&p)).unwrap_or_default()
    }

    /// The settings saved at `path`, as [`Prefs::load`] reads them.
    fn load_from(path: &Path) -> Prefs {
        Self::from_json(std::fs::read(path).as_deref().unwrap_or_default())
    }

    /// The settings in `text`: each one that can't be read (another version's choice, a typo) is
    /// its default, and the others are kept: the next save doesn't lose them.
    fn from_json(text: &[u8]) -> Prefs {
        let Ok(serde_json::Value::Object(read)) = serde_json::from_slice(text) else { return Prefs::default() };
        let mut kept = serde_json::Map::new();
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
            away_minutes: if AWAY_MINUTES.contains(&self.away_minutes) { self.away_minutes } else { d.away_minutes },
            web_port: if trayward_core::web::companion::PORTS.contains(&self.web_port) {
                self.web_port
            } else {
                d.web_port
            },
            ..self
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

    /// Best effort: a setting that wasn't saved only comes back as it was. Written beside
    /// and moved over it, so an interrupted write leaves the old file whole.
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path().ok_or("no folder for settings (HOME isn't set)")?)
    }

    /// [`Prefs::save`] to `path`.
    fn save_to(&self, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("no folder for settings")?;
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        // A file of this program's own: the tray and the settings window may both save.
        let new = path.with_extension(format!("json.{}.new", std::process::id()));
        std::fs::create_dir_all(dir)
            .and_then(|()| std::fs::write(&new, text))
            .and_then(|()| std::fs::rename(&new, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_settings_are_the_windows_apps_defaults() {
        let p = Prefs::from_json(b"");
        assert_eq!(p, Prefs::default());
        assert!(p.notifications && p.hide_archived && p.warn_pace && p.week_summary && p.sounds);
        assert_eq!((p.interval_secs, p.warn_weekly, p.warn_five_hour), (120, 80, 90));
        // Away mode is off until switched on, and sends no replies.
        assert!(!p.away && p.away_done && !p.away_reply && !p.away_cache && p.away_minutes == 10);
        assert!(!p.mqtt && p.mqtt_broker.is_none());
        // The other agents as on Windows: read when found, Copilot's limit only when asked for.
        assert!(p.codex && p.copilot && !p.copilot_limit);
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
        let dir = std::env::temp_dir().join(format!("trayward-prefs-{}", std::process::id()));
        let path = dir.join("trayward").join("settings.json");
        assert_eq!(Prefs::load_from(&path), Prefs::default(), "no file: the defaults");
        let prefs = Prefs { interval_secs: 300, away: true, ..Prefs::default() };
        prefs.save_to(&path).unwrap();
        assert_eq!(Prefs::load_from(&path), prefs);
        assert!(std::fs::read_dir(path.parent().unwrap()).unwrap().count() == 1, "nothing left beside it");
        // Where it can't be written: why, and the old file whole.
        std::fs::create_dir_all(dir.join("blocked").join("settings.json")).unwrap();
        assert!(prefs.save_to(&dir.join("blocked").join("settings.json")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(prefs.levels().weekly, prefs.warn_weekly);
        assert_eq!(Language::German.choice(), Choice::German);
    }
}
