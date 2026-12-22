//! Numbers, times and the lines the windows' rows say, in the user's language: kept apart from
//! the windows' widgets so they're tested.

use crate::i18n::{f, t};
use crate::state::{Web, WebPhase};
use trayward_core::i18n::{self, Lang};
use trayward_core::mailbox::InboxRow;
use trayward_core::os;
use trayward_core::status::{Status, Tone};

/// A count with its thousands grouped: `12,345` (German `12.345`).
pub fn count(n: u64) -> String {
    let sep = if i18n::lang() == Lang::De { '.' } else { ',' };
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// A length of time: `12m`, `3h 05m`, `2d 4h`.
pub fn duration(secs: i64) -> String {
    let m = secs.max(0) / 60;
    match (m / 1440, (m % 1440) / 60, m % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m:02}m"),
        (d, h, _) => f("{0}d {1}h", &[&d, &h]),
    }
}

/// How many of a list are shown at most (the rest: search for it).
pub const SHOWN: usize = 200;

/// What the note over a list says: how many there are, and how many of them show.
pub fn shown_note(found: usize, all: usize) -> String {
    match (found == all, found > SHOWN) {
        (true, false) => f("{0} in all", &[&count(all as u64)]),
        (true, true) => f("{0} in all; the first {1} shown, search for the rest", &[&count(all as u64), &SHOWN]),
        (false, false) => f("{0} of {1} found", &[&count(found as u64), &count(all as u64)]),
        (false, true) => {
            f("{0} of {1} found; the first {2} shown", &[&count(found as u64), &count(all as u64), &SHOWN])
        }
    }
}

/// When something was, short: the local day and time.
pub fn when(unix: i64) -> String {
    format!("{} {}", os::local_date(unix), os::local_time(unix, false))
}

/// A count of prompts: `1 prompt`, `12 prompts`.
pub fn prompts(n: u32) -> String {
    if n == 1 { t("1 prompt").to_string() } else { f("{0} prompts", &[&n]) }
}

/// A count of sessions: `1 session`, `3 sessions`.
pub fn sessions(n: u32) -> String {
    if n == 1 { f("{0} session", &[&n]) } else { f("{0} sessions", &[&n]) }
}

/// What a chart's bucket starting at `at` (`bucket` seconds long) is called: its time within a
/// day, else its day.
pub fn bucket_name(at: i64, bucket: i64) -> String {
    if bucket < 86_400 { os::local_time(at, false) } else { os::local_date(at) }
}

/// What the web companion's status row says: where it is (`web`, none while the tray doesn't
/// run), or that the demo doesn't listen; with the tones Windows gives it.
pub fn web_phase(web: Option<&Web>, demo: bool) -> Status {
    let Some(web) = web else { return Status::new(Tone::Warn, t("Trayward isn't running")) };
    match web.phase {
        Some(WebPhase::Listening) => match web.listening.first() {
            Some(at) => Status::new(Tone::Good, f("Listening on https://{0}", &[at])),
            None => Status::new(Tone::Good, t("Listening")),
        },
        Some(WebPhase::Starting) => Status::new(Tone::Busy, t("Starting…")),
        Some(WebPhase::NoNetwork) => Status::new(Tone::Warn, t("No private network: it listens once there is one")),
        Some(WebPhase::Failed) => Status::new(Tone::Bad, web.failure.as_deref().unwrap_or_default()),
        None if demo => Status::new(Tone::Plain, t("Not in the demo: it doesn't listen")),
        Some(WebPhase::Off | WebPhase::Unknown) | None => Status::new(Tone::Plain, t("Off")),
    }
}

/// How many phones are paired: `None yet`, `1 phone`, `3 phones`.
pub fn phones(n: usize) -> String {
    match n {
        0 => t("None yet").to_string(),
        1 => t("1 phone").to_string(),
        n => f("{0} phones", &[&n]),
    }
}

/// An inbox's line: `2 unread · 14h · 26 handled, the last 2h ago · a session works there`.
pub fn inbox_line(inbox: &InboxRow) -> String {
    let unread = match &inbox.waiting {
        Some(waited) => f("{0} unread · {1}", &[&inbox.unread, waited]),
        None => f("{0} unread", &[&inbox.unread]),
    };
    let done = match &inbox.last_done {
        Some(ago) => f("{0} handled, the last {1} ago", &[&inbox.done, ago]),
        None => f("{0} handled", &[&inbox.done]),
    };
    let mut parts = vec![unread, done];
    if inbox.session {
        parts.push(t("a session works there").to_string());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase(web: Option<&Web>, demo: bool) -> String {
        web_phase(web, demo).text
    }

    #[test]
    fn a_web_companion_that_needs_a_look_says_so_by_its_tone() {
        let at = |phase| web_phase(Some(&Web { phase: Some(phase), ..Web::default() }), false).tone;
        assert_eq!(at(WebPhase::Listening), Tone::Good);
        assert_eq!(at(WebPhase::Starting), Tone::Busy);
        assert_eq!(at(WebPhase::NoNetwork), Tone::Warn);
        assert_eq!(at(WebPhase::Failed), Tone::Bad);
        assert_eq!(at(WebPhase::Off), Tone::Plain);
        assert_eq!(web_phase(None, false).tone, Tone::Warn);
    }
    use trayward_core::i18n::Choice;

    #[test]
    fn says_how_much_of_a_list_shows() {
        i18n::set(Choice::English);
        assert_eq!(shown_note(12, 12), "12 in all");
        assert_eq!(shown_note(3, 12), "3 of 12 found");
        assert_eq!(shown_note(900, 900), "900 in all; the first 200 shown, search for the rest");
        assert_eq!(shown_note(300, 900), "300 of 900 found; the first 200 shown");
    }

    #[test]
    fn counts_prompts_and_sessions() {
        i18n::set(Choice::English);
        assert_eq!((prompts(1).as_str(), prompts(12).as_str()), ("1 prompt", "12 prompts"));
        assert_eq!((sessions(1).as_str(), sessions(3).as_str()), ("1 session", "3 sessions"));
        // A day's buckets by their time, longer ones by their day.
        assert_eq!(bucket_name(0, 3_600), os::local_time(0, false));
        assert_eq!(bucket_name(0, 86_400), os::local_date(0));
        assert_eq!(when(0), format!("{} {}", os::local_date(0), os::local_time(0, false)));
    }

    #[test]
    fn says_how_the_web_companion_stands() {
        i18n::set(Choice::English);
        let web = |phase, listening: &[&str], failure: Option<&str>| Web {
            phase,
            listening: listening.iter().map(ToString::to_string).collect(),
            failure: failure.map(str::to_string),
            ..Web::default()
        };
        let listening = web(Some(WebPhase::Listening), &["192.168.1.20:47832"], None);
        assert_eq!(phase(Some(&listening), false), "Listening on https://192.168.1.20:47832");
        assert_eq!(phase(Some(&web(Some(WebPhase::Listening), &[], None)), false), "Listening");
        assert_eq!(phase(Some(&web(Some(WebPhase::Off), &[], None)), false), "Off");
        assert_eq!(phase(Some(&web(Some(WebPhase::Unknown), &[], None)), false), "Off");
        assert_eq!(phase(Some(&web(Some(WebPhase::Starting), &[], None)), false), "Starting…");
        assert!(phase(Some(&web(Some(WebPhase::NoNetwork), &[], None)), false).starts_with("No private network"));
        let failed = web(Some(WebPhase::Failed), &[], Some("Port 1 is taken"));
        assert_eq!(phase(Some(&failed), false), "Port 1 is taken");
        assert_eq!(phase(Some(&web(None, &[], None)), true), "Not in the demo: it doesn't listen");
        assert_eq!(phase(Some(&web(None, &[], None)), false), "Off");
        assert_eq!(phase(None, false), "Trayward isn't running");
        assert_eq!((phones(0).as_str(), phones(1).as_str(), phones(3).as_str()), ("None yet", "1 phone", "3 phones"));
    }

    #[test]
    fn says_how_an_inbox_stands() {
        i18n::set(Choice::English);
        let mut inbox = InboxRow { name: "shop".into(), unread: 2, done: 26, ..InboxRow::default() };
        assert_eq!(inbox_line(&inbox), "2 unread · 26 handled");
        inbox.waiting = Some("14h".into());
        inbox.last_done = Some("2h".into());
        inbox.session = true;
        assert_eq!(inbox_line(&inbox), "2 unread · 14h · 26 handled, the last 2h ago · a session works there");
    }

    #[test]
    fn groups_thousands_as_the_language_does() {
        i18n::set(Choice::English);
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1000), "1,000");
        assert_eq!(count(1_234_567), "1,234,567");
        i18n::set(Choice::German);
        assert_eq!(count(12_345), "12.345");
        i18n::set(Choice::English);
    }

    #[test]
    fn says_how_long() {
        i18n::set(Choice::English);
        assert_eq!(duration(-5), "0m");
        assert_eq!(duration(59), "0m");
        assert_eq!(duration(12 * 60), "12m");
        assert_eq!(duration(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(duration(2 * 86_400 + 4 * 3600 + 59), "2d 4h");
        i18n::set(Choice::German);
        assert_eq!(duration(2 * 86_400 + 4 * 3600), "2T 4h");
        i18n::set(Choice::English);
    }
}
