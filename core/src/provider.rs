//! The agents whose sessions and limits Trayward shows: one type for lists, statistics and the web
//! companion, and where each keeps a session.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Provider {
    Claude,
    Codex,
    Copilot,
}

impl Provider {
    /// By the session's id: Codex's and Copilot's have a prefix.
    pub fn of(id: &str) -> Provider {
        match id {
            _ if id.starts_with(crate::codex_stats::ID_PREFIX) => Provider::Codex,
            _ if id.starts_with(crate::copilot::ID_PREFIX) => Provider::Copilot,
            _ => Provider::Claude,
        }
    }

    /// By the file its session is in.
    pub(crate) fn of_file(path: &Path) -> Provider {
        match path.file_name() {
            Some(n) if n == "events.jsonl" => Provider::Copilot,
            _ if crate::codex_stats::is_file(path) => Provider::Codex,
            _ => Provider::Claude,
        }
    }

    /// As the web companion's page knows it.
    pub fn key(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Copilot => "copilot",
        }
    }

    /// The agent with this [`Provider::key`].
    pub fn of_key(key: &str) -> Option<Provider> {
        [Provider::Claude, Provider::Codex, Provider::Copilot].into_iter().find(|p| p.key() == key)
    }

    /// Its name (a product's: the same in every language).
    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Codex => "Codex",
            Provider::Copilot => "Copilot",
        }
    }

    /// Its name where there's little room, or in a sentence: "Claude's weekly limit".
    pub fn short_name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            _ => self.name(),
        }
    }

    /// What follows a session's project in lists of every agent's sessions.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Provider::Claude => "",
            Provider::Codex => " · Codex",
            Provider::Copilot => " · Copilot",
        }
    }

    /// Whether its sessions have a live view.
    pub fn has_live_view(self) -> bool {
        self != Provider::Copilot
    }

    /// The file of the session `id`, where its id alone says which: not Claude Code's, whose
    /// folders are searched.
    pub(crate) fn file_of(self, id: &str) -> Option<PathBuf> {
        match self {
            Provider::Claude => None,
            Provider::Codex => crate::codex_stats::file_of(id),
            Provider::Copilot => crate::copilot::events_of(id),
        }
    }

    /// The name of the session in `path`, where it isn't in that file but next to it.
    pub(crate) fn name_beside(self, path: &Path) -> Option<String> {
        match self {
            Provider::Claude => None,
            Provider::Codex => crate::codex_stats::name_of(path),
            Provider::Copilot => crate::copilot::name_of(path),
        }
    }
}
