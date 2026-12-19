//! The settings' status lines that both apps show: how GnuPG, `glab` and `gh` stand, and a
//! host's login. A status has a tone (its colour) and a text. Some texts come translated
//! (those with values in them); whole ones are given in English, and the window that shows
//! them translates them (`i18n::tr`).

use crate::i18n::{f, t};

/// How a status line stands: its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    /// Under way: connecting, sending, checking (blue).
    Busy,
    /// Worth knowing, nothing wrong: what a choice leaves out (blue, like Busy).
    Info,
    /// Works (green).
    Good,
    /// Needs a look (yellow).
    Warn,
    /// Failed (red).
    Bad,
    /// Nothing to say about it (grey, like any description). Also a tone this version doesn't
    /// know (from a newer tray), which is why it's the last: the line still shows.
    #[default]
    #[serde(other)]
    Plain,
}

/// A status line in a card's description, in its tone's colour (as JSON too: the Linux tray
/// sends its settings window the lines it shows).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Status {
    pub tone: Tone,
    pub text: String,
}

impl Status {
    pub fn new(tone: Tone, text: impl Into<String>) -> Status {
        Status { tone, text: text.into() }
    }

    pub fn bad(text: impl Into<String>) -> Status {
        Status::new(Tone::Bad, text)
    }
}

/// What a status line says while Trayward's secrets are in a locked keyring (Linux): they're read
/// once it's unlocked, and Trayward doesn't ask for its password on its own.
pub fn keyring_locked() -> &'static str {
    t("Your keyring is locked: what Trayward keeps there is used once it's unlocked")
}

/// How `glab` and `gh` stand, for the card of merge and pull requests. Switched off,
/// neither is run: only whether each is found. Switched on: for each, the hosts
/// it's logged in to (the ones the sessions' projects are on, and github.com), or
/// what's missing. Yellow when a tool that's needed isn't there or isn't logged in.
pub fn forge_status(on: bool, tools: &crate::forge::Tools) -> Status {
    if on && !tools.asked {
        return Status::new(Tone::Busy, t("Checking glab and gh…"));
    }
    // What to say of a tool, whether something is wrong with it, whether a login works.
    let of = |name: &str, tool: &crate::forge::Tool| {
        let hosts = |ok: bool| {
            let hosts: Vec<&str> = tool.hosts.iter().filter(|h| h.ok == ok).map(|h| h.name.as_str()).collect();
            hosts.join(", ")
        };
        let (logged_in, not) = (hosts(true), hosts(false));
        if !tool.found {
            (f("{0} not found", &[&name]), !not.is_empty(), false)
        } else if !not.is_empty() {
            (f("{0}: not logged in to {1}", &[&name, &not]), true, false)
        } else if !logged_in.is_empty() {
            (f("✓ {0}: {1}", &[&name, &logged_in]), false, true)
        } else {
            (f("{0} found", &[&name]), false, false)
        }
    };
    let (glab, gh) = (of("glab", &tools.glab), of("gh", &tools.gh));
    let text = format!("{} · {}", glab.0, gh.0);
    if on && tools.locked {
        return Status::new(Tone::Warn, format!("{text} · {}", keyring_locked()));
    }
    match (on, glab.1 || gh.1, glab.2 || gh.2) {
        (false, _, _) => Status::new(Tone::Plain, format!("{} · {text}", t("GitLab and GitHub"))),
        (true, true, _) => Status::new(Tone::Warn, text),
        (true, false, true) => Status::new(Tone::Good, text),
        (true, false, false) => Status::new(Tone::Plain, text),
    }
}

/// How the GPG key timer's setup stands, for its card. Switched off, nothing is
/// run: whether GnuPG (and git) are installed. Switched on: what's missing in
/// yellow (git, its signing with GPG, GnuPG, the key, an answer from gpg-agent), or
/// in green that it watches the key, and whether the key is unlocked.
pub fn gpg_status(on: bool, check: Option<crate::gpg::Check>) -> Status {
    use crate::gpg::{Check, Missing};
    let about = || t("How long your key stays unlocked");
    match (on, check) {
        (false, Some(Check::Found { git, gpg })) => {
            let mut parts = vec![about(), if gpg { t("GnuPG found") } else { t("GnuPG not found") }];
            if !git {
                parts.push(t("git not found"));
            }
            Status::new(Tone::Plain, parts.join(" · "))
        }
        (false, _) => Status::new(Tone::Plain, about()),
        (true, None | Some(Check::Found { .. })) => Status::new(Tone::Busy, t("Checking git and GnuPG…")),
        (true, Some(Check::Missing(why))) => Status::new(
            Tone::Warn,
            match why {
                Missing::Git => t("git not found"),
                Missing::NotSigning => t("git doesn't sign commits (commit.gpgsign is off)"),
                Missing::OtherFormat => t("git signs with SSH or X.509, not GnuPG (gpg.format)"),
                Missing::GnuPg => t("GnuPG not found"),
                Missing::Key => t("GnuPG has no key that git signs with"),
                Missing::Agent => t("gpg-agent didn't answer about the key"),
            },
        ),
        (true, Some(Check::Ready { running, cached })) => Status::new(
            Tone::Good,
            match (running, cached) {
                (false, _) => t("✓ git signs with GnuPG · gpg-agent not running"),
                (true, true) => t("✓ git signs with GnuPG · key unlocked"),
                (true, false) => t("✓ git signs with GnuPG · key locked"),
            },
        ),
    }
}

/// The hosts the page of GitLab and GitHub lists: those the tools were asked
/// about, and github.com (for a token before gh is there). At most `at_most` (as many as
/// fit on the app's page): first the ones with Trayward's token (it must stay removable),
/// then github.com, then the others; shown in their order.
pub fn host_rows(tools: &crate::forge::Tools, at_most: usize) -> Vec<(crate::forge::Forge, crate::forge::Host)> {
    use crate::forge::{Forge, Host};
    let mut rows: Vec<(Forge, Host)> = tools.glab.hosts.iter().map(|h| (Forge::GitLab, h.clone())).collect();
    rows.extend(tools.gh.hosts.iter().map(|h| (Forge::GitHub, h.clone())));
    let github = |f: &Forge, h: &Host| *f == Forge::GitHub && h.name.eq_ignore_ascii_case("github.com");
    if !rows.iter().any(|(f, h)| github(f, h)) {
        rows.push((Forge::GitHub, Host { name: "github.com".into(), ..Default::default() }));
    }
    // Which rows stay: by rank, then shown in their order.
    let rank = |(f, h): &(Forge, Host)| {
        if h.token {
            0
        } else if github(f, h) {
            1
        } else {
            2
        }
    };
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|&i| rows.get(i).map_or(3, rank));
    order.truncate(at_most);
    order.sort_unstable();
    order.iter().filter_map(|&i| rows.get(i).cloned()).collect()
}

/// What a host's card says: which login its tool uses there and whether it works,
/// and when Trayward's token runs out (in yellow from 14 days before). Translated:
/// the card shows the host's name as it is, and this as given.
pub fn host_status(
    forge: crate::forge::Forge,
    host: &crate::forge::Host,
    tools: &crate::forge::Tools,
    now: i64,
) -> Status {
    let name = crate::forge::program(forge);
    let found = match forge {
        crate::forge::Forge::GitLab => tools.glab.found,
        crate::forge::Forge::GitHub => tools.gh.found,
    };
    if !found {
        return Status::new(Tone::Warn, f("{0} not found", &[&name]));
    }
    if !tools.asked {
        return Status::new(Tone::Busy, t("Checking…"));
    }
    match (host.token, host.ok, host.expires) {
        (true, true, Some(at)) if at - now < 14 * 86_400 => {
            Status::new(Tone::Warn, f("Trayward's token expires {0}: paste a new one", &[&day_with_year(at)]))
        }
        (true, true, Some(at)) => Status::new(Tone::Good, f("✓ Trayward's token, until {0}", &[&day_with_year(at)])),
        (true, true, None) => Status::new(Tone::Good, t("✓ Trayward's token")),
        (true, false, _) => {
            Status::new(Tone::Warn, t("Trayward's token doesn't work: expired, or a permission is missing"))
        }
        (false, true, _) => Status::new(Tone::Good, f("✓ {0}'s own login", &[&name])),
        (false, false, _) => Status::new(Tone::Warn, t("Not logged in: paste a token")),
    }
}

/// A day with its year, `9 Jun 2027`: a token runs for up to a year.
fn day_with_year(at: i64) -> String {
    let year = crate::timefmt::rfc3339(at).get(..4).unwrap_or_default().to_string();
    format!("{} {year}", crate::os::local_date(at))
}

/// How to install a forge's tool: with winget on Windows, from the system's packages elsewhere.
fn install_hint(forge: crate::forge::Forge, windows: bool) -> String {
    let (id, name) = match forge {
        crate::forge::Forge::GitLab => ("GLab.GLab", "glab"),
        crate::forge::Forge::GitHub => ("GitHub.cli", "gh"),
    };
    if windows {
        f("Not found: winget install --id {0}", &[&id])
    } else {
        f("Not found: install {0} from your system's packages", &[&name])
    }
}

/// What a tool's card says: its version and where it is, or how to install it
/// (in yellow when a host needs it).
pub fn tool_status(forge: crate::forge::Forge, tool: &crate::forge::Tool) -> Status {
    if !tool.found {
        let tone = if tool.hosts.is_empty() { Tone::Plain } else { Tone::Warn };
        return Status::new(tone, install_hint(forge, crate::os::system::WINGET));
    }
    let parts: Vec<&str> = [tool.version.as_deref(), tool.path.as_deref()].into_iter().flatten().collect();
    Status::new(Tone::Good, format!("✓ {}", parts.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};

    #[test]
    fn says_how_git_and_gpg_stand() {
        use crate::gpg::{Check, Missing};
        i18n::set(Choice::English);
        let s = |on, check| {
            let s = gpg_status(on, check);
            (s.tone, s.text)
        };
        // Switched off, nothing is run: only whether they're there.
        let found = Some(Check::Found { git: true, gpg: true });
        assert_eq!(s(false, found), (Tone::Plain, "How long your key stays unlocked · GnuPG found".into()));
        let none = Some(Check::Found { git: false, gpg: false });
        let text = "How long your key stays unlocked · GnuPG not found · git not found";
        assert_eq!(s(false, none), (Tone::Plain, text.into()));
        assert_eq!(s(false, None).1, "How long your key stays unlocked");
        // Just switched on: what was found while off says nothing about the key yet.
        assert_eq!(s(true, found).0, Tone::Busy);
        assert_eq!(s(true, None).0, Tone::Busy);
        // What's missing is said in yellow, a key that's watched in green.
        let missing = s(true, Some(Check::Missing(Missing::NotSigning)));
        assert_eq!(missing, (Tone::Warn, "git doesn't sign commits (commit.gpgsign is off)".into()));
        let ready = s(true, Some(Check::Ready { running: true, cached: false }));
        assert_eq!(ready, (Tone::Good, "✓ git signs with GnuPG · key locked".into()));
    }

    #[test]
    fn says_which_login_a_host_uses() {
        use crate::forge::{Forge, Host, Tool, Tools};
        i18n::set(Choice::English);
        let now = 1_800_000_000;
        let tools =
            Tools { glab: Tool { found: true, ..Default::default() }, gh: Tool::default(), asked: true, locked: false };
        let host = |token, ok, expires| Host { name: "gitlab.example.com".into(), ok, token, expires };
        let say = |h: &Host| {
            let s = host_status(Forge::GitLab, h, &tools, now);
            (s.tone, s.text)
        };
        assert_eq!(say(&host(false, true, None)), (Tone::Good, "✓ glab's own login".into()));
        assert_eq!(say(&host(false, false, None)), (Tone::Warn, "Not logged in: paste a token".into()));
        assert_eq!(say(&host(true, true, None)), (Tone::Good, "✓ Trayward's token".into()));
        assert_eq!(say(&host(true, false, None)).0, Tone::Warn);
        // In yellow from 14 days before it runs out.
        assert_eq!(say(&host(true, true, Some(now + 100 * 86_400))).0, Tone::Good);
        assert_eq!(say(&host(true, true, Some(now + 13 * 86_400))).0, Tone::Warn);
        // gh isn't there: its hosts say so.
        let github = Host { name: "github.com".into(), ..Default::default() };
        assert_eq!(host_status(Forge::GitHub, &github, &tools, now).text, "gh not found");
        // github.com is always listed, for a token before gh is there; at most a page full.
        let rows = host_rows(&tools, 3);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].0, rows[0].1.name.as_str()), (Forge::GitHub, "github.com"));
        let many =
            Tool { found: true, hosts: (0..9).map(|i| host(false, true, Some(i))).collect(), ..Default::default() };
        let rows = host_rows(&Tools { glab: many, ..tools.clone() }, 3);
        assert_eq!(rows.len(), 3);
        // github.com and hosts with Trayward's token are never left out.
        assert_eq!((rows[2].0, rows[2].1.name.as_str()), (Forge::GitHub, "github.com"));
        let mut kept =
            Tool { found: true, hosts: (0..9).map(|i| host(false, true, Some(i))).collect(), ..Default::default() };
        kept.hosts[7] = Host { name: "kept.example.com".into(), ..host(true, true, None) };
        let rows = host_rows(&Tools { glab: kept, ..tools.clone() }, 3);
        let names: Vec<&str> = rows.iter().map(|(_, h)| h.name.as_str()).collect();
        assert_eq!(names.len(), 3);
        assert!(names.contains(&"kept.example.com") && names.contains(&"github.com"), "{names:?}");
        // Never more than fit, tokens first: four hosts with a token show three.
        let tokens =
            Tool { found: true, hosts: (0..4).map(|i| host(true, true, Some(i))).collect(), ..Default::default() };
        let rows = host_rows(&Tools { glab: tokens, ..tools.clone() }, 3);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|(_, h)| h.token));
        // Where the page scrolls (Linux): every host.
        let many =
            Tool { found: true, hosts: (0..9).map(|i| host(false, true, Some(i))).collect(), ..Default::default() };
        assert_eq!(host_rows(&Tools { glab: many, ..tools.clone() }, usize::MAX).len(), 10);
        // A tool's card: how to install it, in yellow only when a host needs it.
        assert_eq!(install_hint(Forge::GitHub, true), "Not found: winget install --id GitHub.cli");
        assert_eq!(install_hint(Forge::GitHub, false), "Not found: install gh from your system's packages");
        assert_eq!(tool_status(Forge::GitHub, &Tool::default()).tone, Tone::Plain);
        let found = Tool {
            found: true,
            version: Some("glab 1.52.0".into()),
            path: Some(r"C:\glab.exe".into()),
            ..Default::default()
        };
        assert_eq!(tool_status(Forge::GitLab, &found).text, r"✓ glab 1.52.0 · C:\glab.exe");
    }

    #[test]
    fn says_how_glab_and_gh_stand() {
        use crate::forge::{Tool, Tools};
        let tool = |found: bool, hosts: &[(&str, bool)]| Tool {
            found,
            hosts: hosts
                .iter()
                .map(|(h, ok)| crate::forge::Host { name: h.to_string(), ok: *ok, ..Default::default() })
                .collect(),
            ..Default::default()
        };
        // Switched off, neither is run: only whether they're there.
        let off = Tools { glab: tool(true, &[]), gh: tool(false, &[]), asked: false, locked: false };
        let s = forge_status(false, &off);
        assert_eq!((s.tone, s.text.as_str()), (Tone::Plain, "GitLab and GitHub · glab found · gh not found"));
        // Just switched on: not asked yet.
        assert_eq!(forge_status(true, &off).tone, Tone::Busy);
        // Both logged in where the sessions' projects are.
        let fine = Tools {
            glab: tool(true, &[("gitlab.example.com", true)]),
            gh: tool(true, &[("github.com", true)]),
            asked: true,
            locked: false,
        };
        let s = forge_status(true, &fine);
        assert_eq!((s.tone, s.text.as_str()), (Tone::Good, "✓ glab: gitlab.example.com · ✓ gh: github.com"));
        // A tool nobody needs may be missing; one that is needed, or has no login, is said in yellow.
        let unused = Tools { gh: tool(false, &[]), ..fine.clone() };
        assert_eq!(forge_status(true, &unused).tone, Tone::Good);
        let needed = Tools { gh: tool(false, &[("github.com", false)]), ..fine.clone() };
        let s = forge_status(true, &needed);
        assert_eq!((s.tone, s.text.as_str()), (Tone::Warn, "✓ glab: gitlab.example.com · gh not found"));
        let missing = Tools { glab: tool(true, &[("a.example", true), ("b.example", false)]), ..fine.clone() };
        let s = forge_status(true, &missing);
        assert_eq!((s.tone, s.text.as_str()), (Tone::Warn, "glab: not logged in to b.example · ✓ gh: github.com"));
        // Trayward's tokens in a locked keyring: said, in yellow, while switched on.
        let locked = Tools { locked: true, ..fine };
        let s = forge_status(true, &locked);
        assert_eq!(s.tone, Tone::Warn);
        assert!(s.text.ends_with(keyring_locked()), "{}", s.text);
        assert_eq!(forge_status(false, &locked).tone, Tone::Plain);
    }

    #[test]
    fn says_how_git_and_gpg_stand_in_every_case() {
        use crate::gpg::{Check, Missing};
        i18n::set(Choice::English);
        let found = Some(Check::Found { git: true, gpg: false });
        assert_eq!(gpg_status(false, found).text, "How long your key stays unlocked · GnuPG not found");
        let ready = |running, cached| gpg_status(true, Some(Check::Ready { running, cached }));
        assert_eq!(ready(false, true).text, "✓ git signs with GnuPG · gpg-agent not running");
        assert_eq!(ready(true, true).text, "✓ git signs with GnuPG · key unlocked");
        for why in
            [Missing::Git, Missing::NotSigning, Missing::OtherFormat, Missing::GnuPg, Missing::Key, Missing::Agent]
        {
            let s = gpg_status(true, Some(Check::Missing(why)));
            assert_eq!(s.tone, Tone::Warn, "{why:?}");
            assert!(!s.text.is_empty());
        }
        // The two tools found, without a host to log in to: nothing to say but that.
        let found = crate::forge::Tool { found: true, ..Default::default() };
        let tools = crate::forge::Tools { glab: found.clone(), gh: found, asked: true, locked: false };
        let s = forge_status(true, &tools);
        assert_eq!((s.tone, s.text.as_str()), (Tone::Plain, "glab found · gh found"));
        // Not asked yet: a host says so.
        let host = crate::forge::Host { name: "gitlab.example.com".into(), ..Default::default() };
        let waiting = crate::forge::Tools { asked: false, ..tools };
        let s = host_status(crate::forge::Forge::GitLab, &host, &waiting, 0);
        assert_eq!((s.tone, s.text.as_str()), (Tone::Busy, "Checking…"));
        // A tool a host needs but that isn't there: in yellow.
        let needed = crate::forge::Tool { hosts: vec![host], ..Default::default() };
        let s = tool_status(crate::forge::Forge::GitLab, &needed);
        assert_eq!(
            (s.tone, s.text),
            (Tone::Warn, install_hint(crate::forge::Forge::GitLab, crate::os::system::WINGET))
        );
        // A day with its year.
        assert!(day_with_year(1_800_000_000).ends_with(" 2027"), "{}", day_with_year(1_800_000_000));
    }
}
