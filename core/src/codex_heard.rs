//! What Codex's hooks told (`tracking::codex`): the last event of each session, kept for the
//! thread that reads Codex's files, which it wakes. The files stay what counts; an event fills in
//! what they don't say (that Codex asks the user to approve something) or say a moment later.

use crate::hook::HookMessage;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// What a session's last event says of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Says {
    /// A prompt was sent, or a tool is through: it works.
    Works,
    /// Its turn ended.
    Ends,
}

/// An approval asked for, of the user or of Codex's own reviewer, whose tool isn't through yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    /// The subagent that asked (its own thread's id); none for the session itself.
    pub agent: Option<String>,
    call: Option<u64>,
    /// When (unix ms).
    at: i64,
}

impl Ask {
    /// When (unix seconds).
    pub fn at(&self) -> i64 {
        self.at / 1000
    }
}

/// What the hooks told of one session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Told {
    /// Its last event, not a subagent's: what, and when (unix ms).
    last: Option<(Says, i64)>,
    pub asks: Vec<Ask>,
    /// When anything of it was heard last (unix ms).
    at: i64,
}

impl Told {
    /// Its last event, and when (unix seconds).
    pub fn last(&self) -> Option<(Says, i64)> {
        self.last.map(|(says, at)| (says, at / 1000))
    }

    fn hear(&mut self, m: &HookMessage) {
        let (agent, at) = (&m.agent_id, m.at_ms);
        let says = match m.event.as_str() {
            "PermissionRequest" => {
                if self.asks.len() < ASKS {
                    self.asks.push(Ask { agent: agent.clone(), call: m.call, at });
                }
                None
            }
            // Only the call that's through: others, or a subagent's, can still wait.
            "PostToolUse" => {
                self.asks.retain(|a| a.agent != *agent || a.call != m.call || a.at > at);
                Some(Says::Works)
            }
            "UserPromptSubmit" | "Stop" | "Interrupt" => {
                self.asks.retain(|a| a.agent != *agent || a.at > at);
                Some(if m.event == "UserPromptSubmit" { Says::Works } else { Says::Ends })
            }
            _ => return,
        };
        self.at = self.at.max(at);
        // A subagent at work says nothing of the session's own turn. They can arrive out of order:
        // `PostToolUse` runs in the background.
        if let Some(says) = says.filter(|_| agent.is_none() && self.last.is_none_or(|(_, last)| last <= at)) {
            self.last = Some((says, at));
        }
    }
}

/// Sessions kept: the ones that said something last.
const KEPT: usize = 100;
/// Approvals kept of a session.
const ASKS: usize = 50;

#[derive(Default)]
struct Inner {
    /// By the session's id, as Codex has it.
    told: HashMap<String, Told>,
    /// The program whose hook said last that Codex asks for an approval.
    asked_by: Option<String>,
    /// Something new since the reader looked.
    fresh: bool,
}

/// Shared between the app, which hears the hooks, and the reader.
#[derive(Clone, Default)]
pub struct Heard(Arc<(Mutex<Inner>, Condvar)>);

impl Heard {
    /// Keeps a hook's event and has the files read now.
    pub fn tell(&self, m: &HookMessage) {
        self.change(|inner| {
            if m.event == "PermissionRequest" {
                inner.asked_by.clone_from(&m.program);
            }
            inner.told.entry(m.session_id.clone()).or_default().hear(m);
            if inner.told.len() > KEPT {
                let oldest = inner.told.iter().min_by_key(|(_, t)| t.at).map(|(id, _)| id.clone());
                oldest.and_then(|id| inner.told.remove(&id));
            }
        });
    }

    /// Whether a hook of `program` told of an approval: then Codex runs the one that counts.
    pub(crate) fn runs(&self, program: &str) -> bool {
        let inner = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        inner.asked_by.as_deref().is_some_and(|by| crate::os::PathRules::HERE.same(by, program))
    }

    /// Has the files read now.
    pub fn wake(&self) {
        self.change(|_| {});
    }

    fn change(&self, change: impl FnOnce(&mut Inner)) {
        let (inner, woken) = &*self.0;
        let mut inner = inner.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut inner);
        inner.fresh = true;
        woken.notify_all();
    }

    /// What was told of the sessions, by their ids as Codex has them.
    pub(crate) fn all(&self) -> HashMap<String, Told> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner).told.clone()
    }

    /// Until something new is told, `most` at the longest.
    pub(crate) fn wait(&self, most: Duration) {
        let (inner, woken) = &*self.0;
        let inner = inner.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut inner, _) =
            woken.wait_timeout_while(inner, most, |i| !i.fresh).unwrap_or_else(PoisonError::into_inner);
        inner.fresh = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, event: &str, at_ms: i64) -> HookMessage {
        HookMessage { event: event.into(), session_id: id.into(), at_ms, ..HookMessage::default() }
    }

    #[test]
    fn keeps_each_sessions_last_event_and_wakes_the_reader() {
        let heard = Heard::default();
        let last = |id: &str| heard.all().get(id).and_then(Told::last);
        heard.tell(&event("a", "Stop", 5_000));
        heard.tell(&event("a", "PostToolUse", 4_000));
        heard.tell(&event("a", "Newer", 9_000));
        assert_eq!((last("a"), last("b")), (Some((Says::Ends, 5)), None));
        let started = std::time::Instant::now();
        heard.wait(Duration::from_secs(20));
        assert!(started.elapsed() < Duration::from_secs(10), "told already");
        heard.wait(Duration::from_millis(1));
        let other = heard.clone();
        let waker = std::thread::spawn(move || other.wake());
        heard.wait(Duration::from_secs(20));
        waker.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        heard.tell(&event("a", "UserPromptSubmit", 6_000));
        assert_eq!(last("a"), Some((Says::Works, 6)));
        for i in 0..KEPT as i64 {
            heard.tell(&event(&format!("s{i}"), "Stop", 10_000 + i));
        }
        assert_eq!((last("a"), last("s0")), (None, Some((Says::Ends, 10))), "the oldest went");
    }

    /// An approval stays asked for until its own tool is through, whatever else goes on.
    #[test]
    fn an_approval_ends_with_its_own_call() {
        let heard = Heard::default();
        let tell = |what: &str, agent: Option<&str>, call: Option<u64>, at_ms: i64| {
            heard.tell(&HookMessage { agent_id: agent.map(str::to_string), call, ..event("a", what, at_ms) });
        };
        let asks = || -> Vec<(Option<String>, i64)> {
            heard.all()["a"].asks.iter().map(|a| (a.agent.clone(), a.at())).collect()
        };
        tell("PermissionRequest", None, Some(1), 1_000);
        tell("PermissionRequest", Some("sub"), Some(1), 2_000);
        tell("PostToolUse", None, Some(2), 3_000);
        tell("PostToolUse", Some("sub"), Some(3), 4_000);
        assert_eq!(asks(), [(None, 1), (Some("sub".into()), 2)], "other calls");
        assert_eq!(heard.all()["a"].last(), Some((Says::Works, 3)), "not the subagent's");
        tell("PostToolUse", None, Some(1), 500);
        tell("PostToolUse", Some("sub"), Some(1), 5_000);
        assert_eq!(asks(), [(None, 1)], "an earlier one of the same command didn't end it");
        tell("PostToolUse", None, Some(1), 6_000);
        assert!(asks().is_empty());
        tell("PermissionRequest", None, Some(4), 7_000);
        tell("PermissionRequest", Some("sub"), Some(4), 7_000);
        tell("Interrupt", None, None, 8_000);
        assert_eq!(asks(), [(Some("sub".into()), 7)], "its own turn ended");
        assert!(!heard.runs("/bin/t"));
        heard.tell(&HookMessage { program: Some("/bin/t".into()), ..event("b", "PermissionRequest", 1) });
        assert!(heard.runs("/bin/t") && !heard.runs("/other/t"), "another copy's hooks say nothing of ours");
        for _ in 0..ASKS + 5 {
            tell("PermissionRequest", None, None, 9_000);
        }
        assert_eq!(asks().len(), ASKS);
    }
}
