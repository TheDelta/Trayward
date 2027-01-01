//! The Welcome page as both apps have it: when it shows on its own, which agents it found, and
//! what it says about them. The page itself is each app's (`settings_window/welcome.rs` on
//! Windows, `windows/welcome.rs` on Linux).

use crate::i18n::{f, t};
use crate::status::{Status, Tone};

/// The settings' version: what the settings on this PC have been through. None, 0, is a first
/// start or a Trayward from before it was kept. Raise it for a step every user should go through
/// once more, also who updates (and say which step from which version, like [`SINCE`]).
pub const SETTINGS_VERSION: u32 = 2;

/// The version that brought what the Welcome page has now (1: the page; 2: the agents' switches
/// and Codex's hooks): who comes from below it, on the first start or from an older Trayward,
/// sees it once. Raise it to the new
/// [`SETTINGS_VERSION`] when the page has something new everyone should see.
pub const SINCE: u32 = 2;
// Above the settings' version, the Welcome page would show on every start.
const _: () = assert!(SINCE <= SETTINGS_VERSION, "SINCE is above SETTINGS_VERSION");

/// What a start does about the settings' version `seen`: show the Welcome page (it's
/// from before it), and raise the version to this one's (never lower it: a newer
/// Trayward ran here and knows more).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Welcome {
    pub show: bool,
    pub mark: bool,
}

pub fn welcome(seen: u32) -> Welcome {
    Welcome { show: seen < SINCE, mark: seen < SETTINGS_VERSION }
}

/// The command-line flag that opens the Welcome page on start whatever the version says
/// (also after `--demo`): for trying it.
pub const ARG: &str = "--welcome";

/// Whether `args` (the command line after the program) ask for the Welcome page.
pub fn asked(args: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
    args.into_iter().any(|a| a.as_ref() == ARG)
}

/// The agents whose folders are on this PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Agents {
    pub claude: bool,
    pub codex: bool,
    pub copilot: bool,
}

impl Agents {
    /// Looks for them. The folders may be on a slow drive: not for the UI thread.
    pub fn find() -> Agents {
        Agents {
            claude: crate::usage::config_dir().is_dir(),
            codex: crate::codex::home().is_some(),
            copilot: crate::copilot::home().is_some(),
        }
    }

    /// Their names, of those found.
    pub fn names(self) -> Vec<&'static str> {
        [(self.claude, "Claude Code"), (self.codex, "Codex"), (self.copilot, "Copilot")]
            .into_iter()
            .filter_map(|(found, name)| found.then_some(name))
            .collect()
    }
}

/// What the page says about the agents on this PC: being looked for (blue), found
/// (green), or none yet (blue: nothing wrong, it fills in once one is used).
pub fn agents_line(agents: Option<Agents>) -> Status {
    match agents.map(Agents::names) {
        None => Status::new(Tone::Busy, t("Looking for your agents…")),
        Some(names) if names.is_empty() => Status::new(
            Tone::Info,
            t("No agent found yet: Trayward fills in once you use Claude Code, Codex or Copilot's agent."),
        ),
        Some(names) => Status::new(Tone::Good, f("Found on this PC: {0}", &[&names.join(", ")])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once, on the first start and after an update from a Trayward without what it has now; not
    /// again, and not after a newer one ran.
    #[test]
    fn welcomes_once_from_an_older_version() {
        for before in [0, SINCE - 1] {
            assert_eq!(welcome(before), Welcome { show: true, mark: true });
        }
        assert_eq!(welcome(SETTINGS_VERSION), Welcome { show: false, mark: false });
        assert_eq!(welcome(SETTINGS_VERSION + 1), Welcome { show: false, mark: false });
        // Asked for on the command line, alone or after --demo.
        assert!(asked(["--welcome"]) && asked(["--demo", "--welcome"]));
        assert!(!asked(["--demo"]) && !asked(Vec::<String>::new()));
    }

    #[test]
    fn says_which_agents_it_found() {
        crate::i18n::set(crate::i18n::Choice::English);
        let all = Agents { claude: true, codex: true, copilot: true };
        assert_eq!(all.names(), ["Claude Code", "Codex", "Copilot"]);
        assert_eq!(agents_line(Some(all)), Status::new(Tone::Good, "Found on this PC: Claude Code, Codex, Copilot"));
        assert_eq!(agents_line(Some(Agents::default())).tone, Tone::Info);
        assert_eq!(agents_line(None).tone, Tone::Busy);
    }
}
