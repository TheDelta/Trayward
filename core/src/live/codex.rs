//! A Codex session's file as the live view's feed: the same entries as a Claude Code
//! transcript's. Newer files have each step as an item once it's done (`item_completed`: a prompt,
//! a reply, a command with its output, changed files, another tool); older ones the prompts and
//! replies as events. The model's own calls (`function_call`, `custom_tool_call`) say what runs
//! right now: such a call shows until its first item takes its place, or its output comes.

use super::{Done, Feed, SUMMARY_MAX, TEXT_MAX, What, clip, result_lines};
use crate::codex_stats::{
    DECLINED, PATCH, SHELL, WEB_SEARCH, exit_code, first_text, has_kind, local, mcp_name, output_text, script, start_of,
};
use crate::transcripts::once_key;
use serde_json::Value;

/// Calls that only wait for another one.
const WAITS: [&str; 3] = ["wait", "sleep", "write_stdin"];

/// The texts of a prompt's or a reply's content, joined.
fn texts(content: &Value) -> String {
    let parts = content.as_array().into_iter().flatten().filter_map(|c| c["text"].as_str());
    parts.map(str::trim).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// The files a patch as the model writes it changes.
fn patched(patch: &str) -> String {
    let file = |l: &str| {
        let l = l.trim_start_matches("*** ");
        ["Update File: ", "Add File: ", "Delete File: "].iter().find_map(|k| l.strip_prefix(k)).map(str::to_string)
    };
    patch.lines().filter_map(file).collect::<Vec<_>>().join("\n")
}

/// What one of the model's own calls runs: the tool and what it's about.
fn call_of(p: &Value) -> (String, String) {
    let name = p["name"].as_str().unwrap_or_default();
    if p["type"] == "local_shell_call" {
        return (SHELL.into(), script(&p["action"]["command"]));
    }
    // A custom tool's input is text as it is: a patch, or a script that runs other tools.
    if let Some(input) = p["input"].as_str() {
        let files = if name == PATCH { patched(input) } else { String::new() };
        return (name.into(), if files.is_empty() { input.to_string() } else { files });
    }
    let input = serde_json::from_str(p["arguments"].as_str().unwrap_or_default()).unwrap_or(Value::Null);
    match [&input["command"], &input["cmd"]].into_iter().find(|c| !c.is_null()) {
        Some(command) => (SHELL.into(), script(command)),
        None => (name.into(), first_text(&input)),
    }
}

impl Feed {
    /// Takes one line of a Codex session's file.
    pub fn codex_line(&mut self, line: &str) {
        const KINDS: [&str; 6] = [
            "\"item_completed\"",
            "\"user_message\"",
            "\"agent_message\"",
            "\"function_call",
            "\"custom_tool_call",
            "\"local_shell_call\"",
        ];
        if !has_kind(line, &KINDS) {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let at = v["timestamp"].as_str().and_then(crate::timefmt::parse_rfc3339);
        let p = &v["payload"];
        match (v["type"].as_str(), p["type"].as_str().unwrap_or_default()) {
            (Some("event_msg"), "item_completed") => self.codex_item(&p["item"], at),
            (Some("event_msg"), "user_message") => self.codex_said(p["message"].as_str(), at, What::Prompt),
            (Some("event_msg"), "agent_message") => self.codex_said(p["message"].as_str(), at, What::Reply),
            (Some("response_item"), "function_call_output" | "custom_tool_call_output") => self.codex_output(p),
            (Some("response_item"), "function_call" | "custom_tool_call" | "local_shell_call") => {
                self.codex_call(p, at);
            }
            _ => {}
        }
    }

    /// A prompt or a reply; one told twice in a row (as an event and as an item) counts once.
    fn codex_said(&mut self, text: Option<&str>, at: Option<i64>, what: fn(String) -> What) {
        let text = text.map(str::trim).filter(|t| !t.is_empty());
        let Some(what) = text.map(|t| what(clip(t, TEXT_MAX))) else { return };
        if self.entries.back().is_none_or(|e| e.what != what) {
            self.push(at, what);
        }
    }

    fn codex_call(&mut self, p: &Value, at: Option<i64>) {
        let id = p["call_id"].as_str().unwrap_or_default();
        let (tool, about) = call_of(p);
        if id.is_empty() || tool.is_empty() || WAITS.contains(&tool.as_str()) {
            return;
        }
        if self.seen.insert(once_key(b'c', id)) {
            let seq = self.push(at, codex_entry(&tool, &about, None));
            self.calls.insert(id.to_string(), seq);
        }
    }

    /// What came of one of the model's own calls, if no item told it.
    fn codex_output(&mut self, p: &Value) {
        let Some(seq) = p["call_id"].as_str().and_then(|id| self.calls.remove(id)) else { return };
        let (error, text) = match exit_code(&p["output"]) {
            Some((code, text)) => (code != 0, text),
            None => (false, output_text(&p["output"]).unwrap_or_default().to_string()),
        };
        self.codex_put(seq, |what| {
            if let What::Call { result, .. } = what {
                *result = Some(Done { error, text: result_lines(&text) });
            }
        });
    }

    fn codex_put(&mut self, seq: u64, change: impl FnOnce(&mut What)) {
        if let Some(e) = self.entries.iter_mut().rev().find(|e| e.seq == seq) {
            change(&mut e.what);
            self.changes += 1;
        }
        self.fit();
    }

    /// A step that's done, as [`crate::stats::Stats`] counts it.
    fn codex_item(&mut self, item: &Value, at: Option<i64>) {
        if item["id"].as_str().is_some_and(|id| !self.seen.insert(once_key(b'i', id))) {
            return;
        }
        let text = |k: &str| item[k].as_str().unwrap_or_default().to_string();
        let ok = || (false, String::new());
        let failed = |why: &Value| (true, why.as_str().unwrap_or("failed").to_string());
        let status = item["status"].as_str().unwrap_or_default();
        let declined = status == "declined";
        match item["type"].as_str().unwrap_or_default() {
            "UserMessage" => {
                let said = texts(&item["content"]);
                // A picture alone has no text, but it is a prompt.
                self.codex_said(Some(if said.is_empty() { "…" } else { &said }), at, What::Prompt);
            }
            "AgentMessage" => self.codex_said(Some(&texts(&item["content"])), at, What::Reply),
            "CommandExecution" => {
                let output = item["aggregated_output"].as_str().unwrap_or_default();
                let said = if declined { DECLINED } else { start_of(output) };
                let done = (declined || status == "failed", said.to_string());
                self.codex_step(at, SHELL, &script(&item["command"]), done);
            }
            "FileChange" => {
                for path in item["changes"].as_object().into_iter().flat_map(|c| c.keys()) {
                    let done = match status {
                        "declined" => (true, DECLINED.to_string()),
                        "failed" => failed(&item["stderr"]),
                        _ => ok(),
                    };
                    self.codex_step(at, PATCH, &local(path), done);
                }
            }
            "McpToolCall" => {
                let done = match status {
                    "failed" => failed(&item["error"]["message"]),
                    _ => (false, texts(&item["result"]["content"])),
                };
                self.codex_step(at, &mcp_name(&item["server"], &item["tool"]), &first_text(&item["arguments"]), done);
            }
            "DynamicToolCall" => {
                let done = if item["success"] == false { failed(&item["error"]) } else { ok() };
                self.codex_step(at, &text("tool"), &first_text(&item["arguments"]), done);
            }
            "CollabAgentToolCall" if item["tool"] == "spawn_agent" => {
                self.codex_step(at, "Agent", &text("prompt"), ok());
            }
            "WebSearch" => self.codex_step(at, WEB_SEARCH, &text("query"), ok()),
            "Extension" => match item["kind"].as_str() {
                Some("web.search") => self.codex_step(at, WEB_SEARCH, &text("query"), ok()),
                Some(kind) => self.codex_step(at, &kind.replace('.', "_"), "", ok()),
                None => {}
            },
            "ImageView" => self.codex_step(at, "view_image", &local(&text("path")), ok()),
            _ => {}
        }
    }

    /// A tool's step with what came of it: in the place of the call that ran it, if that still
    /// waits, else an entry of its own.
    fn codex_step(&mut self, at: Option<i64>, tool: &str, about: &str, (error, text): (bool, String)) {
        if tool.is_empty() {
            return;
        }
        let what = codex_entry(tool, about, Some(Done { error, text: result_lines(&text) }));
        let first = self.calls.iter().min_by_key(|(_, seq)| **seq).map(|(id, seq)| (id.clone(), *seq));
        match first {
            Some((id, seq)) => {
                self.calls.remove(&id);
                self.codex_put(seq, |old| *old = what);
            }
            None => {
                self.push(at, what);
            }
        }
    }
}

/// A call as the feed has it: its bidi controls and zero-width characters shown, so a command
/// reads as it runs.
fn codex_entry(tool: &str, about: &str, result: Option<Done>) -> What {
    let summary = clip(&crate::web::screen::marked(about.trim()), SUMMARY_MAX);
    What::Call { tool: clip(tool, 100), summary, result }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(kind: &str, payload: Value) -> String {
        json!({"timestamp": "2026-12-31T10:00:00.000Z", "type": kind, "payload": payload}).to_string()
    }

    fn item(item: Value) -> String {
        line("event_msg", json!({"type": "item_completed", "thread_id": "t1", "item": item}))
    }

    fn call(tool: &str, summary: &str, result: Option<(bool, &str)>) -> What {
        let result = result.map(|(error, text)| Done { error, text: text.into() });
        What::Call { tool: tool.into(), summary: summary.into(), result }
    }

    fn feed(lines: &[String]) -> Vec<What> {
        let mut feed = Feed::default();
        lines.iter().for_each(|l| feed.codex_line(l));
        feed.entries().map(|e| e.what.clone()).collect()
    }

    #[test]
    fn reads_every_kind_of_item() {
        let shell = ["pwsh", "-Command", "npm test"];
        let whats = feed(&[
            item(json!({"type": "UserMessage", "id": "1", "content": [{"type": "text", "text": "Fix it"}]})),
            item(json!({"type": "UserMessage", "id": "2", "content": [{"type": "image"}]})),
            item(json!({"type": "Reasoning", "id": "3"})),
            item(json!({"type": "AgentMessage", "id": "4", "content": [{"text": "On it."}, {"text": "First:"}]})),
            item(json!({"type": "CommandExecution", "id": "5", "command": shell, "status": "completed",
                        "aggregated_output": "ok\n\n42 passed"})),
            // The same step again.
            item(json!({"type": "CommandExecution", "id": "5", "command": shell, "status": "completed"})),
            item(json!({"type": "CommandExecution", "id": "6", "command": "ls", "status": "failed",
                        "aggregated_output": "no"})),
            item(json!({"type": "CommandExecution", "id": "7", "command": "rm x", "status": "declined"})),
            item(json!({"type": "FileChange", "id": "8", "status": "completed",
                        "changes": {"/a/b.rs": {}, "file:///a/c%20d.rs": {}}})),
            item(json!({"type": "FileChange", "id": "9", "status": "failed", "stderr": "gone", "changes": {"/x": {}}})),
            item(json!({"type": "FileChange", "id": "10", "status": "declined", "changes": {"/y": {}}})),
            item(json!({"type": "McpToolCall", "id": "11", "server": "docs", "tool": "find", "status": "completed",
                        "arguments": {"q": "tray"}, "result": {"content": [{"text": "one"}]}})),
            item(json!({"type": "McpToolCall", "id": "12", "server": "docs", "tool": "find", "status": "failed",
                        "error": {"message": "offline"}})),
            item(json!({"type": "DynamicToolCall", "id": "13", "tool": "deploy", "arguments": {"to": "dev"}})),
            item(json!({"type": "DynamicToolCall", "id": "14", "tool": "deploy", "success": false})),
            item(json!({"type": "CollabAgentToolCall", "id": "15", "tool": "spawn_agent", "prompt": "Look"})),
            item(json!({"type": "WebSearch", "id": "16", "query": "rust"})),
            item(json!({"type": "Extension", "id": "17", "kind": "web.search", "query": "tray"})),
            item(json!({"type": "Extension", "id": "18", "kind": "clock.now"})),
            item(json!({"type": "ImageView", "id": "19", "path": "/a/shot.png"})),
            item(json!({"type": "Extension", "id": "20"})),
            item(json!({"type": "DynamicToolCall", "id": "21"})),
            item(json!({"type": "Newer", "id": "22"})),
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\"".into(),
        ]);
        let ok = Some((false, ""));
        let expected = [
            What::Prompt("Fix it".into()),
            What::Prompt("…".into()),
            What::Reply("On it.\n\nFirst:".into()),
            call("shell", "npm test", Some((false, "ok\n42 passed"))),
            call("shell", "ls", Some((true, "no"))),
            call("shell", "rm x", Some((true, "declined"))),
            call("apply_patch", "/a/b.rs", ok),
            call("apply_patch", "/a/c d.rs", ok),
            call("apply_patch", "/x", Some((true, "gone"))),
            call("apply_patch", "/y", Some((true, "declined"))),
            call("mcp__docs__find", "tray", Some((false, "one"))),
            call("mcp__docs__find", "", Some((true, "offline"))),
            call("deploy", "dev", ok),
            call("deploy", "", Some((true, "failed"))),
            call("Agent", "Look", ok),
            call("web_search", "rust", ok),
            call("web_search", "tray", ok),
            call("clock_now", "", ok),
            call("view_image", "/a/shot.png", ok),
        ];
        assert_eq!(whats, expected);
    }

    /// What runs shows at once; its first item takes its place, and its output isn't shown again.
    #[test]
    fn a_running_call_becomes_its_step() {
        let run = |id: &str, input: &str| {
            line("response_item", json!({"type": "custom_tool_call", "name": "exec", "call_id": id, "input": input}))
        };
        let out = |id: &str, text: &str| {
            line("response_item", json!({"type": "custom_tool_call_output", "call_id": id, "output": text}))
        };
        let mut lines = vec![run("c1", "run(tests)")];
        assert_eq!(feed(&lines), [call("exec", "run(tests)", None)]);
        let step = |id: &str| {
            item(json!({"type": "CommandExecution", "id": id, "command": "npm test", "status": "completed",
                        "aggregated_output": "ok"}))
        };
        lines.extend([step("1"), step("2"), out("c1", "ok ok")]);
        let ran = call("shell", "npm test", Some((false, "ok")));
        assert_eq!(feed(&lines), [ran.clone(), ran.clone()]);
        // Waiting for one isn't a step; a call without items has its own output.
        let wait = json!({"type": "function_call", "name": "wait", "call_id": "w", "arguments": "{}"});
        lines.extend([line("response_item", wait), out("w", "x"), run("c2", "1 + 1"), out("c2", "2")]);
        assert_eq!(feed(&lines), [ran.clone(), ran, call("exec", "1 + 1", Some((false, "2")))]);
    }

    #[test]
    fn reads_an_older_file() {
        let of = |payload: Value| line("response_item", payload);
        let said = |kind: &str, text: &str| line("event_msg", json!({"type": kind, "message": text}));
        let whats = feed(&[
            said("user_message", " Fix it "),
            said("user_message", "Fix it"),
            said("agent_message", ""),
            of(json!({"type": "function_call", "name": "shell", "call_id": "a",
                      "arguments": r#"{"command":["bash","-lc","ls"]}"#})),
            of(json!({"type": "function_call_output", "call_id": "a",
                      "output": r#"{"output":"no such file","metadata":{"exit_code":2}}"#})),
            of(
                json!({"type": "function_call", "name": "exec_command", "call_id": "b", "arguments": r#"{"cmd":"pwd"}"#}),
            ),
            of(json!({"type": "function_call_output", "call_id": "b", "output": [{"text": "/home/me"}]})),
            of(json!({"type": "custom_tool_call", "name": "apply_patch", "call_id": "c",
                      "input": "*** Begin Patch\n*** Update File: a.rs\n@@\n*** Add File: b.rs\n*** End Patch"})),
            of(json!({"type": "local_shell_call", "call_id": "d", "action": {"command": ["git", "status"]}})),
            of(json!({"type": "function_call", "name": "update_plan", "call_id": "e", "arguments": "cut"})),
            of(json!({"type": "function_call", "name": "x"})),
            said("agent_message", "Done."),
        ]);
        let expected = [
            What::Prompt("Fix it".into()),
            call("shell", "ls", Some((true, "no such file"))),
            call("shell", "pwd", Some((false, "/home/me"))),
            call("apply_patch", "a.rs\nb.rs", None),
            call("shell", "git status", None),
            call("update_plan", "", None),
            What::Reply("Done.".into()),
        ];
        assert_eq!(whats, expected);
    }

    /// The session files on this PC, as numbers only: `--ignored --nocapture`.
    #[test]
    #[ignore = "reads the Codex sessions of who runs it"]
    fn reads_the_real_ones() {
        crate::codex_stats::set_on(true);
        for (_, path) in crate::codex_stats::files() {
            let started = std::time::Instant::now();
            let text = std::fs::read_to_string(&path).unwrap();
            let mut feed = Feed::default();
            text.lines().for_each(|l| feed.codex_line(l));
            let (mut prompts, mut replies, mut calls, mut open) = (0, 0, 0, 0);
            for e in feed.entries() {
                match &e.what {
                    What::Prompt(_) => prompts += 1,
                    What::Reply(_) => replies += 1,
                    What::Call { result: Some(_), .. } => calls += 1,
                    What::Call { .. } => open += 1,
                }
            }
            println!("{prompts} prompts, {replies} replies, {calls} calls, {open} open, {:?}", started.elapsed());
        }
    }
}
