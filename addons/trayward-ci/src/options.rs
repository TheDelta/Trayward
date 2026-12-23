//! The options a server's card in Trayward's settings has, and what the user picked there: Trayward
//! writes it to a file beside the extension's own (docs/extensions.md, "Options").

use crate::config::{Auth, Pipelines, Runners, Server};
use crate::find::Known;
use serde_json::{Value, json};
use std::path::Path;
use trayward_core::extensions;
use trayward_core::forge::{self, Forge};

/// The intervals to pick from, in seconds, and what they're called.
const INTERVALS: [(u64, &str); 5] = [
    (30, "Every 30 seconds"),
    (60, "Every minute"),
    (120, "Every 2 minutes"),
    (300, "Every 5 minutes"),
    (900, "Every 15 minutes"),
];

/// What's asked of a server, and how: its settings with the user's picks.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// Whether its card is switched on: if not, nothing is asked.
    pub on: bool,
    pub server: Server,
    pub auth: Auth,
    /// Seconds between two updates.
    pub every: u64,
}

/// How often it updates, and whether that was given on the command line: then it can't be picked.
#[derive(Clone, Copy, Debug)]
pub struct Interval {
    pub secs: u64,
    pub fixed: bool,
}

/// The options for the extension's file.
pub fn offered(known: &Known, every: Interval) -> Value {
    let choice = |id: &str, label: &str, about: &str, default: &str, choices: &[(&str, &str)]| {
        let choices: Vec<Value> = choices.iter().map(|(v, l)| json!({ "value": v, "label": l })).collect();
        json!({
            "id": id,
            "label": label,
            "description": about,
            "type": "choice",
            "choices": choices,
            "default": default,
        })
    };
    let mut out = Vec::new();
    let server = &known.server;
    let forge = server.forge;
    if known.logins.len() > 1 {
        let own = format!("{}'s own", forge::program(forge));
        let logins =
            [(Auth::Trayward.name(forge), "The token given to Trayward"), (Auth::Tool.name(forge), own.as_str())];
        let about = "Runners show only to a login that may read them";
        out.push(choice("login", "Login", about, known.login().name(forge), &logins));
    }
    let (runners, about) = match forge {
        Forge::GitLab => (
            vec![("auto", "What the login may see"), ("all", "All"), ("mine", "Only yours"), ("none", "None")],
            "\"All\" needs an administrator's login",
        ),
        Forge::GitHub => (
            vec![("auto", "What the login may see"), ("none", "None")],
            "Self-hosted ones of repositories and organizations you administer",
        ),
    };
    out.push(choice("runners", "Runners", about, server.runners.name(), &runners));
    let (title, mut pipelines, listed, about) = match forge {
        Forge::GitLab => (
            "Pipelines",
            vec![
                ("auto", "What the login may see"),
                ("all", "Every project's"),
                ("member", "Only those of your projects"),
                ("none", "None"),
            ],
            "Those of the settings file's projects",
            "Which projects' pipelines are counted",
        ),
        Forge::GitHub => (
            "Workflow runs",
            vec![("auto", "All your repositories'"), ("mine", "Only those you own"), ("none", "None")],
            "Those of the settings file's repositories",
            "Counted for repositories pushed to in the last week",
        ),
    };
    if let Pipelines::Projects(_) = server.pipelines {
        pipelines.insert(0, ("listed", listed));
    }
    out.push(choice("pipelines", title, about, server.pipelines.name(), &pipelines));
    if !every.fixed {
        let mut list: Vec<(u64, String)> = INTERVALS.iter().map(|(s, l)| (*s, (*l).to_string())).collect();
        if !list.iter().any(|(s, _)| *s == every.secs) {
            list.push((every.secs, format!("Every {} seconds", every.secs)));
            list.sort_unstable();
        }
        let list: Vec<(String, String)> = list.into_iter().map(|(s, l)| (s.to_string(), l)).collect();
        let list: Vec<(&str, &str)> = list.iter().map(|(s, l)| (s.as_str(), l.as_str())).collect();
        let about = "How often the server is asked";
        out.push(choice("every", "Update", about, &every.secs.to_string(), &list));
    }
    out.into()
}

/// Whether the picks in `text` have the server switched on; without any it is.
pub fn on(text: &str) -> bool {
    serde_json::from_str::<Value>(text).ok().and_then(|v| v["on"].as_bool()).unwrap_or(true)
}

/// The server as the picks in `text` want it. Without any (Trayward isn't running, or is older than
/// its options) it's switched on, and as its settings say; so is a pick that isn't offered.
pub fn plan(known: &Known, every: Interval, text: &str) -> Plan {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let pick = |id: &str| v["options"][id].as_str();
    let mut server = known.server.clone();
    let forge = server.forge;
    if let Some(runners) = pick("runners").and_then(|p| Runners::named(p, forge)) {
        server.runners = runners;
    }
    // "listed" is as the settings file has it.
    if let Some(pipelines) = pick("pipelines").and_then(|p| Pipelines::named(p, forge)) {
        server.pipelines = pipelines;
    }
    let login = pick("login").and_then(|p| Auth::named(p, forge)).filter(|a| known.logins.contains(a));
    let secs = pick("every").and_then(|s| crate::config::every(s.parse().ok()).ok()).filter(|_| !every.fixed);
    Plan { on: on(text), server, auth: login.unwrap_or_else(|| known.login()), every: secs.unwrap_or(every.secs) }
}

/// What Trayward wrote for the extension `id`: empty when there's no such file, none when it can't
/// be read just now (it says whether the server may be asked at all, so that's no "nothing picked").
pub fn picked(dir: &Path, id: &str) -> Option<String> {
    let path = extensions::options::path(dir, id);
    match std::fs::metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(String::new()),
        Ok(m) if m.is_file() && m.len() <= extensions::MAX_BYTES => {}
        _ => return None,
    }
    std::fs::read_to_string(&path).ok().filter(|t| serde_json::from_str::<Value>(t).is_ok_and(|v| v.is_object()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use extensions::options::{Kind, Pick};

    const EACH_MINUTE: Interval = Interval { secs: 60, fixed: false };

    fn known(logins: &[Auth]) -> Known {
        known_of(Forge::GitLab, logins)
    }

    fn known_of(forge: Forge, logins: &[Auth]) -> Known {
        Known { server: Server::new(forge, "git.example.com"), logins: logins.to_vec() }
    }

    /// The options as Trayward reads them.
    fn read(known: &Known, every: Interval) -> Vec<extensions::options::Setting> {
        let file = json!({ "version": 1, "id": "a", "label": "A", "options": offered(known, every) });
        extensions::parse(&file.to_string(), 0).unwrap().options
    }

    fn ids(list: &[extensions::options::Setting]) -> Vec<&str> {
        list.iter().map(|o| o.id.as_str()).collect()
    }

    #[test]
    fn offers_what_can_be_picked() {
        let both = known(&[Auth::Trayward, Auth::Tool]);
        let list = read(&both, EACH_MINUTE);
        assert_eq!(ids(&list), ["login", "runners", "pipelines", "every"]);
        let value = |i: usize| match &list[i].kind {
            Kind::Choice { value, .. } => value.clone(),
            Kind::Switch(_) => String::new(),
        };
        assert_eq!([value(0), value(1), value(2), value(3)], ["trayward", "auto", "auto", "60"]);
        // One login: nothing to pick. An interval from the command line: not here.
        assert_eq!(ids(&read(&known(&[Auth::Tool]), Interval { secs: 45, fixed: true })), ["runners", "pipelines"]);
        // One of the settings file's own shows among the others, in its place.
        let list = read(&known(&[Auth::Tool]), Interval { secs: 90, fixed: false });
        let Kind::Choice { choices, value } = &list[2].kind else { unreachable!() };
        assert_eq!((value.as_str(), choices[2].label.as_str(), choices.len()), ("90", "Every 90 seconds", 6));
        let github = known_of(Forge::GitHub, &[Auth::Trayward, Auth::Tool]);
        assert_eq!(read(&github, EACH_MINUTE)[2].label, "Workflow runs");
        // No label is cut.
        for option in read(&both, EACH_MINUTE).into_iter().chain(read(&github, EACH_MINUTE)) {
            let Kind::Choice { choices, .. } = option.kind else { unreachable!() };
            assert!(choices.iter().all(|c| !c.label.ends_with('…')) && !option.description.ends_with('…'));
        }
    }

    /// What Trayward writes for each value offered is understood here.
    #[test]
    fn every_pick_counts() {
        for forge in [Forge::GitLab, Forge::GitHub] {
            let mut known = known_of(forge, &[Auth::Trayward, Auth::Tool]);
            known.server.pipelines = Pipelines::Projects(vec!["g/web".into()]);
            for mut option in read(&known, EACH_MINUTE) {
                let Kind::Choice { choices, .. } = option.kind.clone() else { unreachable!() };
                for c in choices {
                    assert!(option.pick(&Pick::Value(c.value.clone())));
                    let text = json!({ "on": true, "options": { option.id.as_str(): c.value } }).to_string();
                    let p = plan(&known, EACH_MINUTE, &text);
                    let now = match option.id.as_str() {
                        "login" => p.auth.name(forge).to_string(),
                        "runners" => p.server.runners.name().into(),
                        "pipelines" => p.server.pipelines.name().into(),
                        _ => p.every.to_string(),
                    };
                    assert_eq!(now, c.value, "{forge:?} {}", option.id);
                }
            }
        }
    }

    #[test]
    fn without_picks_its_as_the_settings_say() {
        let one = known(&[Auth::Tool]);
        let usual = Plan { on: true, server: one.server.clone(), auth: Auth::Tool, every: 60 };
        for text in ["", "{", "5", r#"{"options":{"login":"trayward","runners":"some","every":"5","pipelines":3}}"#] {
            assert_eq!(plan(&one, EACH_MINUTE, text), usual, "{text}");
        }
        assert!(!plan(&one, EACH_MINUTE, r#"{"on":false}"#).on);
        let fixed = Interval { secs: 45, fixed: true };
        assert_eq!(plan(&one, fixed, r#"{"options":{"every":"300"}}"#).every, 45);
        assert_eq!(picked(&std::env::temp_dir(), "trayward-no-such-extension").as_deref(), Some(""));
    }
}
