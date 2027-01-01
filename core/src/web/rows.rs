//! The page's limits and sessions ([`super::data`]), made from what the app has read, by the rules
//! its own list goes by: the same on every system. (On Windows a session's row comes from the
//! flyout's, which goes by them too.)

use super::data::{LimitRow, Limits, Session};
use crate::i18n::{f, t};
use crate::provider::Provider;
use crate::usage::{Limit, Usage};
use crate::{codex, copilot, sessions};

fn row(label: &str, l: Option<Limit>, now: i64) -> LimitRow {
    LimitRow {
        label: label.to_string(),
        used: l.map(|l| l.used_at(now)),
        resets_at: l.and_then(|l| l.resets_at),
        ..LimitRow::default()
    }
}

/// Fable's share of the weekly limit, as the line under it says it.
fn share_note(share: f64) -> String {
    let share = format!("{share:.1}");
    f("Up to {0}% of your weekly limit", &[&share.strip_suffix(".0").unwrap_or(&share)])
}

/// The line under Fable's limit: how much of it is left where the week ends first, else its share.
pub fn fable_note(u: &Usage, now: i64) -> Option<String> {
    match u.fable_left(now) {
        Some(left) => Some(f("Only {0}% left: the weekly limit ends first", &[&format!("{left:.0}")])),
        None => u.fable?.share.map(share_note),
    }
}

/// Claude Code's limits: the weekly one, Fable's under it with its share, and the 5-hour one
/// (`simulated`, or left out on plans without one once the usage was `read`).
pub fn claude_limits(u: &Usage, simulated: bool, read: bool, plan: Option<String>, now: i64) -> Limits {
    let mut rows = vec![row(t("Weekly"), u.weekly, now)];
    if let Some(fable) = u.fable {
        rows.push(LimitRow { note: fable_note(u, now), ..row(t("Fable"), Some(fable.limit), now) });
    }
    if u.five_hour.is_some() || !read {
        let label = if simulated { t("5-hour (simulated)") } else { t("5-hour") };
        rows.push(LimitRow { simulated, ..row(label, u.five_hour, now) });
    }
    Limits { provider: Provider::Claude, plan, at: None, rows }
}

/// Codex's limits (`plan`: "Plus"), with the 5-hour one as shown (`simulated` or its own).
pub fn codex_limits(plan: Option<&str>, l: &codex::Limits, simulated: bool, now: i64) -> Limits {
    let five = if simulated { t("5-hour (simulated)") } else { t("5-hour") };
    Limits {
        provider: Provider::Codex,
        plan: plan.map(|p| format!("ChatGPT {p}")),
        at: Some(l.at),
        rows: vec![row(t("Weekly"), l.weekly, now), LimitRow { simulated, ..row(five, l.five_hour, now) }],
    }
}

/// Copilot's monthly limit.
pub fn copilot_limits(q: &copilot::Quota, now: i64) -> Limits {
    Limits {
        provider: Provider::Copilot,
        plan: q.plan.clone(),
        at: Some(q.at),
        rows: vec![row(&q.label(), Some(q.limit), now)],
    }
}

/// A Claude Code session at `at_ms`. `live`: it has a live view on the page; `terminal`: a phone
/// may send it text.
pub fn claude_session(s: &sessions::Session, at_ms: i64, live: bool, terminal: bool) -> Session {
    Session {
        id: s.id.clone(),
        provider: Provider::Claude,
        title: s.description().unwrap_or(&s.cwd).to_string(),
        project: s.display_name(),
        state: s.shown_status(at_ms),
        since: s.shown_since(at_ms) / 1000,
        waiting: s.waiting_for().map(str::to_string),
        details: s.details(),
        urgent: s.urgent(at_ms),
        agents: s.running_agents(at_ms),
        watching: s.watching(at_ms),
        cache_until: s.stats.cache_expires_at,
        live,
        terminal: terminal && live,
    }
}

/// A session of another agent: nothing sent to it. `live`: live views are on; Codex's have one.
pub fn other_session(s: &codex::Session, provider: Provider, live: bool) -> Session {
    Session {
        id: s.id.clone(),
        provider,
        title: s.about().to_string(),
        project: s.project().to_string(),
        state: s.status,
        since: s.since,
        waiting: None,
        details: s.details(),
        urgent: false,
        agents: 0,
        watching: None,
        cache_until: s.cache_until,
        live: live && provider.has_live_view(),
        terminal: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::sessions::Status;
    use crate::usage::ModelLimit;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn limits_as_the_list_shows_them() {
        i18n::set(Choice::English);
        let week = Limit { used: 42.0, resets_at: Some(NOW + 3600) };
        let u = Usage {
            weekly: Some(week),
            five_hour: None,
            fable: Some(ModelLimit { limit: Limit { used: 10.0, resets_at: None }, share: Some(50.0) }),
        };
        let l = claude_limits(&u, false, true, Some("Max".into()), NOW);
        let labels: Vec<&str> = l.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Weekly", "Fable"], "no 5-hour limit on this plan");
        assert_eq!(l.rows[1].note.as_deref(), Some("Up to 50% of your weekly limit"));
        assert_eq!(
            (l.rows[0].used, l.rows[0].resets_at, l.plan.as_deref()),
            (Some(42.0), Some(NOW + 3600), Some("Max"))
        );
        // Before the first reading: the 5-hour limit is there, without numbers.
        let none = claude_limits(&Usage::default(), false, false, None, NOW);
        assert_eq!(none.rows.iter().map(|r| r.used).collect::<Vec<_>>(), [None, None]);
        // Simulated; a reset that passed: nothing used.
        let five = Usage { five_hour: Some(Limit { used: 30.0, resets_at: Some(NOW - 1) }), ..Usage::default() };
        let sim = claude_limits(&five, true, true, None, NOW);
        assert_eq!(
            (sim.rows[1].label.as_str(), sim.rows[1].simulated, sim.rows[1].used),
            ("5-hour (simulated)", true, Some(0.0))
        );
        let codex = codex_limits(
            Some("Plus"),
            &codex::Limits { weekly: Some(week), five_hour: None, at: NOW - 60 },
            false,
            NOW,
        );
        assert_eq!((codex.plan.as_deref(), codex.at, codex.rows.len()), (Some("ChatGPT Plus"), Some(NOW - 60), 2));
        let quota = copilot::Quota {
            kind: copilot::Kind::Premium,
            limit: week,
            remaining: 225.0,
            entitlement: 300.0,
            plan: None,
            at: NOW,
        };
        let copilot = copilot_limits(&quota, NOW);
        assert_eq!(
            (copilot.provider, copilot.rows[0].label.as_str()),
            (Provider::Copilot, "Premium requests · 225 of 300 left")
        );
    }

    /// A finished session the user has seen stays done, since it finished; its model by its name,
    /// and what it left running.
    #[test]
    fn sessions_as_the_list_shows_them() {
        i18n::set(Choice::English);
        let at = NOW * 1000;
        let mut s = sessions::Session::new("a", Status::Idle, at - 60_000);
        s.cwd = "/home/me/shop".into();
        s.done_at = Some(at - 180_000);
        s.shell = true;
        s.stats.model = Some("claude-opus-5-5".into());
        s.stats.context_tokens = 42_000;
        let row = claude_session(&s, at, true, true);
        assert_eq!((row.state, row.since), (Status::Done, NOW - 180));
        assert_eq!((row.details.as_str(), row.watching.as_deref()), ("Opus 5.5 · 42k ctx", Some("shell")));
        assert_eq!((row.project.as_str(), row.title.as_str()), ("shop", "/home/me/shop"));
        assert!(row.live && row.terminal && !row.urgent && row.waiting.is_none());
        assert!(!claude_session(&s, at, false, true).terminal, "no live view: nothing to send from");
        // Needs the user for long.
        let waits = sessions::Session::new("b", Status::NeedsInput, at - sessions::URGENT_AFTER_MS);
        assert!(claude_session(&waits, at, true, false).urgent);
        // The newest first in each group.
        let placed = vec![((2, 5), "old"), ((2, 9), "new"), ((0, 1), "first")];
        assert_eq!(sessions::in_list_order(placed), ["first", "new", "old"]);
        // Another agent's.
        let other = codex::Session {
            id: "c".into(),
            cwd: "/home/me/api".into(),
            title: String::new(),
            status: Status::Working,
            since: NOW,
            model: Some("GPT-5".into()),
            context_tokens: 1_000,
            cache_until: None,
            reply: None,
        };
        let row = other_session(&other, Provider::Codex, true);
        assert_eq!((row.title.as_str(), row.project.as_str()), ("/home/me/api", "api"));
        assert!(row.details.starts_with("GPT-5 · ") && row.live && !row.terminal, "{}", row.details);
        assert!(!other_session(&other, Provider::Codex, false).live);
        assert!(!other_session(&other, Provider::Copilot, true).live, "none of Copilot's");
    }
}
