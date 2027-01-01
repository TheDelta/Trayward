//! Demo mode (`trayward.exe --demo`): made-up projects, sessions, usage and
//! history, for trying Trayward without Claude Code and for screenshots that
//! show nothing private.
//!
//! It writes a small Claude Code config folder to the temp folder in the
//! formats Claude Code uses (session list, transcripts), so the app reads it
//! exactly like the real thing. Nothing of the real setup is read or changed:
//! no login, no network, no saved state, no hooks, no WSL, no GPG.

use crate::forecast::{self, Sample};
use crate::timefmt::rfc3339;
use crate::usage::{Limit, Usage};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Demo sessions use made-up process ids from here on; they count as running.
pub const PID_BASE: u32 = 4_000_000;

const MINUTE: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Whether the app runs in demo mode.
pub fn active() -> bool {
    DIR.get().is_some()
}

/// The demo's Claude Code config folder.
pub fn dir() -> Option<&'static PathBuf> {
    DIR.get()
}

/// Where the made-up projects are said to be, and whose folder the demo's own is said to be: the
/// real one, in the temporary folder, has the user's name in it.
#[cfg(windows)]
const PLACES: (&str, &str) = (r"C:\work", r"C:\Users\you");
#[cfg(not(windows))]
const PLACES: (&str, &str) = ("/home/you/work", "/home/you");

/// The working folder of the made-up project in `folder`.
fn work(folder: &str) -> String {
    Path::new(PLACES.0).join(folder).display().to_string()
}

/// `path` as it's shown: in the demo without where the demo's folder really is.
pub fn shown_path(path: &Path) -> String {
    shown_in(dir().and_then(|d| d.parent()), path)
}

fn shown_in(base: Option<&Path>, path: &Path) -> String {
    let own = base.and_then(|b| path.strip_prefix(b).ok());
    own.map_or_else(|| path.display().to_string(), |rest| Path::new(PLACES.1).join(rest).display().to_string())
}

/// A session's working folder on disk: the demo's projects are in its own folder.
pub fn on_disk(cwd: &Path) -> PathBuf {
    disk_in(dir().and_then(|d| d.parent()), cwd)
}

fn disk_in(base: Option<&Path>, cwd: &Path) -> PathBuf {
    let made_up = base.zip(cwd.strip_prefix(PLACES.0).ok());
    made_up.map_or_else(|| cwd.to_path_buf(), |(base, rest)| base.join("projects").join(rest))
}

/// Weekly usage now, and when it resets.
const WEEKLY_USED: f64 = 46.0;
const WEEKLY_RESETS_IN: i64 = 2 * DAY + 7 * HOUR;

/// The usage the demo shows instead of fetching it. Ultra has no 5-hour limit.
pub fn usage(now: i64) -> Usage {
    let five_hour = (plan() != "Ultra").then(|| Limit { used: 31.0, resets_at: Some(now + 2 * HOUR + 10 * MINUTE) });
    let weekly = Limit { used: WEEKLY_USED, resets_at: Some(now + WEEKLY_RESETS_IN) };
    // Fable's own limit: up to half of the week, 4 % of it used.
    let fable = Some(crate::usage::ModelLimit { limit: Limit { used: 4.0, ..weekly }, share: Some(50.0) });
    Usage { weekly: Some(weekly), five_hour, fable }
}

/// What Codex's weekly limit is at, and when it resets.
const CODEX_USED: f64 = 41.0;
const CODEX_RESETS_IN: i64 = 4 * DAY + 2 * HOUR;

/// The plans the demo can show (right-click → Demo plan), as the usage service names them.
pub const PLANS: [&str; 2] = ["Max", "Ultra"];
static PLAN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The plan the demo shows now.
pub fn plan() -> &'static str {
    PLANS[PLAN.load(std::sync::atomic::Ordering::Relaxed).min(PLANS.len() - 1)]
}

pub fn set_plan(i: usize) {
    PLAN.store(i.min(PLANS.len() - 1), std::sync::atomic::Ordering::Relaxed);
}

/// Claude's weekly usage readings: this week so far and the two weeks before.
pub fn history(now: i64) -> Vec<Sample> {
    readings(now, now + WEEKLY_RESETS_IN, [88.0, 71.0, WEEKLY_USED])
}

/// Codex's, up to what its sessions' files say (`codex`).
pub fn codex_history(now: i64) -> Vec<Sample> {
    readings(now, now + CODEX_RESETS_IN, [52.0, 67.0, CODEX_USED])
}

/// Readings of a weekly limit that resets at `reset`: what the two weeks before it ended at, and
/// what this one is at (`ends`, the oldest first).
fn readings(now: i64, reset: i64, [before_last, last, this]: [f64; 3]) -> Vec<Sample> {
    let mut out = Vec::new();
    for (weeks_ago, end) in [(2, before_last), (1, last), (0, this)] {
        let r = reset - weeks_ago * forecast::WEEK;
        let start = r - forecast::WEEK;
        let last = if weeks_ago == 0 { now } else { r - HOUR };
        // Use grows during the day and pauses at night.
        let steps: Vec<i64> = (0..).map(|i| start + i * 3 * HOUR).take_while(|t| *t <= last).collect();
        let weight = |t: i64| {
            let hour = t.rem_euclid(DAY) / HOUR;
            if (8..20).contains(&hour) { 1.0 } else { 0.15 }
        };
        let total: f64 = steps.iter().map(|t| weight(*t)).sum::<f64>().max(1.0);
        let mut used = 0.0;
        for t in steps {
            used += end * weight(t) / total;
            out.push(Sample { at: t, used: (used * 10.0).round() / 10.0, resets_at: Some(r), plan: None });
        }
    }
    out
}

// ---------- generating the files ----------

/// A small deterministic random generator, so every demo looks the same.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % (hi - lo + 1).max(1) as u64) as i64
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.next() as usize % items.len()]
    }
}

struct Project {
    folder: &'static str,
    /// VS Code window title, so the window name shows like a real one.
    window: &'static str,
    files: &'static [&'static str],
    commands: &'static [&'static str],
    prompts: &'static [&'static str],
}

const PROJECTS: &[Project] = &[
    Project {
        folder: "shop",
        window: "🛍️ Shop",
        files: &[
            "src/checkout/Cart.tsx",
            "src/checkout/Payment.tsx",
            "src/api/orders.ts",
            "src/styles/checkout.css",
            "README.md",
        ],
        commands: &[
            "npm test",
            "npm run lint",
            "git status",
            "git diff --stat",
            "npx playwright test checkout",
            "npm run build",
            "git commit -m \"Fix the checkout layout\"",
        ],
        prompts: &[
            "the checkout button jumps on mobile, can you fix the layout?",
            "add a summary step before payment",
            "why does the cart total round wrong for 3 items?",
            "write tests for the new payment step",
            "make the error message friendlier when the card is declined",
        ],
    },
    Project {
        folder: "api",
        window: "🧩 API",
        files: &["src/auth/login.rs", "src/auth/session.rs", "src/routes/users.rs", "tests/login.rs", "Cargo.toml"],
        commands: &[
            "cargo test",
            "cargo clippy --all-targets",
            "cargo build",
            "git log --oneline -5",
            "git status",
            "git commit -m \"Fix flaky test\"",
        ],
        prompts: &[
            "the login test fails every few runs, find out why",
            "add rate limiting to the login route",
            "refresh tokens should expire after 30 days",
            "clean up the error types in auth",
        ],
    },
    Project {
        folder: "docs",
        window: "📚 Docs",
        files: &["guide/getting-started.md", "guide/configuration.md", "CHANGELOG.md", "release-notes/2.4.md"],
        commands: &[
            "npm run docs:build",
            "git status",
            "git diff",
            "npx markdownlint guide",
            "git commit -m \"Notes\"",
        ],
        prompts: &[
            "write the release notes for 2.4 from the merged PRs",
            "the configuration page is out of date, update it",
            "make the getting started guide shorter",
        ],
    },
    Project {
        folder: "infra",
        window: "🏗️ Infra",
        files: &[".github/workflows/ci.yml", "terraform/main.tf", "terraform/variables.tf", "docker/Dockerfile"],
        commands: &[
            "terraform plan",
            "terraform validate",
            "docker build -t app .",
            "git push",
            "gh run list --limit 3",
        ],
        prompts: &[
            "move the CI from Jenkins to GitHub Actions",
            "cache the dependencies in the pipeline",
            "why is the docker image 2 GB?",
        ],
    },
    Project {
        folder: "dashboard",
        window: "📊 Dashboard",
        files: &["src/theme.ts", "src/components/Chart.tsx", "src/components/Sidebar.tsx", "src/App.tsx"],
        commands: &["npm test", "npm run dev", "git status", "npm run build"],
        prompts: &[
            "add a dark mode that follows the system setting",
            "the chart legend overlaps on small screens",
            "use the new colors from the design file",
        ],
    },
    Project {
        folder: "payments",
        window: "💳 Payments",
        files: &["src/service.py", "src/providers/stripe.py", "tests/test_refunds.py", "pyproject.toml"],
        commands: &["pytest -q", "ruff check .", "git status", "python -m mypy src", "git commit -m \"Providers\""],
        prompts: &[
            "split the payment service into providers",
            "refunds over 30 days should go to manual review",
            "add type hints to the service",
        ],
    },
];

const ERRORS: &[&str] = &[
    "Exit code 1\nnpm ERR! Test failed. See above for more details.",
    "File has not been read yet. Read it first before writing to it.",
    "Exit code 101\nerror[E0308]: mismatched types",
    "String to replace not found in file.",
    "Exit code 1\nError: terraform plan failed: missing variable \"region\"",
];

/// A session to generate.
struct Spec {
    project: usize,
    title: &'static str,
    /// When its last activity was, before now.
    ended_ago: i64,
    turns: usize,
    /// Status in Claude Code's session list, if it is still open.
    open: Option<&'static str>,
    /// Ends with a subagent still running.
    agent_running: bool,
    /// Ends with a command still running in the background.
    background: bool,
    cache_1h: bool,
    /// Ends with its context nearly full.
    full_context: bool,
}

const SPECS: &[Spec] = &[
    Spec {
        project: 0,
        title: "Checkout flow redesign",
        ended_ago: 40,
        turns: 9,
        open: Some("busy"),
        agent_running: true,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 1,
        title: "Fix the flaky login test",
        ended_ago: 3 * MINUTE,
        turns: 6,
        open: Some("waiting"),
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 2,
        title: "Release notes for 2.4",
        ended_ago: 70,
        turns: 4,
        open: Some("busy"),
        agent_running: false,
        background: false,
        cache_1h: false,
        full_context: true,
    },
    Spec {
        project: 3,
        title: "Move CI to GitHub Actions",
        ended_ago: 52 * MINUTE,
        turns: 7,
        open: Some("busy"),
        agent_running: false,
        background: true,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 4,
        title: "Dark mode for the dashboard",
        ended_ago: 3 * HOUR,
        turns: 8,
        open: Some("idle"),
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 5,
        title: "Split the payment service",
        ended_ago: 26 * HOUR,
        turns: 12,
        open: Some("idle"),
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 0,
        title: "Faster product search",
        ended_ago: 2 * DAY,
        turns: 10,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 1,
        title: "Rate limiting for login",
        ended_ago: 3 * DAY + 4 * HOUR,
        turns: 7,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 3,
        title: "Smaller Docker image",
        ended_ago: 5 * DAY,
        turns: 6,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: false,
        full_context: false,
    },
    Spec {
        project: 4,
        title: "Chart legend on small screens",
        ended_ago: 6 * DAY + 2 * HOUR,
        turns: 5,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 5,
        title: "Manual review for old refunds",
        ended_ago: 9 * DAY,
        turns: 9,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 2,
        title: "Update the configuration guide",
        ended_ago: 12 * DAY,
        turns: 6,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: false,
        full_context: false,
    },
    Spec {
        project: 0,
        title: "Tests for the payment step",
        ended_ago: 16 * DAY,
        turns: 8,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 1,
        title: "Refresh tokens expire after 30 days",
        ended_ago: 21 * DAY,
        turns: 7,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
    Spec {
        project: 3,
        title: "Cache dependencies in CI",
        ended_ago: 27 * DAY,
        turns: 5,
        open: None,
        agent_running: false,
        background: false,
        cache_1h: true,
        full_context: false,
    },
];

fn session_id(i: usize) -> String {
    format!("0000demo-{i:04x}-4000-8000-{:012x}", 0x5eed_0000 + i)
}

/// Moves a time out of the night, as people mostly work in the day.
fn daytime(t: i64, utc_offset: i64) -> i64 {
    let hour = (t + utc_offset).rem_euclid(DAY) / HOUR;
    if (1..8).contains(&hour) { t - (hour + 1) * HOUR } else { t }
}

/// The file `name` (with slashes) in `folder`, as this system writes paths.
fn in_folder(folder: &str, name: &str) -> String {
    format!("{folder}/{name}").replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// The tool a made-up step calls, with its input. `last`: the session's last step.
fn made_up_tool(rng: &mut Rng, p: &Project, spec: &Spec, cwd: &str, last: bool) -> (&'static str, Value) {
    if last && spec.agent_running {
        return ("Agent", json!({"subagent_type": "Explore", "description": "Find where the totals are computed"}));
    }
    if last && spec.background {
        let input = json!({"command": "gh run watch --exit-status", "description": "Wait for the CI pipeline", "run_in_background": true});
        return ("Bash", input);
    }
    if last {
        return ("Bash", json!({"command": rng.pick(p.commands)}));
    }
    let file = |rng: &mut Rng| in_folder(cwd, rng.pick::<&str>(p.files));
    match rng.range(0, 9) {
        0..=3 => ("Bash", json!({"command": rng.pick(p.commands)})),
        4 | 5 => ("Read", json!({"file_path": file(rng)})),
        6 => {
            let lines = rng.range(1, 30) as usize;
            let input = json!({"file_path": file(rng),
                               "old_string": "x\n".repeat(rng.range(1, 12) as usize),
                               "new_string": "y\n".repeat(lines)});
            ("Edit", input)
        }
        7 => ("Write", json!({"file_path": file(rng), "content": "line\n".repeat(rng.range(10, 120) as usize)})),
        8 => ("Grep", json!({"pattern": "TODO|FIXME", "path": "src"})),
        _ => ("WebFetch", json!({"url": "https://docs.example.com/guide", "prompt": "summarise"})),
    }
}

/// What a made-up tool call answers, and whether that is an error: mostly "ok".
fn made_up_result(rng: &mut Rng, spec: &Spec, last: bool) -> (String, bool) {
    if last && spec.background {
        let text = "Command running in background with ID: bdemo1. Output is being written to: tasks\\bdemo1.output";
        (text.to_string(), false)
    } else if rng.chance(7) {
        (rng.pick(ERRORS).to_string(), true)
    } else {
        ("ok".to_string(), false)
    }
}

/// One step of a turn: what the reply holds (a tool call, or the last word) and
/// the tool results that follow it. `last`: the session's last step, which
/// leaves open what the session is said to be doing.
fn made_up_step(
    rng: &mut Rng,
    spec: &Spec,
    cwd: &str,
    last: bool,
    next_id: &mut dyn FnMut(&str) -> String,
) -> (Vec<Value>, Vec<Value>) {
    if last && !(spec.agent_running || spec.background || spec.open == Some("waiting")) {
        return (vec![json!({"type": "text", "text": "Done."})], Vec::new());
    }
    let (mut content, mut results) = (Vec::new(), Vec::new());
    let tool_id = next_id("toolu");
    let (name, input) = made_up_tool(rng, &PROJECTS[spec.project], spec, cwd, last);
    content.push(json!({"type": "tool_use", "id": tool_id, "name": name, "input": input}));
    if last && spec.background {
        // And an agent in the background, still working after the turn.
        let agent_id = next_id("toolu");
        let input = json!({"subagent_type": "general-purpose", "description": "Review the deploy job", "run_in_background": true});
        content.push(json!({"type": "tool_use", "id": agent_id, "name": "Agent", "input": input}));
        let text = "Async agent launched successfully.\nagentId: a1demo (use it to send messages)";
        results.push(json!({"type": "tool_result", "tool_use_id": agent_id, "content": text}));
    }
    let pending = last && (spec.agent_running || spec.open == Some("waiting"));
    if !pending {
        let (text, error) = made_up_result(rng, spec, last);
        results.push(json!({"type": "tool_result", "tool_use_id": tool_id, "content": text, "is_error": error}));
    }
    (content, results)
}

/// A reply's transcript line, with made-up token counts around `context`.
fn made_up_reply(rng: &mut Rng, spec: &Spec, id: String, context: u64, content: Vec<Value>) -> Value {
    let write = rng.range(500, 6_000) as u64;
    let output = rng.range(150, 2_800) as u64;
    let (one_hour, five_min) = if spec.cache_1h { (write, 0) } else { (0, write) };
    let mut line = json!({
        "type": "assistant",
        "message": {
            "id": id,
            "model": if spec.project == 2 { "claude-sonnet-5-5" } else { "claude-opus-5-5" },
            "usage": {
                "input_tokens": rng.range(1, 40),
                "cache_read_input_tokens": context,
                "cache_creation_input_tokens": write,
                "cache_creation": {"ephemeral_1h_input_tokens": one_hour, "ephemeral_5m_input_tokens": five_min},
                "output_tokens": output,
                "output_tokens_details": {"thinking_tokens": output / 3}
            },
            "content": content
        }
    });
    if spec.cache_1h {
        line["promptCacheRequested"] = json!("1h");
    }
    line
}

/// The transcript lines of one session, ending `spec.ended_ago` before `now`.
fn transcript(rng: &mut Rng, spec: &Spec, id: &str, cwd: &str, now: i64, utc_offset: i64) -> Vec<String> {
    let p = &PROJECTS[spec.project];
    // (seconds from the start, line) pairs, timed afterwards.
    let mut events: Vec<(i64, Value)> = Vec::new();
    let mut t = 0i64;
    // What Claude Code loads first: skills, MCP servers, agents, instructions, memory.
    for line in setup_lines(spec.project) {
        events.push((t, line));
    }
    let mut context = if spec.full_context { 760_000 } else { rng.range(38_000, 52_000) as u64 };
    let compact_at = if spec.full_context { 965_000 } else { 650_000 };
    let mut n = 0u32;
    let mut next_id = |prefix: &str| {
        n += 1;
        format!("{prefix}_demo{id}{n:05}", id = id.get(9..13).unwrap_or_default())
    };
    for turn in 0..spec.turns {
        let prompt = if turn == 0 { spec.title.to_string() } else { rng.pick(p.prompts).to_string() };
        events.push((t, json!({"type": "user", "message": {"role": "user", "content": prompt}})));
        let steps = rng.range(3, 12);
        for step in 0..steps {
            t += rng.range(8, 75);
            let last = turn + 1 == spec.turns && step + 1 == steps;
            let (content, results) = made_up_step(rng, spec, cwd, last, &mut next_id);
            // A nearly full one grows slowly, so it ends between about 770k and 900k.
            context += if spec.full_context { rng.range(1_000, 3_000) } else { rng.range(1_500, 9_000) } as u64;
            if context > compact_at {
                events.push((t, json!({"type": "system", "subtype": "compact_boundary"})));
                context = rng.range(45_000, 70_000) as u64;
            }
            events.push((t, made_up_reply(rng, spec, next_id("msg"), context, content)));
            for r in results {
                t += rng.range(1, 20);
                events.push((t, json!({"type": "user", "message": {"role": "user", "content": [r]}})));
            }
        }
        if turn + 1 < spec.turns {
            // A pause before the next prompt: minutes, sometimes hours.
            t += if rng.chance(20) { rng.range(2 * HOUR, 20 * HOUR) } else { rng.range(2 * MINUTE, 40 * MINUTE) };
        }
    }
    events.push((t, json!({"type": "custom-title", "customTitle": spec.title})));
    // Time it so the last activity is `ended_ago` before now.
    let end = now - spec.ended_ago;
    let start = if spec.open.is_some() { end - t } else { daytime(end, utc_offset) - t };
    events
        .into_iter()
        .map(|(offset, mut v)| {
            v["timestamp"] = json!(rfc3339(start + offset));
            v["sessionId"] = json!(id);
            v["cwd"] = json!(cwd);
            v.to_string()
        })
        .collect()
}

/// The start-up entries of a made-up session (see `setup.rs`); a little
/// different per project.
fn setup_lines(project: usize) -> Vec<Value> {
    let text = |n: usize| "Made-up demo text. ".repeat(n / 19 + 1);
    let skills: Vec<String> = (0..14 + project * 2).map(|i| format!("demo-skill-{i}")).collect();
    let mut tools: Vec<String> = ["search", "get_issue", "create_issue", "comment", "transition", "log_work"]
        .iter()
        .map(|t| format!("mcp__tracker__{t}"))
        .collect();
    tools.extend(["query", "read"].iter().map(|t| format!("mcp__docs__{t}")));
    if project % 2 == 0 {
        tools.extend(["scan", "issues", "hotspots"].iter().map(|t| format!("mcp__quality__{t}")));
    }
    tools.extend(["WebFetch", "WebSearch", "NotebookEdit"].iter().map(std::string::ToString::to_string));
    let lines: Vec<String> = tools.iter().map(|t| format!("{t}: {}", text(60))).collect();
    let agents = ["general-purpose", "Explore", "Plan", "code-reviewer", "docs-writer"];
    let mut files = vec![
        json!({"path": "~/.claude/CLAUDE.md", "type": "User", "content": text(2_400)}),
        json!({"path": "CLAUDE.md", "type": "Project", "content": text(3_000 + project * 1_500)}),
    ];
    if project % 3 == 0 {
        files.push(json!({"path": "memory/MEMORY.md", "type": "AutoMem", "content": text(700)}));
    }
    let attachment = |a: Value| json!({"type": "attachment", "attachment": a});
    vec![
        attachment(json!({"type": "prompt_snapshot", "systemPrompt": [text(9_000), text(3_500)]})),
        attachment(
            json!({"type": "skill_listing", "content": text(14_000 + project * 900), "skillCount": skills.len(), "isInitial": true, "names": skills}),
        ),
        attachment(
            json!({"type": "deferred_tools_delta", "addedNames": tools, "addedLines": lines, "removedNames": []}),
        ),
        attachment(
            json!({"type": "mcp_instructions_delta", "addedNames": ["docs"], "addedBlocks": [text(3_800)], "removedNames": []}),
        ),
        attachment(
            json!({"type": "agent_listing_delta", "addedTypes": agents, "addedLines": agents.map(|a| format!("{a}: {}", text(110))), "isInitial": true}),
        ),
        attachment(json!({"type": "instructions", "files": files})),
    ]
}

fn write(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}

/// The entry for an open session in Claude Code's session list.
fn session_entry(i: usize, id: &str, cwd: &str, status: &str, since_ms: i64) -> String {
    json!({
        "pid": PID_BASE + i as u32,
        "sessionId": id,
        "cwd": cwd,
        "startedAt": since_ms - 6 * HOUR * 1000,
        "kind": "interactive",
        "entrypoint": "claude-vscode",
        "status": status,
        "statusUpdatedAt": since_ms,
    })
    .to_string()
}

/// Claude Code's project folder name for a working directory.
fn project_folder(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Where the demo's files are. On Linux everybody's temporary files share one folder, and one user
/// can't replace another's demo there: each has their own.
pub fn base() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Ok(me) = std::fs::metadata("/proc/self") {
        return std::env::temp_dir().join(format!("trayward-demo-{}", std::os::unix::fs::MetadataExt::uid(&me)));
    }
    std::env::temp_dir().join("trayward-demo")
}

/// Writes the demo folder and switches the app to it. Call before anything
/// reads Claude Code's folder.
pub fn start() {
    let base = base();
    let _ = std::fs::remove_dir_all(&base);
    let now = crate::os::now_ms() / 1000;
    let utc_offset = crate::timefmt::utc_offset(now);
    let config = generate(&base, now, utc_offset);
    let _ = STARTED.set(std::time::Instant::now());
    let _ = DIR.set(config.clone());
    std::thread::spawn(move || direct(&config));
}

/// Writes the demo's files into `base`, as they are at `now`; returns its
/// Claude Code config folder.
fn generate(base: &Path, now: i64, utc_offset: i64) -> PathBuf {
    let config = base.join(".claude");
    let mut rng = Rng(0x007e_a5ad);
    for (i, spec) in SPECS.iter().enumerate() {
        let p = &PROJECTS[spec.project];
        let workspace = base.join("projects").join(p.folder);
        write(
            &workspace.join(".vscode").join("settings.json"),
            &json!({"window.title": format!("{} | ${{activeEditorShort}}", p.window)}).to_string(),
        );
        let cwd = work(p.folder);
        let id = session_id(i);
        let lines = transcript(&mut rng, spec, &id, &cwd, now, utc_offset);
        write(
            &config.join("projects").join(project_folder(&cwd)).join(format!("{id}.jsonl")),
            &(lines.join("\n") + "\n"),
        );
        if let Some(status) = spec.open {
            let since_ms = (now - spec.ended_ago) * 1000;
            let entry = session_entry(i, &id, &cwd, status, since_ms);
            write(&config.join("sessions").join(format!("{}.json", PID_BASE + i as u32)), &entry);
            // The VS Code window that has the project open, as Claude Code's extension records it.
            let lock = json!({"pid": PID_BASE + 100 + spec.project as u32, "workspaceFolders": [cwd], "ideName": "Visual Studio Code"});
            write(&config.join("ide").join(format!("{}.lock", 40_000 + spec.project)), &lock.to_string());
        }
    }
    // Subagents of the first session, for its agent map: two finished, one still running.
    let cwd = work(PROJECTS[SPECS[0].project].folder);
    let dir = config.join("projects").join(project_folder(&cwd)).join(session_id(0)).join("subagents");
    for (n, (description, kind, minutes, running)) in [
        ("Find where the totals are computed", "Explore", 4, false),
        ("Review the checkout styles", "fork", 13, false),
        ("Write the payment form tests", "fork", 21, true),
    ]
    .into_iter()
    .enumerate()
    {
        let start = now - 30 * 60 + n as i64 * 4 * 60;
        let lines: Vec<String> = (0..minutes)
            .map(|m| {
                json!({
                    "type": "assistant", "isSidechain": true, "timestamp": rfc3339(start + m * 60),
                    "message": {"id": format!("msg_demo_agent{n}_{m}"), "model": "claude-opus-5-5",
                        "usage": {"input_tokens": 3, "cache_read_input_tokens": 30_000 + m * 9_000, "cache_creation_input_tokens": 2_000, "output_tokens": 900},
                        "content": [{"type": "tool_use", "id": format!("toolu_demo_agent{n}_{m}"), "name": "Read", "input": {"file_path": "src/cart.ts"}}]}
                })
                .to_string()
            })
            .collect();
        write(
            &dir.join(format!("agent-demo{n}.jsonl")),
            &(lines.join(
                "
",
            ) + "
"),
        );
        let mut meta = json!({"agentType": kind, "description": description, "spawnDepth": 1});
        if !running {
            meta["finished"] = json!(true);
        }
        write(&dir.join(format!("agent-demo{n}.meta.json")), &meta.to_string());
    }
    // Memory files for two projects.
    for project in [0, 3] {
        let cwd = work(PROJECTS[project].folder);
        let memory = config.join("projects").join(project_folder(&cwd)).join("memory");
        for (name, text) in
            [("MEMORY.md", "- [Build](build.md)"), ("build.md", "Run the tests first."), ("style.md", "Short names.")]
        {
            write(&memory.join(name), text);
        }
    }
    // A little file history, so the storage page has something to show.
    for i in 0..4 {
        write(&config.join("file-history").join(session_id(i)).join("v1"), &"x".repeat(40_000 * (i + 1)));
    }
    codex(&base.join(".codex"), now);
    copilot(&base.join(".copilot"), now);
    mailbox(&base.join(".claude-mailbox"), now);
    extension(&base.join("extensions"), now);
    config
}

/// When the demo started.
static STARTED: OnceLock<std::time::Instant> = OnceLock::new();

/// How the demo's GPG key timer setup stands: GnuPG there, and (switched on) the key unlocked.
/// A made-up newer release than `current` (the next minor version), so the demo shows
/// where a newer release appears: its page is the project's list of releases.
pub fn release(current: &str) -> Option<crate::update::Release> {
    let (major, minor, _) = crate::update::version(current)?;
    let url = format!("{}/releases", crate::update::REPO_URL);
    Some(crate::update::Release { version: format!("{major}.{}.0", minor + 1), url })
}

pub fn gpg_check(on: bool) -> crate::gpg::Check {
    use crate::gpg::Check;
    if on { Check::Ready { running: true, cached: true } } else { Check::Found { git: true, gpg: true } }
}

/// How the demo's `glab` and `gh` stand: both there, and logged in once
/// they're asked (`asked`: merge and pull requests are on).
/// A made-up token of Trayward's for gitlab.example.com, and gh's own login for
/// github.com.
pub fn tools(asked: bool) -> crate::forge::Tools {
    use crate::forge::{Host, Tool, Tools};
    let expires = crate::os::now_ms() / 1000 + 200 * 86_400;
    let tool = |name: &str, version: &str, host: &str, token: bool| Tool {
        found: true,
        // Where it's installed on this system.
        path: Some(crate::os::system::program_path(name)),
        version: asked.then(|| version.to_string()),
        hosts: if asked {
            vec![Host { name: host.to_string(), ok: true, token, expires: token.then_some(expires) }]
        } else {
            Vec::new()
        },
    };
    Tools {
        glab: tool("glab", "glab 1.52.0", "gitlab.example.com", true),
        gh: tool("gh", "gh version 2.70.0", "github.com", false),
        asked,
        locked: false,
    }
}

/// Made-up merge requests for the demo's projects (no GitLab or GitHub is
/// asked): one pipeline running, one failed, one passed; the running one
/// passes about a minute after the demo started.
pub fn forge(folders: &[String]) -> crate::forge::Snapshot {
    use crate::forge::{Branch, Change, Checks, Forge, Snapshot, State};
    let passed_by_now = STARTED.get().is_some_and(|t| t.elapsed().as_secs() > 70);
    // And a pull request on GitHub is merged a minute later (forge is asked every minute).
    let merged_by_now = STARTED.get().is_some_and(|t| t.elapsed().as_secs() > 125);
    // When the demo started (unix seconds): its pipelines' times go by it.
    let started = crate::os::now_ms() / 1000 - STARTED.get().map_or(0, |t| t.elapsed().as_secs() as i64);
    let mr = |number: u64, project: &str, title: &str, checks: Option<Checks>, draft: bool| Change {
        forge: Forge::GitLab,
        number,
        title: title.into(),
        url: format!("https://gitlab.example.com/acme/{project}/-/merge_requests/{number}"),
        project: format!("acme/{project}"),
        state: State::Open,
        draft,
        checks,
        // Its pipeline: running since the demo started; passed, 70 s later (!42); the others over before.
        checks_at: match (checks, number) {
            (Some(Checks::Running), _) => started,
            (_, 42) => started + 70,
            (_, 17) => started - 3 * 3600,
            _ => started - 40 * 60,
        },
        updated: 0,
        branch: format!("feat/{project}-{number}"),
    };
    let shop = mr(
        42,
        "shop",
        "Checkout flow redesign",
        Some(if passed_by_now { Checks::Passed } else { Checks::Running }),
        false,
    );
    let api = mr(39, "api", "Fix the flaky login test", Some(Checks::Failed), false);
    let infra = mr(17, "infra", "Move CI to GitHub Actions", Some(Checks::Passed), false);
    let mine = vec![shop.clone(), api.clone(), infra.clone()];
    let mut snap = Snapshot { sessions: Default::default(), mine, tools: tools(true), answers: 0 };
    snap.mine.push(Change {
        forge: Forge::GitHub,
        number: 12,
        title: "Add a dark mode".into(),
        url: "https://github.com/acme/dashboard/pull/12".into(),
        project: "acme/dashboard".into(),
        state: if merged_by_now { State::Merged } else { State::Open },
        draft: !merged_by_now,
        checks: None,
        checks_at: 0,
        updated: 0,
        branch: "feat/dark-mode".into(),
    });
    for folder in folders {
        let project = Path::new(folder).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let branch = |name: &str, change: Option<&Change>, checks| Branch {
            name: name.into(),
            change: change.cloned(),
            checks: change.and_then(|c| c.checks).or(checks),
            checks_at: change.map_or(started - 5 * 3600, |c| c.checks_at),
        };
        let b = match project.as_str() {
            "shop" => branch("feat/checkout-redesign", Some(&shop), None),
            "api" => branch("fix/flaky-login", Some(&api), None),
            "infra" => branch("ci/github-actions", Some(&infra), None),
            "docs" => branch("main", None, Some(Checks::Passed)),
            _ => continue,
        };
        snap.sessions.insert(folder.clone(), b);
    }
    // Like the real one: only requests in a project a session works in.
    let names: Vec<String> = folders
        .iter()
        .filter_map(|f| Path::new(f).file_name().map(|n| format!("acme/{}", n.to_string_lossy())))
        .collect();
    let projects: Vec<&str> = names.iter().map(String::as_str).collect();
    snap.mine.retain(|c| crate::forge::in_projects(c, &projects));
    snap
}

/// The demo's Codex folder (next to its `.claude`).
pub fn codex_dir() -> Option<PathBuf> {
    Some(dir()?.parent()?.join(".codex"))
}

/// The demo's session mailbox (next to its `.claude`).
pub fn mailbox_dir() -> Option<PathBuf> {
    Some(dir()?.parent()?.join(".claude-mailbox"))
}

/// The demo's folder of the user's own extensions, with one made-up extension.
pub fn extensions_dir() -> Option<PathBuf> {
    Some(dir()?.parent()?.join("extensions"))
}

/// A made-up extension of the user's: a backup under way.
fn extension(dir: &Path, now: i64) {
    let file = json!({
        "version": 1,
        "id": "nas-backup",
        "label": "Backup",
        "description": "Nightly backup of the NAS",
        "tooltip": [
            {"label": "Backup", "type": "progress", "value": 64},
            {"label": "Next run", "type": "time", "value": rfc3339(now + 7 * HOUR + 20 * MINUTE)},
        ],
        "flyout": [
            {"label": "Photos", "type": "progress", "value": 64, "text": "412 of 640 GB"},
            {"label": "Documents", "type": "text", "value": "Done", "state": "ok"},
            {"label": "Started", "type": "time", "value": rfc3339(now - 48 * MINUTE)},
        ],
        "options": [
            {"id": "when", "label": "When", "description": "When the backup runs", "type": "choice",
             "default": "night", "choices": [
                {"value": "night", "label": "Every night"},
                {"value": "week", "label": "Once a week"},
                {"value": "never", "label": "By hand only"},
             ]},
            {"id": "videos", "label": "Videos too", "description": "They take most of the time", "type": "switch",
             "default": true},
        ],
        "stale_after": 3600,
    });
    write(&dir.join("backup.json"), &file.to_string());
}

/// A session mailbox: two messages waiting for the shop's session, one for
/// the API's, and some handled.
fn mailbox(root: &Path, now: i64) {
    let at = |t: i64| crate::timefmt::rfc3339(t);
    let stamp = |t: i64| {
        let s: String = at(t).chars().filter(char::is_ascii_alphanumeric).collect();
        // 20261114T090000Z → 20261114T0900Z
        format!("{}Z", s.get(..13).unwrap_or(&s))
    };
    let message = |inbox: &str, done: bool, from: &str, topic: &str, ago: i64| {
        let t = now - ago;
        let folder = if done { root.join(inbox).join("done") } else { root.join(inbox) };
        let text = format!("From: {from} (wsl)\nTo: {inbox}\nDate: {}\n\nA made-up message.\n", at(t));
        let path = folder.join(format!("{}-{from}-{topic}.md", stamp(t)));
        write(&path, &text);
        // "Last handled" reads a handled file's time: an hour after it came.
        if done {
            if let Ok(file) = std::fs::File::options().write(true).open(&path) {
                let _ = file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs((t + HOUR) as u64));
            }
        }
    };
    write(&root.join("README.md"), "# The demo's mailbox\n");
    message("shop", false, "infra", "staging-database-moved", 25 * MINUTE);
    message("shop", false, "api", "new-order-endpoint", 6 * MINUTE);
    message("api", false, "infra", "certificate-renewal", 2 * HOUR);
    message("api", true, "shop", "cart-totals-question", DAY);
    message("docs", true, "api", "changelog-for-v2", 2 * DAY);
    message("infra", true, "shop", "ports-for-the-preview", 3 * DAY);
}

/// The demo's Copilot folder (next to its `.claude`).
pub fn copilot_dir() -> Option<PathBuf> {
    Some(dir()?.parent()?.join(".copilot"))
}

/// A Copilot session that asks the user something.
fn copilot(home: &Path, now: i64) {
    let id = "c0b1107a-0000-4000-8000-00000000c0b1";
    let start = now - 6 * MINUTE;
    let cwd = work("docs");
    let event = |kind: &str, data: Value, t: i64| json!({"type": kind, "data": data, "id": "demo", "timestamp": crate::timefmt::rfc3339(t), "parentId": null});
    let lines = [
        event("session.start", json!({"sessionId": id, "producer": "copilot-agent", "context": {"cwd": cwd}}), start),
        event("user.message", json!({"content": "Update the install guide for the new CLI"}), start + 5),
        event("assistant.turn_start", json!({"turnId": "0"}), start + 5),
        event(
            "session.usage_record",
            json!({"usage": {"model": "gpt-5.5", "modelDisplayName": "GPT-5.5", "inputTokens": 31_125, "cost": 1.0}}),
            start + 20,
        ),
        event("tool.execution_start", json!({"toolCallId": "call_1", "toolName": "ask_user"}), now - 2 * MINUTE),
    ];
    let dir = home.join("session-state").join(id);
    let text: Vec<String> = lines.iter().map(Value::to_string).collect();
    write(&dir.join("events.jsonl"), &(text.join("\n") + "\n"));
    write(&dir.join("workspace.yaml"), &format!("cwd: {cwd}\nid: {id}\nname: Update the install guide\n"));
    // A process of the demo holds it (see `win::process_alive`).
    write(&dir.join(format!("inuse.{}.lock", PID_BASE + 900)), &(PID_BASE + 900).to_string());
}

/// Copilot's monthly limit on a Pro plan.
pub fn copilot_quota(now: i64) -> crate::copilot::Quota {
    crate::copilot::Quota {
        kind: crate::copilot::Kind::Premium,
        limit: crate::usage::Limit { used: 25.0, resets_at: Some(now + 17 * DAY) },
        remaining: 225.0,
        entitlement: 300.0,
        plan: Some("Pro".into()),
        at: now,
    }
}

/// Two Codex sessions: one done a few minutes ago, one running a command; with the limits of a ChatGPT Plus plan.
fn codex(home: &Path, now: i64) {
    let limits = json!({
        "primary": {"used_percent": 18.0, "window_minutes": 300, "resets_at": now + 3 * HOUR + 20 * MINUTE},
        "secondary": {"used_percent": CODEX_USED, "window_minutes": 10080, "resets_at": now + CODEX_RESETS_IN},
        "plan_type": "plus",
    });
    let sessions = [
        ("0199c0de-0000-7000-8000-00000000c0d1", "payments", "Add retries to the payment webhook", 3 * MINUTE, true),
        ("0199c0de-0000-7000-8000-00000000c0d2", "api", "Run the new database migration", MINUTE, false),
    ];
    for (id, project, prompt, ago, done) in sessions {
        let end = now - ago;
        let start = end - 4 * MINUTE;
        let cwd = work(project);
        let at = |t: i64| crate::timefmt::rfc3339(t);
        let mut lines = vec![
            json!({"timestamp": at(start), "type": "session_meta", "payload": {"id": id, "timestamp": at(start), "cwd": cwd, "originator": "codex_cli_rs", "cli_version": "0.63.0"}}),
            json!({"timestamp": at(start), "type": "turn_context", "payload": {"cwd": cwd, "model": "gpt-5.5-codex"}}),
            json!({"timestamp": at(start + 2), "type": "event_msg", "payload": {"type": "user_message", "message": prompt}}),
            json!({"timestamp": at(end - 30), "type": "event_msg", "payload": {"type": "token_count", "info": {"last_token_usage": {"input_tokens": 48_210, "cached_input_tokens": 41_300, "output_tokens": 6_840, "reasoning_output_tokens": 1_900}}, "rate_limits": limits}}),
        ];
        lines.push(if done {
            json!({"timestamp": at(end), "type": "event_msg", "payload": {"type": "agent_message", "message": "Done: retries with backoff, and a test."}})
        } else {
            json!({"timestamp": at(end), "type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"npm\",\"run\",\"migrate\"]}", "call_id": "call_1"}})
        });
        let day = at(start);
        let part = |range: std::ops::Range<usize>| day.get(range).unwrap_or_default();
        let (y, m, d) = (part(0..4), part(5..7), part(8..10));
        let path = home
            .join("sessions")
            .join(y)
            .join(m)
            .join(d)
            .join(format!("rollout-{}-{id}.jsonl", part(0..19).replace(':', "-")));
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        write(&path, &(text.join("\n") + "\n"));
        // The status comes from when the file last changed.
        if let Ok(f) = std::fs::File::options().write(true).open(&path) {
            let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(end as u64));
        }
    }
}

/// Moves sessions along like real work: two finish shortly after start,
/// after the quiet start-up seconds, so they announce themselves (bubble, sound).
fn direct(config: &Path) {
    std::thread::sleep(std::time::Duration::from_secs(12));
    let now_ms = crate::os::now_ms();
    for (i, spec) in SPECS.iter().enumerate() {
        if spec.open == Some("busy") && !spec.agent_running {
            write(
                &config.join("sessions").join(format!("{}.json", PID_BASE + i as u32)),
                &session_entry(i, &session_id(i), &work(PROJECTS[spec.project].folder), "idle", now_ms),
            );
        }
    }
}

/// How often the first session's turn goes on while its live view is open, and how far.
const STREAM_EVERY: std::time::Duration = std::time::Duration::from_millis(2_500);
const STREAM_STEPS: u64 = 600;

/// The first session ("Checkout flow redesign", working) goes on while its live view
/// is open: a line every few seconds is added to its transcript, so the view moves.
#[derive(Default)]
pub struct Stream {
    last: Option<std::time::Instant>,
}

/// How far the first session's turn has gone: it goes on from there when its live view
/// opens again (lines with the ids of earlier ones would be taken for repeats).
static STREAMED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Stream {
    /// Adds the next line to the transcript at `path` when it's time, if it's the first
    /// session's (`id`).
    pub fn step(&mut self, id: &str, path: &Path) {
        use std::sync::atomic::Ordering::Relaxed;
        let due = self.last.is_none_or(|t| t.elapsed() >= STREAM_EVERY);
        let step = STREAMED.load(Relaxed);
        if id != session_id(0) || step >= STREAM_STEPS || !due {
            return;
        }
        self.last = Some(std::time::Instant::now());
        let cwd = work(PROJECTS[SPECS[0].project].folder);
        let line = stream_line(step, id, &cwd, crate::os::now_ms() / 1000);
        if let Ok(mut file) = std::fs::File::options().append(true).open(path) {
            use std::io::Write;
            let _ = file.write_all((line.to_string() + "\n").as_bytes());
        }
        STREAMED.store(step + 1, Relaxed);
    }
}

/// The end of the first session's turn in the live view: a reply with Markdown of every
/// kind the view formats (a heading, lists, code, a table, a quote, a link, an image).
const DONE_REPLY: &str = "## The checkout button stays put

All **12 checkout tests** pass, and the button stays where it is while the total loads:

1. `.summary` keeps a minimum height
2. The total fades in instead of ~~jumping~~ resizing
   - [x] mobile
   - [x] desktop

```css
.summary {
  min-height: 4.5rem;
}
```

| Test | Result |
|---|---|
| checkout | 12 passed |
| cart | 4 passed |

> The layout shift is gone on every screen size.

More in [the checkout notes](https://example.com/docs/checkout). ![The checkout on a phone](https://example.com/checkout.png)";

/// The first session's turn, line by line: it looks at the checkout, a test fails, it
/// fixes the layout, the tests pass, and the next prompt starts it over.
fn stream_line(step: u64, id: &str, cwd: &str, now: i64) -> Value {
    const BEATS: u64 = 12;
    let (round, beat) = (step / BEATS, step % BEATS);
    let file = |name: &str| in_folder(cwd, name);
    let tool_id = |n: u64| format!("toolu_demo_live{round}_{n}");
    let reply = |n: u64, content: Value| {
        json!({
            "type": "assistant",
            "message": {
                "id": format!("msg_demo_live{round}_{n}"),
                "model": "claude-opus-5-5",
                "usage": {"input_tokens": 4, "cache_read_input_tokens": 160_000 + step * 1_500,
                          "cache_creation_input_tokens": 1_200, "output_tokens": 320},
                "content": [content]
            },
            "promptCacheRequested": "1h"
        })
    };
    let result = |n: u64, text: String, error: bool| {
        json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": tool_id(n), "content": text, "is_error": error}
        ]}})
    };
    let text = |t: &str| json!({"type": "text", "text": t});
    let tool =
        |n: u64, name: &str, input: Value| json!({"type": "tool_use", "id": tool_id(n), "name": name, "input": input});
    let test = json!({"command": "npx playwright test checkout", "description": "Run the checkout tests"});
    let css = file("src/styles/checkout.css");
    let mut line = match beat {
        0 => reply(0, text("While the agent looks for the totals, I'll check why the checkout button jumps.")),
        1 => reply(0, tool(1, "Read", json!({"file_path": file("src/checkout/Cart.tsx")}))),
        2 => result(
            1,
            "     1\timport { useCart } from './useCart';\n     2\timport { Summary } from './Summary';".into(),
            false,
        ),
        3 => reply(3, tool(3, "Bash", test.clone())),
        4 => result(3, "Exit code 1\n1 failed: checkout › the button stays in place on mobile".into(), true),
        5 => reply(
            5,
            text(
                "The **summary** grows when the total loads and pushes the button down. I'll give `.summary` a fixed height.",
            ),
        ),
        6 => reply(
            5,
            tool(
                6,
                "Edit",
                json!({"file_path": css, "old_string": "min-height: 0;", "new_string": "min-height: 4.5rem;"}),
            ),
        ),
        7 => result(6, format!("The file {css} has been updated successfully."), false),
        8 => reply(8, tool(8, "Bash", test)),
        9 => result(8, "12 passed (8.4s)".into(), false),
        // In Markdown, as replies often are: the live view shows it formatted.
        10 => reply(10, text(DONE_REPLY)),
        _ => {
            let prompts = PROJECTS[SPECS[0].project].prompts;
            let prompt = prompts.get(round as usize % prompts.len()).copied().unwrap_or("go on");
            json!({"type": "user", "uuid": format!("demo-live-{round}"), "message": {"role": "user", "content": prompt}})
        }
    };
    line["timestamp"] = json!(rfc3339(now));
    line["sessionId"] = json!(id);
    line["cwd"] = json!(cwd);
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demo's newer release: the next minor version, and a page the app would open.
    #[test]
    fn makes_up_a_newer_release() {
        let r = release("0.4.2").unwrap();
        assert_eq!(r.version, "0.5.0");
        assert!(crate::update::still_newer(&r, "0.4.2"));
        assert!(release("not a version").is_none());
    }

    /// The first session's stream: read as Claude Code's lines, a turn of replies, calls
    /// and their results, then the next prompt; only that session's transcript grows.
    #[test]
    fn the_first_session_goes_on_while_it_is_watched() {
        use crate::live::What;
        let mut feed = crate::live::Feed::default();
        let id = session_id(0);
        for step in 0..14 {
            feed.line(&stream_line(step, &id, "C:\\demo\\shop", 1_794_406_200 + step as i64).to_string());
        }
        let kinds: Vec<&str> = feed
            .entries()
            .map(|e| match &e.what {
                What::Prompt(_) => "prompt",
                What::Reply(_) => "reply",
                What::Call { result: Some(d), .. } if d.error => "failed",
                What::Call { result: Some(_), .. } => "ok",
                What::Call { result: None, .. } => "running",
            })
            .collect();
        assert_eq!(kinds, ["reply", "ok", "failed", "reply", "ok", "ok", "reply", "prompt", "reply", "running"]);
        // The statistics read it as replies too.
        let mut stats = crate::stats::Stats::default();
        stats.line(&stream_line(0, &id, "C:\\demo\\shop", 1_794_406_200).to_string());
        assert_eq!(stats.replies.len(), 1);
        // Another session's transcript is left alone; the first one's gets a line per few seconds.
        let path = std::env::temp_dir().join(format!("trayward-demo-stream-{}.jsonl", std::process::id()));
        std::fs::write(&path, "").unwrap();
        let mut s = Stream::default();
        s.step(&session_id(1), &path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        s.step(&id, &path);
        s.step(&id, &path);
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn transcripts_read_back() {
        let now = 1_794_406_200;
        let mut rng = Rng(1);
        let lines = transcript(&mut rng, &SPECS[3], &session_id(3), "C:\\demo\\infra", now, 0);
        let mut stats = crate::stats::Stats::default();
        for l in &lines {
            stats.line(l);
        }
        assert_eq!(stats.title.as_deref(), Some("Move CI to GitHub Actions"));
        assert_eq!(stats.prompts.len(), SPECS[3].turns);
        assert!(stats.replies.len() > SPECS[3].turns);
        // The last line is a tool result, a few seconds after the last reply.
        let last = stats.last_at.unwrap();
        assert!((now - SPECS[3].ended_ago - last).abs() < 60);
        let h = history(now);
        assert!(h.iter().any(|s| s.used == WEEKLY_USED));
    }

    #[test]
    fn every_session_reads_back() {
        let now = 1_794_406_200;
        let mut rng = Rng(7);
        for (i, spec) in SPECS.iter().enumerate() {
            // Two hours off UTC: the closed ones move out of the night.
            let lines = transcript(&mut rng, spec, &session_id(i), "C:\\demo\\p", now, 2 * HOUR);
            let mut stats = crate::stats::Stats::default();
            for l in &lines {
                stats.line(l);
            }
            assert_eq!(stats.title.as_deref(), Some(spec.title), "{}", spec.title);
            assert_eq!(stats.prompts.len(), spec.turns, "{}", spec.title);
            let last = stats.last_at.unwrap();
            assert!(last <= now - spec.ended_ago + 60, "{}", spec.title);
            // A nearly full context gets compacted only now and then; the others never fill up.
            assert!(lines.iter().all(|l| serde_json::from_str::<Value>(l).is_ok()));
        }
    }

    #[test]
    fn moves_work_out_of_the_night() {
        let midnight = 1_794_355_200; // 2026-11-11T00:00:00Z
        assert_eq!(daytime(midnight + 12 * HOUR, 0), midnight + 12 * HOUR);
        // 03:00 goes back to before 01:00, the evening before.
        assert_eq!(daytime(midnight + 3 * HOUR, 0), midnight - HOUR);
        assert!(daytime(midnight + 3 * HOUR, 10 * HOUR) == midnight + 3 * HOUR);
    }

    #[test]
    fn the_random_numbers_stay_in_their_range() {
        let mut rng = Rng(3);
        for _ in 0..200 {
            assert!((5..=9).contains(&rng.range(5, 9)));
            assert_eq!(rng.range(4, 4), 4);
        }
        assert!(!(0..50).any(|_| rng.chance(0)));
        assert!((0..50).all(|_| rng.chance(100)));
        assert!(["a", "b"].contains(rng.pick(&["a", "b"])));
    }

    #[test]
    fn plans_and_limits() {
        // One test switches the plan: the others leave it alone.
        assert_eq!(plan(), "Max");
        let now = 1_794_406_200;
        let u = usage(now);
        assert_eq!(u.five_hour.map(|l| l.used), Some(31.0));
        assert_eq!(u.weekly.map(|l| l.resets_at), Some(Some(now + WEEKLY_RESETS_IN)));
        assert_eq!(u.fable.map(|f| f.share), Some(Some(50.0)));
        set_plan(1);
        assert_eq!(plan(), "Ultra");
        assert!(usage(now).five_hour.is_none());
        set_plan(99);
        assert_eq!(plan(), "Ultra");
        set_plan(0);
        assert_eq!(plan(), "Max");
        // Not started in the tests: no demo folders.
        assert!(!active() && dir().is_none());
        assert!(codex_dir().is_none() && mailbox_dir().is_none() && extensions_dir().is_none());
        assert!(copilot_dir().is_none());
        let q = copilot_quota(now);
        assert_eq!((q.remaining, q.entitlement, q.plan.as_deref()), (225.0, 300.0, Some("Pro")));
    }

    #[test]
    fn gpg_and_the_forges() {
        use crate::forge::{Checks, State};
        use crate::gpg::Check;
        assert_eq!(gpg_check(true), Check::Ready { running: true, cached: true });
        assert_eq!(gpg_check(false), Check::Found { git: true, gpg: true });
        let off = tools(false);
        assert!(!off.asked && off.glab.found && off.glab.version.is_none() && off.gh.hosts.is_empty());
        let on = tools(true);
        assert_eq!(on.glab.version.as_deref(), Some("glab 1.52.0"));
        assert!(on.glab.hosts[0].token && on.glab.hosts[0].expires.is_some());
        assert!(!on.gh.hosts[0].token && on.gh.hosts[0].expires.is_none());

        let folders: Vec<String> = ["shop", "api", "infra", "docs", "payments"]
            .iter()
            .map(|p| Path::new("C:\\demo\\projects").join(p).display().to_string())
            .collect();
        let snap = forge(&folders);
        // Not started: the running pipeline still runs, the pull request is still open.
        let shop = &snap.sessions[&folders[0]];
        assert_eq!((shop.name.as_str(), shop.checks), ("feat/checkout-redesign", Some(Checks::Running)));
        assert_eq!(snap.sessions[&folders[1]].checks, Some(Checks::Failed));
        assert_eq!(snap.sessions[&folders[3]].change, None);
        assert_eq!(snap.sessions[&folders[3]].checks, Some(Checks::Passed));
        assert!(!snap.sessions.contains_key(&folders[4]));
        // The dashboard has no session: its pull request isn't listed.
        assert_eq!(snap.mine.len(), 3);
        assert!(snap.mine.iter().all(|c| c.state == State::Open && c.project != "acme/dashboard"));
        let mut all = folders.clone();
        all.push(Path::new("C:\\demo\\projects").join("dashboard").display().to_string());
        let pr = forge(&all).mine.into_iter().find(|c| c.project == "acme/dashboard").unwrap();
        assert!(pr.draft && pr.reference() == "#12");
        assert!(forge(&[]).mine.is_empty());
    }

    #[test]
    fn writes_a_whole_demo_folder() {
        let base = std::env::temp_dir().join(format!("trayward-demo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        // Now, as the file times of Codex's sessions and the mailbox are set from it.
        let now = crate::os::now_ms() / 1000;
        let config = generate(&base, now, 0);
        assert_eq!(config, base.join(".claude"));

        // Claude Code's session list: the open sessions, in its format.
        let listed: Vec<Value> = std::fs::read_dir(config.join("sessions"))
            .unwrap()
            .flatten()
            .map(|e| serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap())
            .collect();
        assert_eq!(listed.len(), SPECS.iter().filter(|s| s.open.is_some()).count());
        assert!(listed.iter().all(|v| v["pid"].as_u64().is_some_and(|p| p >= u64::from(PID_BASE))));
        assert!(listed.iter().any(|v| v["status"] == "waiting"));
        assert!(config.join("ide").read_dir().unwrap().count() > 0);

        // Nothing in it says where it really is (with the user's name): what's read from it shows.
        let real = base.display().to_string().replace('\\', "\\\\");
        let mut folders = vec![base.clone()];
        while let Some(folder) = folders.pop() {
            for e in std::fs::read_dir(&folder).unwrap().flatten() {
                if e.path().is_dir() {
                    folders.push(e.path());
                } else {
                    let text = std::fs::read_to_string(e.path()).unwrap();
                    assert!(!text.contains(&real) && !text.contains("trayward-demo"), "{}", e.path().display());
                }
            }
        }
        assert_eq!(shown_in(Some(&base), &config), Path::new(PLACES.1).join(".claude").display().to_string());
        assert_eq!(shown_in(Some(&base), Path::new("elsewhere")), "elsewhere");
        // A project's window title is read from where its folder really is.
        assert_eq!(disk_in(Some(&base), Path::new(&work("shop"))), base.join("projects").join("shop"));
        assert_eq!(disk_in(None, Path::new("elsewhere")), Path::new("elsewhere"));

        // A transcript per session, each in its project's folder.
        let mut transcripts = 0;
        for dir in std::fs::read_dir(config.join("projects")).unwrap().flatten() {
            for f in std::fs::read_dir(dir.path()).unwrap().flatten() {
                if f.path().extension().is_some_and(|x| x == "jsonl") {
                    transcripts += 1;
                    let text = std::fs::read_to_string(f.path()).unwrap();
                    let mut stats = crate::stats::Stats::default();
                    text.lines().for_each(|l| stats.line(l));
                    assert!(stats.title.is_some());
                }
            }
        }
        assert_eq!(transcripts, SPECS.len());
        let shop = config.join("projects").join(project_folder(&work("shop")));
        let agents = shop.join(session_id(0)).join("subagents");
        assert_eq!(std::fs::read_dir(&agents).unwrap().count(), 6);
        let meta: Value =
            serde_json::from_slice(&std::fs::read(agents.join("agent-demo2.meta.json")).unwrap()).unwrap();
        assert!(meta["finished"].is_null() && meta["agentType"] == "fork");
        assert!(shop.join("memory").join("MEMORY.md").is_file());
        assert!(config.join("file-history").join(session_id(3)).join("v1").is_file());
        let title = std::fs::read_to_string(base.join("projects").join("shop").join(".vscode").join("settings.json"));
        assert!(title.unwrap().contains("Shop | ${activeEditorShort}"));

        // Codex: one done, one at work; with the Plus plan's limits.
        let snap = crate::codex::Reader::default().read(&base.join(".codex"), now);
        assert_eq!(snap.plan.as_deref(), Some("Plus"));
        assert_eq!(snap.limits.and_then(|l| l.weekly).map(|w| w.used), Some(41.0));
        let states: Vec<_> = snap.sessions.iter().map(|s| (s.project(), s.status)).collect();
        assert!(states.contains(&("payments", crate::sessions::Status::Done)), "{states:?}");
        assert!(states.contains(&("api", crate::sessions::Status::Working)), "{states:?}");

        // Copilot: a question to the user, while the demo's process holds the session.
        let held = |pid: u32, _: i64| pid == PID_BASE + 900;
        let copilot = crate::copilot::Reader::default().read(&base.join(".copilot"), now, held);
        assert_eq!(copilot.len(), 1);
        assert_eq!(copilot[0].status, crate::sessions::Status::NeedsInput);
        assert_eq!(copilot[0].title, "Update the install guide");
        assert_eq!(copilot[0].model.as_deref(), Some("GPT-5.5"));

        // The mailbox: three unread, for the shop and the API; three handled.
        let mail = crate::mailbox::read(&base.join(".claude-mailbox"));
        assert_eq!(mail.unread(), 3);
        let shop = mail.inbox("shop").unwrap();
        assert_eq!((shop.unread_count, shop.unread[0].from.as_deref()), (2, Some("infra")));
        assert_eq!(shop.unread[0].topic, "staging database moved");
        let docs = mail.inbox("docs").unwrap();
        assert_eq!((docs.done, docs.last_done), (1, Some(now - 2 * DAY + HOUR)));

        // The extension reads as a valid one.
        let text = std::fs::read_to_string(base.join("extensions").join("backup.json")).unwrap();
        let ext = crate::extensions::parse(&text, now).unwrap();
        assert_eq!((ext.id.as_str(), ext.tooltip.len(), ext.flyout.len()), ("nas-backup", 2, 3));

        let _ = std::fs::remove_dir_all(&base);
    }
}
