//! Codex's limits as they are now, asked through Codex itself (off unless switched on).
//!
//! The session files have the limits only as of Codex's last use on this PC. Codex can be asked
//! too: `codex app-server` takes JSON-RPC messages, one per line, and `account/rateLimits/read`
//! makes it ask OpenAI with its own login. Trayward never reads that login. Codex ends when its
//! input is closed; no session is started, and nothing of the plan is used.

use crate::codex::{Limits, Window, limits_of, plan_name};
use crate::copilot::retry_after;
use crate::i18n::t;
use crate::log;
use crate::usage::Limit;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Codex usually answers within a second; without a connection it takes longer.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Whether Codex is asked, set by the app.
#[derive(Clone, Default)]
pub struct Ask {
    pub on: Arc<AtomicBool>,
    /// Ask now (cleared once it's done).
    pub now: Arc<AtomicBool>,
}

/// What Codex answered: the limits and the plan's name.
pub(crate) type Answer = (Limits, Option<String>);

/// The last answer, and why the last try failed (the answer before stays).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Asked {
    pub answer: Option<Answer>,
    pub error: Option<String>,
}

/// What Codex is sent: who asks, then the question.
fn questions() -> String {
    let who = json!({"name": "trayward", "title": "Trayward", "version": env!("CARGO_PKG_VERSION")});
    [
        json!({"id": 1, "method": "initialize", "params": {"clientInfo": who}}),
        json!({"method": "initialized"}),
        json!({"id": 2, "method": "account/rateLimits/read"}),
    ]
    .map(|m| format!("{m}\n"))
    .concat()
}

/// The answer in what Codex wrote so far: to the question, or the first error. Codex tells
/// other things in between, which have no `id`.
fn reply(stdout: &[u8]) -> Option<Value> {
    stdout
        .split_inclusive(|b| *b == b'\n')
        .filter(|l| l.ends_with(b"\n"))
        .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
        .find(|m| m["id"] == 2 || (m["id"] == 1 && m.get("error").is_some()))
}

/// The limits and the plan in Codex's answer.
fn read(reply: &Value, now: i64) -> Result<Answer, String> {
    if let Some(e) = reply.get("error") {
        let why = e["message"].as_str().map(crate::codex::first_line).filter(|m| !m.is_empty());
        return Err(format!("codex: {}", why.unwrap_or_else(|| t("no limits in the answer").to_string())));
    }
    let v = &reply["result"]["rateLimits"];
    let window = |key: &str| {
        let w = &v[key];
        let limit = Limit {
            used: w["usedPercent"].as_f64()?.clamp(0.0, 100.0),
            resets_at: w["resetsAt"].as_i64().filter(|t| *t > 0),
        };
        Some(Window { limit, minutes: w["windowDurationMins"].as_i64() })
    };
    let limits = limits_of(window("primary"), window("secondary"))
        .ok_or_else(|| format!("codex: {}", t("no limits in the answer")))?;
    let plan = v["planType"].as_str().filter(|p| !p.is_empty()).map(plan_name);
    Ok((Limits { at: now, ..limits }, plan))
}

/// Asks Codex. Blocking.
fn ask(now: i64) -> Result<Answer, String> {
    let program =
        crate::os::find_program("codex").ok_or_else(|| t("codex wasn't found in the folders of PATH").to_string())?;
    let out = crate::os::run_talk(program.as_os_str(), &["app-server"], TIMEOUT, &questions(), |so_far| {
        reply(so_far).is_some()
    })?;
    match reply(&out.stdout) {
        Some(r) => read(&r, now),
        None => Err(format!("codex: {}", t("no answer"))),
    }
}

/// Asks every few minutes, and right away when told to, on a thread of its own while `on`:
/// what it knows is in the value returned.
pub(crate) fn spawn(switch: Ask) -> Arc<Mutex<Asked>> {
    let asked = Arc::new(Mutex::new(Asked::default()));
    let shared = asked.clone();
    std::thread::spawn(move || {
        crate::os::background_thread();
        let mut turns = Turns::default();
        loop {
            // The demo asks nobody.
            let on = switch.on.load(Relaxed) && !crate::demo::active() && crate::codex::home().is_some();
            turns.step(on, &switch.now, &shared, || ask(crate::os::now_ms() / 1000));
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    asked
}

/// When Codex is asked next.
#[derive(Default)]
struct Turns {
    next: Option<Instant>,
    failures: u32,
}

impl Turns {
    /// One look, every second: asks when it's time to.
    fn step(&mut self, on: bool, now: &AtomicBool, asked: &Mutex<Asked>, ask: impl FnOnce() -> Result<Answer, String>) {
        let lock = || asked.lock().unwrap_or_else(PoisonError::into_inner);
        if !on {
            // Switched off: the files count again.
            if self.next.take().is_some() {
                *lock() = Asked::default();
                log::forget("codex");
            }
            self.failures = 0;
            return;
        }
        if !now.swap(false, Relaxed) && self.next.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let answer = ask();
        self.failures = if answer.is_ok() { 0 } else { self.failures + 1 };
        self.next = Some(Instant::now() + retry_after(self.failures));
        // Not what Codex says: it can name the account.
        log::state("codex", answer.is_err().then_some("codex gave no limits"));
        let mut asked = lock();
        match answer {
            Ok(a) => *asked = Asked { answer: Some(a), error: None },
            Err(why) => asked.error = Some(why),
        }
    }
}

/// Reads what Codex may have answered (for the fuzzer).
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn parse(stdout: &[u8]) -> Option<Answer> {
    read(&reply(stdout)?, 0).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: &str = r#"{"id":1,"result":{"userAgent":"trayward/0.180.0"}}
{"method":"remoteControl/status/changed","params":{"status":"disabled"}}
"#;
    const PRO: &str = r#"{"id":2,"result":{"rateLimits":{"limitId":"codex","primary":{"usedPercent":2,"windowDurationMins":10080,"resetsAt":1799346008},"secondary":null,"planType":"prolite"}}}
"#;

    #[test]
    fn reads_the_answer() {
        // Not there yet, or only half of it.
        assert_eq!(reply(HELLO.as_bytes()), None);
        assert_eq!(reply(format!("{HELLO}{}", PRO.trim_end()).as_bytes()), None);
        let answer = |line: &str| read(&reply(format!("{HELLO}{line}").as_bytes()).unwrap(), 60);
        let (limits, plan) = answer(PRO).unwrap();
        assert_eq!((limits.weekly.unwrap().used, limits.five_hour, limits.at), (2.0, None, 60));
        assert_eq!(limits.weekly.unwrap().resets_at, Some(1_799_346_008));
        assert_eq!(plan.as_deref(), Some("Pro 100"));
        // Both windows, whichever comes first.
        let both = r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":140,"windowDurationMins":300},"secondary":{"usedPercent":30.5,"windowDurationMins":10080}}}}
"#;
        let (limits, plan) = answer(both).unwrap();
        assert_eq!((limits.five_hour.unwrap().used, limits.weekly.unwrap().used), (100.0, 30.5));
        assert_eq!(plan, None);
    }

    #[test]
    fn says_why_there_are_none() {
        let why = |line: &str| read(&reply(format!("{line}\n").as_bytes()).unwrap(), 0).unwrap_err();
        assert_eq!(
            why(r#"{"id":2,"error":{"code":-32600,"message":"login required\nmore"}}"#),
            "codex: login required"
        );
        assert_eq!(why(r#"{"id":1,"error":{"message":"too old"}}"#), "codex: too old");
        for nothing in [r#"{"id":2,"error":{}}"#, r#"{"id":2,"result":{}}"#, r#"{"id":2,"result":"soon"}"#] {
            assert!(why(nothing).starts_with("codex: "), "{nothing}");
        }
    }

    #[test]
    fn asks_in_the_order_codex_wants() {
        let sent = questions();
        let methods: Vec<String> = sent
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["method"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(methods, ["initialize", "initialized", "account/rateLimits/read"]);
    }

    #[test]
    fn asks_when_its_time_and_keeps_the_last_answer() {
        let (now, asked) = (AtomicBool::new(false), Mutex::new(Asked::default()));
        let state = || asked.lock().unwrap().clone();
        let good = || read(&reply(PRO.as_bytes()).unwrap(), 60);
        let never = || -> Result<Answer, String> { panic!("asked too early") };
        let mut turns = Turns::default();
        // Off: nobody is asked.
        turns.step(false, &now, &asked, never);
        turns.step(true, &now, &asked, good);
        assert_eq!(state(), Asked { answer: good().ok(), error: None });
        turns.step(true, &now, &asked, never);
        // Told to: at once, and only once. A failure keeps what's known.
        now.store(true, Relaxed);
        turns.step(true, &now, &asked, || Err("codex: offline".into()));
        assert_eq!(state(), Asked { answer: good().ok(), error: Some("codex: offline".into()) });
        turns.step(true, &now, &asked, never);
        // Switched off, it's forgotten; on again, it's asked at once.
        turns.step(false, &now, &asked, never);
        assert_eq!(state(), Asked::default());
        turns.step(true, &now, &asked, good);
        assert!(state().answer.is_some());
    }
}
