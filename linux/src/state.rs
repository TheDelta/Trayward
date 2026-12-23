//! What the tray tells its windows (JSON): over `App1.State` the settings' status lines (the GPG
//! key timer's setup, merge and pull requests, `glab` and `gh`, each host's login, the mailbox's
//! folder and inboxes, the extensions' files) and the open live views' dialogs; over `Web1.State`
//! how the web companion stands ([`Web`]). The same types on both ends, so neither names a field
//! or a tone by hand.

use serde::{Deserialize, Serialize};
use trayward_core::forge::Forge;
use trayward_core::mailbox::InboxRow;
use trayward_core::status::Status;
use trayward_core::web::activity::Row;

/// How what the settings and the live view show stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The dialogs of the sessions whose live views are open, for those that show one.
    #[serde(deserialize_with = "understood")]
    pub dialogs: Vec<Dialog>,
    /// The GPG key timer's setup.
    pub gpg: Status,
    pub forge: Forges,
    pub mailbox: Mailbox,
    pub extensions: Extensions,
    /// Whether the desktop says how long the PC has been idle (away mode and phones typing need
    /// it): `None` until the tray asked, or from another version.
    pub idle: Option<bool>,
    /// Something Trayward keeps is in a locked keyring: it's used once that's unlocked (the
    /// windows offer it: `App1.Recheck`).
    pub keyring_locked: bool,
    /// How the update check stands.
    pub update: Status,
    /// The menu's switches as they are, so the window's follow what the menu changed.
    pub menu: Menu,
}

/// The switches the menu has too: each as the tray knows it, `None` when it doesn't say (another
/// version, or the hooks where they can't be).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Menu {
    pub notifications: Option<bool>,
    pub autostart: Option<bool>,
    pub hooks: Option<bool>,
}

/// How the session mailbox stands, while it's on: its folder, and its inboxes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mailbox {
    pub line: Status,
    pub inboxes: Vec<InboxRow>,
}

/// The user's own extensions: their folder, how it stands, and each file read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Extensions {
    pub line: Status,
    /// The folder, to open it (also before there's anything in it).
    pub dir: Option<String>,
    pub files: Vec<ExtensionFile>,
}

/// A file in the extensions' folder: its extension, switched on and off by its id, or (no id) a
/// file that can't be shown and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtensionFile {
    pub id: Option<String>,
    /// The extension's label, or the file's name.
    pub label: String,
    /// The id, file and description, or what's wrong with the file.
    pub detail: String,
    /// What can be picked for it, as it stands.
    #[serde(default, deserialize_with = "understood")]
    pub options: Vec<trayward_core::extensions::options::Setting>,
}

/// How merge and pull requests stand: on or off and why, each tool, each host's login.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Forges {
    pub line: Status,
    #[serde(deserialize_with = "understood")]
    pub tools: Vec<Tool>,
    #[serde(deserialize_with = "understood")]
    pub hosts: Vec<Host>,
}

/// The entries of a list that this version understands: the tray and its windows can be of
/// different versions for a while (a package updated while the tray runs), and one entry of a
/// newer shape mustn't cost the window every line it shows.
fn understood<'de, D, T>(from: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let all = Vec::<serde_json::Value>::deserialize(from)?;
    Ok(all.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).collect())
}

/// `glab` or `gh`, and how it stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub name: String,
    pub line: Status,
}

/// A host a tool knows, and how its login stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Host {
    /// Without one this version knows, the host isn't shown.
    pub forge: Forge,
    #[serde(default)]
    pub name: String,
    /// Trayward keeps a token of its own for it.
    #[serde(default)]
    pub token: bool,
    #[serde(default)]
    pub line: Status,
}

impl Host {
    /// What its row is made of: when this changes, the row is made anew (its line changes in
    /// place).
    pub fn key(&self) -> (Forge, String, bool) {
        (self.forge, self.name.clone(), self.token)
    }
}

/// The dialog a session shows in a terminal keys reach, for its live view: what it asks, the
/// options that can be picked there (their numbers and labels), and its key, which a pick names
/// so that nothing is pressed under another dialog shown since.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dialog {
    /// The session.
    pub id: String,
    pub text: Vec<String>,
    pub options: Vec<(u32, String)>,
    pub key: String,
}

impl State {
    /// The dialog session `id`'s live view shows, if its session shows one.
    pub fn dialog_of(&self, id: &str) -> Option<&Dialog> {
        self.dialogs.iter().find(|d| d.id == id)
    }
}

impl State {
    /// The state as the tray sent it; nothing known when it doesn't run or sent something else.
    pub fn parse(json: &str) -> State {
        serde_json::from_str(json).unwrap_or_default()
    }
}

/// How the web companion stands, for the settings window (`Web1.State`): never a device's key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Web {
    /// Where it is; none in the demo, where nothing listens.
    pub phase: Option<WebPhase>,
    /// The addresses it listens on, while it does.
    pub listening: Vec<String>,
    /// Why it couldn't start.
    pub failure: Option<String>,
    /// The PC's public addresses it found and left out.
    pub public: Vec<String>,
    pub cert: Option<Cert>,
    /// The pairing code the pairing window shows, or why there's none.
    pub code: Option<PairCode>,
    /// A phone that sent the code and asks to pair.
    pub asking: Option<Asking>,
    #[serde(deserialize_with = "understood")]
    pub devices: Vec<Device>,
    /// A PIN for typing from phones is kept.
    pub pin: bool,
    /// What phones did and tried, the newest first.
    #[serde(deserialize_with = "understood")]
    pub activity: Vec<Row>,
}

/// Where the web companion is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WebPhase {
    Off,
    Starting,
    Listening,
    /// No private network to listen on.
    NoNetwork,
    Failed,
    /// One a newer tray knows: shown as off.
    #[serde(other)]
    Unknown,
}

/// Its certificates' fingerprints, to compare on the phone, and until when the CA holds (unix s).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cert {
    pub ca: String,
    pub ca_until: i64,
    pub server: String,
}

/// A pairing code: the address its QR code holds, the page's address, and how long it lasts; or
/// why there's none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PairCode {
    pub url: String,
    pub address: String,
    pub seconds_left: i64,
    pub error: Option<String>,
}

/// A phone asking to pair: its name, the number both show, where it asks from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asking {
    pub name: String,
    pub check: String,
    pub from: String,
}

/// A paired phone: its id, name, when it paired and was last seen (unix ms), and its right to
/// type.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub paired_at: i64,
    pub last_seen: i64,
    pub may_send: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::status::Tone;

    #[test]
    fn goes_to_the_window_and_back_as_it_was() {
        let state = State {
            dialogs: vec![Dialog {
                id: "s1".into(),
                text: vec!["Proceed?".into()],
                options: vec![(1, "Yes".into())],
                key: "k".into(),
            }],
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
            idle: Some(false),
            keyring_locked: true,
            update: Status::new(Tone::Info, "Version 0.5.0 is out"),
            mailbox: Mailbox {
                line: Status::new(Tone::Good, "✓ /m"),
                inboxes: vec![InboxRow { name: "shop".into(), unread: 2, session: true, ..InboxRow::default() }],
            },
            extensions: Extensions {
                line: Status::new(Tone::Plain, "/x"),
                dir: Some("/x".into()),
                files: vec![
                    ExtensionFile {
                        id: Some("a".into()),
                        label: "A".into(),
                        detail: "a · a.json".into(),
                        options: Vec::new(),
                    },
                    ExtensionFile { id: None, label: "b.json".into(), detail: "not JSON".into(), options: Vec::new() },
                ],
            },
            menu: Menu { notifications: Some(false), autostart: Some(true), hooks: None },
        };
        let json = serde_json::to_string(&state).unwrap();
        // Tones and forges by name.
        assert!(json.contains(r#""tone":"warn""#) && json.contains(r#""forge":"github""#), "{json}");
        assert_eq!(State::parse(&json), state);
        assert_eq!(state.forge.hosts[0].key(), (Forge::GitHub, "github.com".to_string(), true));
        // The tray doesn't run, or an older one sent less: what's missing is its default.
        assert_eq!(State::parse(""), State::default());
        assert_eq!(State::parse(r#"{"gpg":{"tone":"bad","text":"x"}}"#).gpg, Status::new(Tone::Bad, "x"));
        assert!(State::parse(r#"{"gpg":{"tone":"bad","text":"x"}}"#).dialogs.is_empty());
        assert_eq!(state.dialog_of("s1").map(|d| d.key.as_str()), Some("k"));
        assert_eq!(state.dialog_of("s2"), None);
    }

    #[test]
    fn the_web_companions_state_goes_to_the_window_and_back() {
        let web = Web {
            phase: Some(WebPhase::Listening),
            listening: vec!["192.168.1.20:47100".into()],
            cert: Some(Cert { ca: "AB:CD".into(), ..Cert::default() }),
            code: Some(PairCode { url: "https://x/#c".into(), seconds_left: 30, ..PairCode::default() }),
            asking: Some(Asking { name: "Pixel".into(), check: "482 913".into(), from: "192.168.1.30".into() }),
            devices: vec![Device { id: "d1".into(), name: "Pixel".into(), may_send: true, ..Device::default() }],
            pin: true,
            activity: vec![Row { headline: "Pixel sent".into(), detail: "now".into(), tone: Tone::Good }],
            ..Web::default()
        };
        let json = serde_json::to_string(&web).unwrap();
        assert!(json.contains(r#""phase":"listening""#), "{json}");
        assert_eq!(serde_json::from_str::<Web>(&json).unwrap(), web);
        // The demo's: nothing but the log; a newer tray's phase, and a device of a shape this
        // window doesn't know, cost only themselves.
        let demo: Web = serde_json::from_str(r#"{"activity":[]}"#).unwrap();
        assert_eq!(demo.phase, None);
        let newer: Web =
            serde_json::from_str(r#"{"phase":"sleeping","devices":[{"id":"d1","name":"P"},7],"later":1}"#).unwrap();
        assert_eq!(newer.phase, Some(WebPhase::Unknown));
        assert_eq!(newer.devices.len(), 1);
    }

    /// A tray of another version: what this window doesn't know costs only itself.
    #[test]
    fn keeps_what_it_understands_of_another_versions_state() {
        let newer = r#"{"later":1,"gpg":{"tone":"sparkling","text":"x","more":true},
            "dialogs":[{"id":"s1","asked":"new"},3],
            "forge":{"line":{"text":"on"},
                "tools":[{"name":"glab"},{"name":"gh","line":{"tone":"good","text":"ok"},"path":"/usr/bin/gh"},7],
                "hosts":[{"forge":"gitea","name":"git.example.com"},{"forge":"github","name":"github.com"}]}}"#;
        let state = State::parse(newer);
        // A tone it doesn't know is a plain line, not a lost state.
        assert_eq!(state.gpg, Status::new(Tone::Plain, "x"));
        assert_eq!(state.dialogs, [Dialog { id: "s1".into(), ..Dialog::default() }]);
        assert_eq!(state.forge.line, Status::new(Tone::Plain, "on"));
        let tools: Vec<&str> = state.forge.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(tools, ["glab", "gh"]);
        assert_eq!(state.forge.tools[1].line, Status::new(Tone::Good, "ok"));
        // A forge it doesn't know isn't shown; the others are.
        assert_eq!(state.forge.hosts.len(), 1);
        assert_eq!(state.forge.hosts[0].key(), (Forge::GitHub, "github.com".to_string(), false));
    }
}
