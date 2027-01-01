//! Trayward's logic, without the UI: what the AI coding agents' files and APIs
//! say (Claude Code, Codex CLI, GitHub Copilot), session states, limits and
//! their forecasts, alerts, statistics, kept state, MQTT, push, the update
//! check, the user's own extensions, the web companion's server, and the thread that
//! reads the sessions' files (`collector`). Everything it needs from the system goes through [`os`], so the same
//! logic can serve an app on another system. The Windows app (the root crate)
//! adds the taskbar widget, the windows and the settings.

pub mod addon;
pub mod alerts;
pub mod away;
pub mod chimes;
pub mod codex;
pub mod codex_ask;
pub mod codex_heard;
pub mod codex_stats;
pub mod collector;
pub mod copilot;
pub mod demo;
pub mod docs;
pub mod export;
pub mod extensions;
pub mod flyout_text;
pub mod forecast;
pub mod forge;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
pub mod gpg;
pub mod hook;
pub mod i18n;
pub mod jsonl;
pub mod keep;
pub mod limits;
pub mod lists;
pub mod live;
pub mod log;
pub mod mailbox;
pub mod markdown;
pub mod mqtt;
pub mod os;
mod percent;
pub mod projects;
pub mod provider;
pub mod push;
pub mod refresh;
pub mod registry;
pub mod resume;
pub mod rich;
pub mod self_update;
pub mod sessions;
pub mod setup;
pub mod snooze;
pub mod sounds;
pub mod stats;
pub mod stats_text;
pub mod status;
pub mod store;
pub mod sysmon;
pub mod terminal;
pub mod timefmt;
pub mod tracking;
pub mod transcripts;
pub mod update;
pub mod usage;
pub mod vscode;
pub mod vscode_state;
pub mod web;
pub mod week_chart;
pub mod welcome;
