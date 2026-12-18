//! What the tray tells its windows over `App1.State` (JSON): the settings' status lines (the GPG
//! key timer's setup, merge and pull requests, `glab` and `gh`, each host's login) and the live
//! view's dialog. The same types on both ends, so neither names a field or a tone by hand.

use serde::{Deserialize, Serialize};
use trayward_core::forge::Forge;
use trayward_core::status::Status;

/// How what the settings and the live view show stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The followed session's dialog, while its live view is open and it shows one.
    pub live: Option<Dialog>,
    /// The GPG key timer's setup.
    pub gpg: Status,
    pub forge: Forges,
}

/// How merge and pull requests stand: on or off and why, each tool, each host's login.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Forges {
    pub line: Status,
    pub tools: Vec<Tool>,
    pub hosts: Vec<Host>,
}

/// `glab` or `gh`, and how it stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub line: Status,
}

/// A host a tool knows, and how its login stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Host {
    pub forge: Forge,
    pub name: String,
    /// Trayward keeps a token of its own for it.
    pub token: bool,
    pub line: Status,
}

impl Host {
    /// What its row is made of: when this changes, the row is made anew (its line changes in
    /// place).
    pub fn key(&self) -> (Forge, String, bool) {
        (self.forge, self.name.clone(), self.token)
    }
}

/// The dialog a session shows in tmux, for its live view: what it asks, and the options that
/// can be picked there (their numbers and labels).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dialog {
    /// The session.
    pub id: String,
    pub text: Vec<String>,
    pub options: Vec<(u32, String)>,
}

impl State {
    /// The state as the tray sent it; nothing known when it doesn't run or sent something else.
    pub fn parse(json: &str) -> State {
        serde_json::from_str(json).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::status::Tone;

    #[test]
    fn goes_to_the_window_and_back_as_it_was() {
        let state = State {
            live: Some(Dialog { id: "s1".into(), text: vec!["Proceed?".into()], options: vec![(1, "Yes".into())] }),
            gpg: Status::new(Tone::Good, "✓ gpg-agent"),
            forge: Forges {
                line: Status::new(Tone::Warn, "No tool"),
                tools: vec![Tool { name: "glab".into(), line: Status::new(Tone::Bad, "Not found") }],
                hosts: vec![Host {
                    forge: Forge::GitHub,
                    name: "github.com".into(),
                    token: true,
                    line: Status::new(Tone::Busy, "Checking…"),
                }],
            },
        };
        let json = serde_json::to_string(&state).unwrap();
        // Tones and forges by name.
        assert!(json.contains(r#""tone":"warn""#) && json.contains(r#""forge":"github""#), "{json}");
        assert_eq!(State::parse(&json), state);
        assert_eq!(state.forge.hosts[0].key(), (Forge::GitHub, "github.com".to_string(), true));
        // The tray doesn't run, or an older one sent less: what's missing is its default.
        assert_eq!(State::parse(""), State::default());
        assert_eq!(State::parse(r#"{"gpg":{"tone":"bad","text":"x"}}"#).gpg, Status::new(Tone::Bad, "x"));
        assert_eq!(State::parse(r#"{"gpg":{"tone":"bad","text":"x"}}"#).live, None);
    }
}
