//! What the web companion's page shows, as JSON: the status (limits and sessions, as the
//! flyout shows them) and a session's live view (its feed, replies and prompts as the
//! Markdown model of [`crate::rich`]). Pure functions from plain models: the app fills
//! the models from what it has (on the UI thread), a live feed is made into JSON on its
//! watch's thread ([`FeedJson`]).
//!
//! What goes out is only what the flyout and the live view show: names, states, limits,
//! the agent's words. Nothing loads or opens anything on the phone: an image is its alt
//! text, a link its text and its address as text.

use crate::live::{self, Done, Found, Snapshot, What};
use crate::rich::{self, Block, Doc, Kind, Marker, Span};
use crate::sessions::Status as State;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

/// The JSON's format: counted up when the page has to change with it.
pub const VERSION: u32 = 1;

/// Whose limits and sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
    Copilot,
}

impl Provider {
    pub fn key(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Copilot => "copilot",
        }
    }

    /// The agent's name, as a menu or a notification says it.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Codex => "Codex",
            Provider::Copilot => "Copilot",
        }
    }
}

/// One limit as the flyout shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LimitRow {
    /// Its name, in the app's language ("Weekly", "Premium requests · 225 of 300 left").
    pub label: String,
    /// Percent used now; `None` before the first reading.
    pub used: Option<f64>,
    /// When it resets (unix seconds).
    pub resets_at: Option<i64>,
    /// A line under it ("Up to 50% of your weekly limit").
    pub note: Option<String>,
    /// A 5-hour limit Trayward simulates (the plan has none).
    pub simulated: bool,
}

/// One provider's limits.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub provider: Provider,
    /// Its plan ("Max", "ChatGPT Plus").
    pub plan: Option<String>,
    /// When they were read, for Codex and Copilot (unix seconds).
    pub at: Option<i64>,
    pub rows: Vec<LimitRow>,
}

/// One session's row.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub provider: Provider,
    /// What it's about (its title), and where (the project, the VS Code window).
    pub title: String,
    pub project: String,
    pub state: State,
    /// Since when it's in that state (unix seconds).
    pub since: i64,
    /// What it waits for, while it needs the user (Claude Code's notification).
    pub waiting: Option<String>,
    /// Its model and tokens ("Opus 5.5 · 42k ctx").
    pub details: String,
    /// Has needed the user for long.
    pub urgent: bool,
    /// Subagents running, and background work it waits for.
    pub agents: usize,
    pub watching: Option<String>,
    /// When its prompt cache expires (unix seconds; Claude Code's and Codex's sessions).
    pub cache_until: Option<i64>,
    /// It has a live view on the page (a Claude Code or Codex session, its transcript read).
    pub live: bool,
    /// A phone may send it text: it runs in a terminal on this PC, and sending is on.
    pub terminal: bool,
}

/// What the status shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// When the limits were read (unix seconds), and why they couldn't be.
    pub updated_at: Option<i64>,
    pub error: Option<String>,
    pub limits: Vec<Limits>,
    pub sessions: Vec<Session>,
    /// How many sessions the user hid in the flyout.
    pub hidden: usize,
}

/// A limit's level, as the flyout colours it: from 80 % a warning, from 95 % critical.
pub fn level(used: f64) -> &'static str {
    if used >= 95.0 {
        "crit"
    } else if used >= 80.0 {
        "warn"
    } else {
        "normal"
    }
}

/// A session's state, for the page.
pub fn state_key(state: State) -> &'static str {
    match state {
        State::Working => "working",
        State::NeedsInput => "needs_you",
        State::Done => "done",
        State::Idle => "idle",
    }
}

/// One session as JSON (also the head of its live view).
pub fn session_json(s: &Session) -> Value {
    json!({
        "id": s.id,
        "provider": s.provider.key(),
        "title": s.title,
        "project": s.project,
        "state": state_key(s.state),
        "since": s.since,
        "waiting": s.waiting.as_ref().filter(|_| s.state == State::NeedsInput),
        "details": s.details,
        "urgent": s.urgent,
        "agents": s.agents,
        "watching": s.watching,
        "cache_until": s.cache_until,
        "live": s.live,
        "terminal": s.terminal,
    })
}

/// The status as JSON, without the time it's sent (`now`, added when it goes out) and
/// without the page's texts (the app adds them: they're its translations).
pub fn status_json(s: &Status) -> Value {
    let limits: Vec<Value> = s
        .limits
        .iter()
        .map(|l| {
            let rows: Vec<Value> = l
                .rows
                .iter()
                .map(|r| {
                    json!({
                        "label": r.label,
                        "used": r.used.map(|u| (u * 10.0).round() / 10.0),
                        "resets_at": r.resets_at,
                        "level": level(r.used.unwrap_or(0.0)),
                        "note": r.note,
                        "simulated": r.simulated,
                    })
                })
                .collect();
            json!({ "provider": l.provider.key(), "plan": l.plan, "at": l.at, "rows": rows })
        })
        .collect();
    json!({
        "version": VERSION,
        "updated_at": s.updated_at,
        "error": s.error,
        "limits": limits,
        "sessions": s.sessions.iter().map(session_json).collect::<Vec<_>>(),
        "hidden": s.hidden,
    })
}

/// A span as JSON: its text, and only the styles it has. An image is its alt text in
/// words ("[image: a chart]"), a link's address is text to show, never to follow.
fn span_json(s: &Span) -> Value {
    let mut o = Map::new();
    let text = if s.style.image && s.text != crate::i18n::t("[image]") {
        crate::i18n::f("[image: {0}]", &[&s.text])
    } else {
        s.text.clone()
    };
    o.insert("text".into(), text.into());
    for (key, on) in [
        ("strong", s.style.strong),
        ("em", s.style.emphasis),
        ("strike", s.style.strike),
        ("code", s.style.code),
        ("image", s.style.image),
    ] {
        if on {
            o.insert(key.into(), true.into());
        }
    }
    if let Some(link) = s.link.as_deref().filter(|l| !l.is_empty()) {
        o.insert("link".into(), link.into());
    }
    Value::Object(o)
}

fn spans_json(spans: &[Span]) -> Value {
    Value::Array(spans.iter().map(span_json).collect())
}

/// A block as JSON: its type and what it holds, how deep in lists and quotes it is.
fn block_json(b: &Block) -> Value {
    let mut o = match &b.kind {
        Kind::Text(spans) => json!({ "type": "text", "spans": spans_json(spans) }),
        Kind::Heading(level, spans) => json!({ "type": "heading", "level": level, "spans": spans_json(spans) }),
        Kind::Item(marker, spans) => {
            let mut item = json!({ "type": "item", "spans": spans_json(spans) });
            match marker {
                Marker::Bullet => item["marker"] = "bullet".into(),
                Marker::Number(n) => {
                    item["marker"] = "number".into();
                    item["number"] = (*n).into();
                }
                Marker::Task(done) => {
                    item["marker"] = "task".into();
                    item["done"] = (*done).into();
                }
            }
            item
        }
        Kind::Code { lang, text } => json!({ "type": "code", "lang": lang, "text": text }),
        Kind::Table(rows) => json!({ "type": "table", "rows": rows }),
        Kind::Rule => json!({ "type": "rule" }),
    };
    if b.indent > 0 {
        o["indent"] = b.indent.into();
    }
    if b.quote > 0 {
        o["quote"] = b.quote.into();
    }
    o
}

/// A document as JSON: its blocks.
pub fn doc_json(doc: &Doc) -> Value {
    json!({ "blocks": doc.blocks.iter().map(block_json).collect::<Vec<_>>() })
}

fn found_key(found: Found) -> &'static str {
    match found {
        Found::Looking => "looking",
        Found::Missing => "missing",
        Found::Read => "read",
    }
}

/// A live feed as JSON, the Markdown of each prompt and reply read once (by the entry's
/// number and text): kept by the watch's thread from one feed to the next.
#[derive(Default)]
pub struct FeedJson {
    docs: HashMap<u64, (String, Value)>,
}

impl FeedJson {
    /// The feed `snapshot` as JSON: how its transcript was found, whether entries were
    /// left out before, the entries, and the call the session would wait on.
    pub fn json(&mut self, snapshot: &Snapshot) -> Value {
        let mut docs = HashMap::with_capacity(self.docs.len());
        let entries: Vec<Value> = snapshot
            .entries
            .iter()
            .map(|e| {
                let mut entry = match &e.what {
                    What::Prompt(text) | What::Reply(text) => {
                        let doc = match self.docs.remove(&e.seq) {
                            Some((was, doc)) if was == *text => doc,
                            _ => doc_json(&rich::parse(text)),
                        };
                        docs.insert(e.seq, (text.clone(), doc.clone()));
                        let kind = if matches!(e.what, What::Prompt(_)) { "prompt" } else { "reply" };
                        json!({ "kind": kind, "doc": doc })
                    }
                    What::Call { tool, summary, result } => {
                        let (state, text) = match result {
                            Some(Done { error: true, text }) => ("error", text.as_str()),
                            Some(Done { error: false, text }) => ("ok", text.as_str()),
                            None => ("open", ""),
                        };
                        json!({ "kind": "call", "tool": tool, "summary": summary, "result": state, "text": text })
                    }
                };
                entry["seq"] = e.seq.into();
                entry["at"] = e.at.into();
                entry
            })
            .collect();
        self.docs = docs;
        json!({
            "found": found_key(snapshot.found),
            "earlier": snapshot.earlier,
            "entries": entries,
            "waiting_call": live::waiting_call(&snapshot.entries).map(|e| e.seq),
        })
    }
}

/// A live view as JSON: the session's head (its row in the status) with its feed, or
/// an empty one ("looking") while there's none yet.
pub fn live_json(head: &Value, feed: Option<&Value>, now: i64) -> Value {
    let mut out = Map::new();
    out.insert("version".into(), VERSION.into());
    out.insert("now".into(), now.into());
    if let Value::Object(head) = head {
        out.extend(head.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let empty = json!({ "found": "looking", "earlier": false, "entries": [], "waiting_call": null });
    if let Value::Object(feed) = feed.unwrap_or(&empty) {
        out.extend(feed.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_each_agent() {
        let named: Vec<(&str, &str)> =
            [Provider::Claude, Provider::Codex, Provider::Copilot].map(|p| (p.key(), p.name())).to_vec();
        assert_eq!(named, [("claude", "Claude Code"), ("codex", "Codex"), ("copilot", "Copilot")]);
    }
    use crate::live::Entry;

    fn session(id: &str, provider: Provider, state: State) -> Session {
        Session {
            id: id.into(),
            provider,
            title: "Fix the login".into(),
            project: "shop".into(),
            state,
            since: 1_800_000_000,
            waiting: Some("Claude needs your permission to use Bash".into()),
            details: "Opus 5.5 · 42k ctx".into(),
            urgent: false,
            agents: 0,
            watching: None,
            cache_until: (provider == Provider::Claude).then_some(1_800_003_600),
            live: provider == Provider::Claude,
            terminal: false,
        }
    }

    #[test]
    fn levels_follow_the_flyout() {
        assert_eq!(
            [level(0.0), level(79.9), level(80.0), level(94.9), level(95.0)],
            ["normal", "normal", "warn", "warn", "crit"]
        );
        let keys: Vec<_> = [State::Working, State::NeedsInput, State::Done, State::Idle].map(state_key).to_vec();
        assert_eq!(keys, ["working", "needs_you", "done", "idle"]);
    }

    #[test]
    fn the_status_has_limits_and_sessions() {
        let status = Status {
            updated_at: Some(1_799_999_000),
            error: None,
            limits: vec![
                Limits {
                    provider: Provider::Claude,
                    plan: Some("Max".into()),
                    at: None,
                    rows: vec![
                        LimitRow {
                            label: "Weekly".into(),
                            used: Some(42.46),
                            resets_at: Some(1_800_300_000),
                            ..LimitRow::default()
                        },
                        LimitRow {
                            label: "5-hour (simulated)".into(),
                            used: Some(96.0),
                            simulated: true,
                            ..LimitRow::default()
                        },
                    ],
                },
                Limits { provider: Provider::Codex, plan: None, at: Some(5), rows: vec![LimitRow::default()] },
            ],
            sessions: vec![
                session("a", Provider::Claude, State::NeedsInput),
                Session { waiting: Some("old".into()), ..session("b", Provider::Copilot, State::Working) },
            ],
            hidden: 2,
        };
        let json = status_json(&status);
        assert_eq!(
            json,
            json!({
                "version": 1,
                "updated_at": 1_799_999_000,
                "error": null,
                "limits": [
                    { "provider": "claude", "plan": "Max", "at": null, "rows": [
                        { "label": "Weekly", "used": 42.5, "resets_at": 1_800_300_000, "level": "normal",
                          "note": null, "simulated": false },
                        { "label": "5-hour (simulated)", "used": 96.0, "resets_at": null, "level": "crit",
                          "note": null, "simulated": true },
                    ]},
                    { "provider": "codex", "plan": null, "at": 5, "rows": [
                        { "label": "", "used": null, "resets_at": null, "level": "normal", "note": null,
                          "simulated": false },
                    ]},
                ],
                "sessions": [
                    { "id": "a", "provider": "claude", "title": "Fix the login", "project": "shop",
                      "state": "needs_you", "since": 1_800_000_000,
                      "waiting": "Claude needs your permission to use Bash", "details": "Opus 5.5 · 42k ctx",
                      "urgent": false, "agents": 0, "watching": null,
                      "cache_until": 1_800_003_600, "live": true, "terminal": false },
                    // What it waited for is gone once it works again.
                    { "id": "b", "provider": "copilot", "title": "Fix the login", "project": "shop",
                      "state": "working", "since": 1_800_000_000, "waiting": null,
                      "details": "Opus 5.5 · 42k ctx", "urgent": false, "agents": 0, "watching": null,
                      "cache_until": null, "live": false, "terminal": false },
                ],
                "hidden": 2,
            })
        );
    }

    fn doc(md: &str) -> Value {
        doc_json(&rich::parse(md))
    }

    #[test]
    fn markdown_becomes_blocks_and_spans() {
        crate::i18n::set(crate::i18n::Choice::English);
        let md = "# Title\n\nSome **bold**, *it*, ~~gone~~ and `code`.\n\n- one\n  - deeper\n3. three\n- [x] done\n\n> quoted\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n";
        let blocks = doc(md)["blocks"].clone();
        assert_eq!(blocks[0], json!({ "type": "heading", "level": 1, "spans": [{ "text": "Title" }] }));
        assert_eq!(
            blocks[1]["spans"],
            json!([
                { "text": "Some " },
                { "text": "bold", "strong": true },
                { "text": ", " },
                { "text": "it", "em": true },
                { "text": ", " },
                { "text": "gone", "strike": true },
                { "text": " and " },
                { "text": "code", "code": true },
                { "text": "." },
            ])
        );
        assert_eq!(blocks[2], json!({ "type": "item", "marker": "bullet", "spans": [{ "text": "one" }], "indent": 1 }));
        assert_eq!(blocks[3]["indent"], 2);
        assert_eq!((blocks[4]["marker"].clone(), blocks[4]["number"].clone()), (json!("number"), json!(3)));
        assert_eq!((blocks[5]["marker"].clone(), blocks[5]["done"].clone()), (json!("task"), json!(true)));
        assert_eq!(blocks[6], json!({ "type": "text", "spans": [{ "text": "quoted" }], "quote": 1 }));
        assert_eq!(blocks[7], json!({ "type": "code", "lang": "rust", "text": "fn main() {}" }));
        assert_eq!(blocks[8], json!({ "type": "table", "rows": [["a", "b"], ["1", "2"]] }));
        assert_eq!(blocks[9], json!({ "type": "rule" }));
        let task = doc("- [ ] open");
        assert_eq!(task["blocks"][0]["done"], false);
    }

    /// Nothing in a reply can make the page load or run anything: images are words,
    /// links their address as text, HTML is text.
    #[test]
    fn images_links_and_html_stay_text() {
        crate::i18n::set(crate::i18n::Choice::English);
        let spans = doc("![a chart](https://evil.example/x.png?leak) ![](y.png) [docs](javascript:alert(1)) <img src=x onerror=alert(1)>")["blocks"][0]["spans"].clone();
        let all = spans.to_string();
        assert!(!all.contains("evil.example") && !all.contains("y.png"), "{all}");
        assert!(spans.as_array().unwrap().contains(&json!({ "text": "[image: a chart]", "image": true })));
        assert!(spans.as_array().unwrap().contains(&json!({ "text": "[image]", "image": true })));
        assert!(spans.as_array().unwrap().contains(&json!({ "text": "docs", "link": "javascript:alert(1)" })));
        assert!(all.contains("<img src=x onerror=alert(1)>"), "as text: {all}");
        crate::i18n::set(crate::i18n::Choice::German);
        let german = doc("![Diagramm](x.png)")["blocks"][0]["spans"][0]["text"].clone();
        assert_eq!(german, "[Bild: Diagramm]");
        crate::i18n::set(crate::i18n::Choice::English);
    }

    fn entry(seq: u64, what: What) -> Entry {
        Entry { seq, at: Some(1_800_000_000 + seq as i64), what }
    }

    fn call(tool: &str, result: Option<(bool, &str)>) -> What {
        What::Call {
            tool: tool.into(),
            summary: "npm test".into(),
            result: result.map(|(error, text)| Done { error, text: text.into() }),
        }
    }

    #[test]
    fn a_feed_has_its_entries_and_what_it_waits_on() {
        let snapshot = Snapshot {
            entries: vec![
                entry(1, What::Prompt("Run **the** tests".into())),
                entry(2, What::Reply("On it.".into())),
                entry(3, call("Bash", Some((true, "1 failing")))),
                entry(4, call("Read", Some((false, "")))),
                entry(5, call("Bash", None)),
            ],
            earlier: true,
            found: Found::Read,
        };
        let mut feed = FeedJson::default();
        let json = feed.json(&snapshot);
        assert_eq!(json["found"], "read");
        assert_eq!(json["earlier"], true);
        assert_eq!(json["waiting_call"], 5);
        let entries = json["entries"].as_array().unwrap();
        assert_eq!(
            entries[0],
            json!({ "kind": "prompt", "doc": { "blocks": [{ "type": "text", "spans": [
                { "text": "Run " }, { "text": "the", "strong": true }, { "text": " tests" }
            ]}]}, "seq": 1, "at": 1_800_000_001 })
        );
        assert_eq!(entries[1]["kind"], "reply");
        assert_eq!(
            entries[2],
            json!({ "kind": "call", "tool": "Bash", "summary": "npm test", "result": "error", "text": "1 failing",
                    "seq": 3, "at": 1_800_000_003 })
        );
        assert_eq!((entries[3]["result"].clone(), entries[4]["result"].clone()), (json!("ok"), json!("open")));
        // Read again: the same; a reply that grew is read anew; gone entries are forgotten.
        assert_eq!(feed.json(&snapshot), json);
        let grown = Snapshot {
            entries: vec![entry(2, What::Reply("On it. *Done*.".into())), entry(6, What::Prompt("ok".into()))],
            earlier: false,
            found: Found::Read,
        };
        let json = feed.json(&grown);
        assert_eq!(json["entries"][0]["doc"]["blocks"][0]["spans"][1], json!({ "text": "Done", "em": true }));
        assert_eq!(json["waiting_call"], Value::Null);
        assert_eq!(feed.docs.len(), 2);
        let missing = feed.json(&Snapshot { found: Found::Missing, ..Snapshot::default() });
        assert_eq!(missing["found"], "missing");
        assert_eq!(feed.json(&Snapshot::default())["found"], "looking");
    }

    #[test]
    fn a_live_view_is_its_head_and_feed() {
        let head = session_json(&session("a", Provider::Claude, State::Working));
        let empty = live_json(&head, None, 7);
        assert_eq!(
            (empty["version"].clone(), empty["now"].clone(), empty["id"].clone(), empty["found"].clone()),
            (json!(1), json!(7), json!("a"), json!("looking"))
        );
        assert_eq!(empty["entries"], json!([]));
        let feed = json!({ "found": "read", "earlier": false, "entries": [{ "seq": 1 }], "waiting_call": null });
        let full = live_json(&head, Some(&feed), 8);
        assert_eq!((full["title"].clone(), full["entries"][0]["seq"].clone()), (json!("Fix the login"), json!(1)));
        // Not an object: only the version and the time.
        assert_eq!(live_json(&Value::Null, Some(&Value::Null), 9), json!({ "version": 1, "now": 9 }));
    }
}
