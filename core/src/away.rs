//! Away mode: while nobody has used the PC for a while, what needs the user goes to their
//! phone too, as a push (`push.rs`): a session that needs them always, one that's done or
//! whose prompt cache runs out when the settings say so. Snoozing stops it. These are the
//! decisions both apps take, and the pushes that wait until their session's transcript
//! has been read up to their event, so the reply they carry is the one that came with it.
//! How long the PC has been idle, the settings and sending are the app's.

use crate::sessions::Status;

/// What a push is about. In this order: the Windows app keeps each kind's priority by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    NeedsYou,
    Done,
    /// A waiting session's cache runs out.
    Cache,
}

/// The agent's last words that may go along with a push.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Words<'a> {
    /// None are known, or none belong to it.
    None,
    /// Those of the Claude Code session with this id: once its transcript is read past the change.
    Of(&'a str),
    /// Read with the change itself (Codex).
    Read(&'a str),
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::NeedsYou, Kind::Done, Kind::Cache];

    /// Its name in the settings, in English (the app translates it).
    pub fn label(self) -> &'static str {
        match self {
            Kind::NeedsYou => "Needs you",
            Kind::Done => "Done",
            Kind::Cache => "Cache runs out",
        }
    }

    /// A session's new state: it needs the user, or it's done.
    pub fn of(status: Status) -> Kind {
        if status == Status::NeedsInput { Kind::NeedsYou } else { Kind::Done }
    }

    /// Whether the push carries the last reply (when that's on): "needs you" and "done" do,
    /// the warning that a cache runs out doesn't.
    pub fn with_reply(self) -> bool {
        matches!(self, Kind::NeedsYou | Kind::Done)
    }

    /// Whether the last reply leaves the PC with this push: only when the user switched that on
    /// (`reply`) and lets the transcripts be read at all (`transcripts`), and never with a
    /// warning about a cache.
    pub fn sends_reply(self, reply: bool, transcripts: bool) -> bool {
        reply && transcripts && self.with_reply()
    }

    /// The push's text: the notification's headline, and at its end an emoji for the
    /// state, to tell them apart at a glance on the phone's lock screen.
    pub fn text(self, headline: &str) -> String {
        let emoji = match self {
            Kind::NeedsYou => "✋",
            Kind::Done => "✅",
            Kind::Cache => "⏳",
        };
        format!("{headline} {emoji}")
    }
}

/// The idle minutes both apps offer until the user counts as away.
pub const MINUTES: [u32; 4] = [5, 10, 15, 30];

/// Away mode's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub on: bool,
    /// After how many idle minutes the user counts as away.
    pub minutes: u32,
    /// Sessions that are done go too.
    pub done: bool,
    /// Caches that run out go too.
    pub cache: bool,
}

/// Whether a push of `kind` goes now: away mode is on and pushes it, notifications
/// aren't `snoozed`, and nobody has used the PC for the settings' minutes. An idle time
/// that can't be told (`None`) doesn't count as away.
pub fn wanted(s: &Settings, kind: Kind, snoozed: bool, idle_secs: Option<u64>) -> bool {
    allowed(s, kind, snoozed) && idle_secs.is_some_and(|i| i >= u64::from(s.minutes) * 60)
}

/// Whether pushes of `kind` may go at all now, by the settings and the snooze.
fn allowed(s: &Settings, kind: Kind, snoozed: bool) -> bool {
    let of_kind = match kind {
        Kind::NeedsYou => true,
        Kind::Done => s.done,
        Kind::Cache => s.cache,
    };
    s.on && of_kind && !snoozed
}

/// The priority each kind of push goes with, per service that takes one (ntfy, Gotify); none:
/// the service's default (nothing sent). In the order of [`Kind::ALL`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Priorities {
    pub ntfy: [Option<u8>; 3],
    pub gotify: [Option<u8>; 3],
}

impl Priorities {
    /// `service`'s priorities: none for one that takes no priority.
    fn of(&mut self, service: crate::push::Service) -> Option<&mut [Option<u8>; 3]> {
        match service {
            crate::push::Service::Ntfy => Some(&mut self.ntfy),
            crate::push::Service::Gotify => Some(&mut self.gotify),
            crate::push::Service::Discord | crate::push::Service::Slack | crate::push::Service::Webhook => None,
        }
    }

    /// The priority `kind` goes to `service` with: none for one it doesn't take.
    pub fn get(mut self, service: crate::push::Service, kind: Kind) -> Option<u8> {
        let p = self.of(service)?.get(kind as usize).copied().flatten()?;
        service.priorities().is_some_and(|r| r.contains(&p)).then_some(p)
    }

    /// Sets it; one the service doesn't take is its default.
    pub fn set(&mut self, service: crate::push::Service, kind: Kind, priority: Option<u8>) {
        let priority = priority.filter(|p| service.priorities().is_some_and(|r| r.contains(p)));
        if let Some(p) = self.of(service).and_then(|kept| kept.get_mut(kind as usize)) {
            *p = priority;
        }
    }
}

/// How long a push with a reply waits for its transcript to be read, at most (ms).
pub const WAIT_MS: i64 = 10_000;

/// A push that waits for its session's transcript to be read up to its event. Where it goes and
/// whether the reply goes along is looked up when it's sent: the settings can change meanwhile.
#[derive(Clone, Debug, PartialEq)]
pub struct Push {
    pub kind: Kind,
    /// The headline and the state's emoji.
    pub line: String,
    /// The session whose last reply goes along.
    pub session: String,
    /// A reading of the transcripts that started after this (unix ms) has read it.
    pub after_ms: i64,
}

/// The pushes waiting for their reply.
#[derive(Debug, Default)]
pub struct Waiting(Vec<Push>);

impl Waiting {
    pub fn add(&mut self, push: Push) {
        self.0.push(push);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Drops all but the newest `n`.
    pub fn keep_newest(&mut self, n: usize) {
        let over = self.0.len().saturating_sub(n);
        self.0.drain(..over);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Drops those about a change from before `ms`: too long ago to be worth a push.
    pub fn forget_before(&mut self, ms: i64) {
        self.0.retain(|p| p.after_ms >= ms);
    }

    /// The pushes to send now, taken out: those a reading that started at `read_ms` has
    /// read, and any that waited [`WAIT_MS`] already (they take the reply as it is by then). Those
    /// that the settings `s` or a snooze since rule out are dropped.
    pub fn due(&mut self, read_ms: Option<i64>, now_ms: i64, s: &Settings, snoozed: bool) -> Vec<Push> {
        let late = now_ms - WAIT_MS;
        let (due, waiting) = std::mem::take(&mut self.0)
            .into_iter()
            .filter(|p| allowed(s, p.kind, snoozed))
            .partition(|p| read_ms.is_some_and(|r| p.after_ms <= r) || p.after_ms <= late);
        self.0 = waiting;
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_ends_with_its_states_emoji() {
        assert_eq!(Kind::of(Status::NeedsInput).text("shop needs you"), "shop needs you ✋");
        assert_eq!(Kind::of(Status::Done).text("shop is done"), "shop is done ✅");
        assert_eq!(Kind::Cache.text("shop: cache expires in 4m"), "shop: cache expires in 4m ⏳");
        // Only a session that needs you or is done sends its last reply along.
        assert!(Kind::NeedsYou.with_reply() && Kind::Done.with_reply() && !Kind::Cache.with_reply());
        // The reply goes only with both switches on.
        for kind in Kind::ALL {
            assert_eq!(kind.sends_reply(true, true), kind != Kind::Cache);
            assert!(
                !kind.sends_reply(false, true) && !kind.sends_reply(true, false) && !kind.sends_reply(false, false)
            );
        }
    }

    #[test]
    fn pushes_only_while_away() {
        let s = Settings { on: true, minutes: 10, done: false, cache: true };
        let away = Some(600);
        assert!(wanted(&s, Kind::NeedsYou, false, away));
        assert!(wanted(&s, Kind::Cache, false, away));
        // Not what the settings push, snoozed, not away long enough, or not known.
        assert!(!wanted(&s, Kind::Done, false, away));
        assert!(!wanted(&s, Kind::NeedsYou, true, away));
        assert!(!wanted(&s, Kind::NeedsYou, false, Some(599)));
        assert!(!wanted(&s, Kind::NeedsYou, false, None));
        assert!(!wanted(&Settings { on: false, ..s }, Kind::NeedsYou, false, away));
    }

    #[test]
    fn old_pushes_are_forgotten() {
        let push = |after_ms| Push { kind: Kind::NeedsYou, line: String::new(), session: "a".into(), after_ms };
        let mut w = Waiting::default();
        w.add(push(1000));
        w.add(push(5000));
        w.forget_before(1000);
        assert_eq!(w.0.len(), 2);
        w.forget_before(1001);
        assert_eq!(w.0, [push(5000)]);
    }

    #[test]
    fn each_kind_has_its_priority_per_service() {
        use crate::push::Service;
        let mut p = Priorities::default();
        assert_eq!(p.get(Service::Ntfy, Kind::NeedsYou), None);
        p.set(Service::Ntfy, Kind::NeedsYou, Some(5));
        p.set(Service::Gotify, Kind::Cache, Some(8));
        assert_eq!((p.get(Service::Ntfy, Kind::NeedsYou), p.get(Service::Ntfy, Kind::Done)), (Some(5), None));
        assert_eq!(p.get(Service::Gotify, Kind::Cache), Some(8));
        // One the service doesn't take: its default; a service without priorities: none.
        p.set(Service::Ntfy, Kind::Done, Some(9));
        assert_eq!(p.get(Service::Ntfy, Kind::Done), None);
        p.set(Service::Discord, Kind::NeedsYou, Some(1));
        assert_eq!(p.get(Service::Discord, Kind::NeedsYou), None);
        // Saved as JSON, and read back with what's missing as its default.
        let back: Priorities = serde_json::from_str(r#"{"ntfy":[5,null,null]}"#).unwrap();
        assert_eq!(back.get(Service::Ntfy, Kind::NeedsYou), Some(5));
    }

    #[test]
    fn names_each_kind_and_priority() {
        use crate::push::Service;
        assert_eq!(Kind::ALL.map(Kind::label), ["Needs you", "Done", "Cache runs out"]);
        let ntfy: Vec<_> = (1..=5).map(|n| Service::Ntfy.priority_name(n)).collect();
        assert_eq!(ntfy, [Some("Min"), Some("Low"), Some("Normal"), Some("High"), Some("Urgent")]);
        // Gotify's are numbers.
        assert_eq!(Service::Gotify.priority_name(8), None);
        assert_eq!(Service::Ntfy.priority_title(), Some("ntfy priority"));
        assert_eq!(Service::Gotify.priority_title(), Some("Gotify priority"));
        assert_eq!(Service::Slack.priority_title(), None);
    }

    /// The names aren't `t("…")` literals (the apps translate them where they show them), so the
    /// scan of the code doesn't see them: each has its German.
    #[test]
    fn every_kind_and_priority_has_its_german() {
        use crate::push::Service;
        let services = [Service::Ntfy, Service::Gotify, Service::Discord, Service::Slack, Service::Webhook];
        let mut names: Vec<&str> = Kind::ALL.map(Kind::label).to_vec();
        names.extend(services.iter().filter_map(|s| s.priority_title()));
        names.extend(services.iter().flat_map(|s| (0..=10).filter_map(|n| s.priority_name(n))));
        crate::i18n::set(crate::i18n::Choice::German);
        let _ = crate::i18n::take_untranslated();
        for name in &names {
            crate::i18n::tr(name);
        }
        assert_eq!(crate::i18n::take_untranslated(), Vec::<String>::new());
        assert_eq!(names.len(), 3 + 2 + 5);
    }

    #[test]
    fn a_push_waits_for_its_reply_a_while_at_most() {
        let push = |session: &str, after_ms: i64| Push {
            kind: Kind::Done,
            line: format!("{session} is done ✅"),
            session: session.into(),
            after_ms,
        };
        let s = Settings { on: true, minutes: 10, done: true, cache: true };
        let mut waiting = Waiting::default();
        waiting.add(push("a", 1_000));
        waiting.add(push("b", 5_000));
        // A reading that started before b's event read only a's.
        assert_eq!(waiting.due(Some(2_000), 3_000, &s, false), [push("a", 1_000)]);
        assert!(waiting.due(None, 6_000, &s, false).is_empty());
        // No reading came: b goes after the wait, with the reply as it is.
        assert_eq!(waiting.due(None, 5_000 + WAIT_MS, &s, false), [push("b", 5_000)]);
        assert!(waiting.is_empty());
        // Switched off, this kind too, or snoozed while it waited: dropped, and not sent later.
        for (now, snoozed) in [(Settings { on: false, ..s }, false), (Settings { done: false, ..s }, false), (s, true)]
        {
            waiting.add(push("c", 1_000));
            assert!(waiting.due(None, 2_000, &now, snoozed).is_empty());
            assert!(waiting.is_empty());
        }
    }
}
