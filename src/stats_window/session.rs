//! One session's page: its numbers, charts, agents and setup, and the command that
//! resumes it.

use crate::i18n::{self, f, t};
use crate::setup::{Part, Setup};
use crate::stats::{self, Activity, HOUR, Period, SessionData, Turn};
use crate::theme::Color;
use crate::timefmt;
use crate::transcripts::tokens;
use std::collections::BTreeMap;
use windows::core::Result;

use super::lists::storage_row;
use super::overview::{models_card, summary_tiles};
use super::ui::{
    Bar, Ui, activity_lines, bucket_title, columns, duration, failures_card, header, list_card_h, local_path, num,
    plural, rows_card, tile, turns_card, when,
};
use super::{Action, CHART_H, CHECK, COPY, EYE, FOLDER, Filter, GAP, Page, View, W, X0, memo};

/// `text` as one word of a command to paste into a shell: in single quotes,
/// where a shell expands nothing (in double quotes, a folder called `$(…)` would
/// run). A quote in it is written the shell's way: doubled for PowerShell, closed
/// and escaped for the shell in a WSL distribution (`wsl`). A word of plain characters stays as it is.
/// The command that continues session `id` in its folder `cwd`: for PowerShell, or
/// for a WSL session's shell there (`wsl`).
fn resume_command(id: &str, cwd: &str, wsl: bool) -> String {
    // PowerShell's `cd` reads `[ ]` as wildcards, quoted or not: such a folder by its
    // literal path. (Quoted, a Linux shell doesn't.)
    let cd = if !wsl && cwd.contains(['[', ']']) { "cd -LiteralPath" } else { "cd" };
    let word = |text: &str| shell_word(text, wsl);
    match id.strip_prefix(crate::copilot::ID_PREFIX) {
        Some(id) => format!("{cd} {}; copilot --resume {}", word(cwd), word(id)),
        None => format!("{cd} {}; claude --resume {}", word(cwd), word(id)),
    }
}

fn shell_word(text: &str, wsl: bool) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c) || (!wsl && (c == ':' || c == '\\'));
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_string();
    }
    let mut out = String::from("'");
    for c in text.chars() {
        match c {
            '\'' if wsl => out.push_str(r"'\''"),
            // PowerShell reads the typographic quotes as quotes too.
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' if !wsl => {
                out.push(c);
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

pub(super) fn session_page(ui: &Ui, v: &View, d: &SessionData, y: f32) -> Result<f32> {
    let pal = ui.pal;
    let s = &d.stats;
    let sum = &d.summary;
    let entry = v.m.sessions.iter().find(|e| e.id == d.id);
    let title = s.title.clone().or(entry.map(|e| e.title.clone())).unwrap_or_else(|| s.display_title());
    let mut sub = Vec::new();
    match (entry, &s.cwd) {
        (Some(e), _) if !e.workspace.is_empty() => sub.push(e.workspace.clone()),
        (_, Some(cwd)) => sub.push(stats::project_name(cwd)),
        _ => {}
    }
    if let Some(distro) = &d.distro {
        sub.push(format!("WSL {distro}"));
    }
    if let Some(m) = s.main_model() {
        sub.push(m);
    }
    if let (Some(first), Some(last)) = (s.first_at, s.last_at) {
        sub.push(f("started {0}", &[&when(first, v.m.now)]));
        sub.push(f("active over {0}", &[&duration(last - first)]));
    }
    // Folder buttons right of the title, and the command that continues the session.
    let mut right = X0 + W;
    // Kept statistics: the transcript is gone, so it can't be resumed.
    if d.kept {
        sub.push(t("transcript deleted, statistics kept").to_string());
    }
    if let Some(cwd) = s.cwd.as_ref().filter(|_| !d.kept) {
        let resume = resume_command(&d.id, cwd, d.distro.is_some());
        let done = v.copied == Some(resume.as_str());
        let (glyph, label) = if done { (CHECK, t("Copied")) } else { (COPY, t("Resume command")) };
        right -= ui.button(right, y + 2.0, glyph, label, Action::Copy(resume))? + 8.0;
    }
    // The live view of a Claude Code session that runs (one the flyout lists), while that's
    // on; Copilot's have none.
    if v.m.live && entry.is_some() && !d.kept && !d.id.starts_with(crate::copilot::ID_PREFIX) {
        right -= ui.button(right, y + 2.0, EYE, t("Live view"), Action::Live(d.id.clone()))? + 8.0;
    }
    if let Some(dir) = d.transcript.parent().filter(|_| !d.kept) {
        right -= ui.button(right, y + 2.0, FOLDER, t("Transcripts"), Action::Open(dir.to_path_buf()))? + 8.0;
    }
    if let Some(cwd) = &s.cwd {
        let project = Action::Open(local_path(cwd, d.distro.as_ref()));
        right -= ui.button(right, y + 2.0, FOLDER, t("Project"), project)? + 8.0;
    }
    let mut y = header(ui, y, right - X0 - 12.0, &title, &sub.join(" · "))?;
    let id = Some(d.id.clone());
    let calls = |filter: Filter| Some(Action::Go(Page::Calls { session: id.clone(), period: Period::All, filter }));
    let files = Some(Action::Go(Page::Files { session: id.clone(), period: Period::All }));
    let compactions = tile(num(sum.compactions.into()), "compactions")
        .tip(t("Times the conversation was summarised to make room in the context.").into());
    y = summary_tiles(ui, y, sum, None, &calls, files.clone(), (None, Some(compactions)))?;

    let (left_w, right_x, right_w) = columns();
    // Context size over time; drops are compactions.
    let peak = d.context.iter().map(|c| c.1).max().unwrap_or(0);
    let window = s.replies.last().and_then(|r| s.model(r)).and_then(crate::transcripts::context_window);
    let note = match window {
        Some(w) => f("peak {0} of {1}", &[&tokens(peak), &tokens(w)]),
        None => f("peak {0}", &[&tokens(peak)]),
    };
    let cy = ui.card(X0, y, left_w, CHART_H, t("Context size"), &note, None)?;
    let (first, last) = (s.first_at.unwrap_or(0), s.last_at.unwrap_or(1));
    let points: Vec<(i64, f64)> = d.context.iter().map(|&(t, v)| (t, v as f64)).collect();
    let ch = y + CHART_H - cy - 26.0;
    let now = v.m.now;
    ui.area_chart(X0 + 16.0, cy, left_w - 32.0, ch, &points, (first, last), peak as f64 * 1.1, pal.accent, &|t, v| {
        (when(t, now), vec![f("{0} tokens of context", &[&tokens(v as u64)])])
    });
    if let Some(c) = ui.c {
        let a = ui.text(&when(first, now), 11.0, false, None)?;
        let b = ui.text(&when(last, now), 11.0, false, None)?;
        c.text(&a, X0 + 16.0, cy + ch + 6.0, pal.text_dim);
        c.text(&b, X0 + left_w - 16.0 - b.width, cy + ch + 6.0, pal.text_dim);
    }
    token_mix(ui, right_x, y, right_w, sum)?;
    y += CHART_H + GAP;

    // Which models wrote it, and what its subagents did, summed up.
    let agents = agent_rows(d);
    let h = (68.0 + d.models.len().clamp(1, 7) as f32 * 30.0).max(54.0 + agents.len().max(1) as f32 * 26.0);
    models_card(ui, X0, y, left_w, h, &d.models)?;
    rows_card(ui, (right_x, y, right_w, h), t("Agents"), t("This session started none."), &agents)?;
    y += h + GAP;

    // The subagents it started.
    if !d.agents.is_empty() {
        y = agent_map(ui, v, d, &title, y)? + GAP;
    }

    // What the session started with.
    starting_card(ui, X0, y, left_w, &s.setup, s.starting_context())?;
    let mut rows = if s.setup.known { setup_rows(&s.setup) } else { Vec::new() };
    if let Some(n) = d.memory_files {
        rows.push((t("Memory files"), f("{0} in this project", &[&n])));
    }
    setup_card(ui, right_x, y, right_w, "", &rows)?;
    y += CHART_H + GAP;

    // Worked out once per data, not for every frame.
    let tallies = memo(&("session", &d.id), || session_tallies(s));
    // Activity per hour (active hours only).
    let hours: Vec<(&i64, &Activity)> = tallies.hourly.iter().collect();
    let shown = hours.get(hours.len().saturating_sub(36)..).unwrap_or_default();
    let cy = ui.card(
        X0,
        y,
        left_w,
        CHART_H,
        t("Tokens written per hour"),
        &plural(hours.len() as u64, "{0} active hour", "{0} active hours"),
        None,
    )?;
    let bars: Vec<Bar> = shown
        .iter()
        .enumerate()
        .map(|(i, (t, a))| Bar {
            label: if i % 4 == 0 || shown.len() <= 8 { timefmt::local_time(**t, false) } else { String::new() },
            value: a.output as f64,
            title: bucket_title(**t, HOUR),
            lines: activity_lines(a),
        })
        .collect();
    ui.bars(X0 + 16.0, cy, left_w - 32.0, y + CHART_H - cy - 12.0, &bars, None)?;
    let tools = &tallies.tools;
    let cy = ui.card(right_x, y, right_w, CHART_H, t("Tools"), "", calls(Filter::All).map(|a| (t("All calls"), a)))?;
    ui.ranked(
        right_x + 16.0,
        cy,
        right_w - 32.0,
        tools,
        8,
        |v| format!("{v:.0}"),
        |name| {
            Some(Action::Go(Page::Calls {
                session: id.clone(),
                period: Period::All,
                filter: Filter::Tool(name.into()),
            }))
        },
    )?;
    y += CHART_H + GAP;

    // Disk usage and files.
    let rows = d.storage.len();
    let h = list_card_h(rows + 1).max(list_card_h(8));
    let total: u64 = d.storage.iter().map(|u| u.size.bytes).sum();
    let cy = ui.card(X0, y, left_w, h, t("Storage"), &f("{0} on disk", &[&stats::bytes(total)]), None)?;
    let mut ry = cy;
    for u in &d.storage {
        let action = if u.dir { Action::Open(u.path.clone()) } else { Action::Reveal(u.path.clone()) };
        storage_row(ui, X0 + 8.0, ry - 3.0, left_w - 16.0, &crate::i18n::tr(&u.label), "", u.size, total, action)?;
        ry += 26.0;
    }
    let changed = &tallies.changed;
    let items: Vec<(String, f64)> = changed.iter().map(|(n, v, _)| (n.clone(), *v)).collect();
    let cy = ui.card(right_x, y, right_w, h, t("Files changed"), "", files.map(|a| (t("All files"), a)))?;
    let distro = d.distro.clone();
    ui.ranked(
        right_x + 16.0,
        cy,
        right_w - 32.0,
        &items,
        ((h - 48.0) / 22.0) as usize,
        |v| format!("{v:.0}×"),
        |name| {
            changed.iter().find(|(n, _, _)| n == name).map(|(_, _, p)| Action::Reveal(local_path(p, distro.as_ref())))
        },
    )?;
    y += h + GAP;

    // The longest turns and the most frequent failures.
    let rows: Vec<(&Turn, Option<(&str, &str)>)> =
        tallies.turns.iter().filter(|t| t.secs > 0).map(|t| (t, None)).collect();
    y = turns_card(ui, v, y, &rows)?;
    let failures = &tallies.failures;
    let page = |filter: Filter| Page::Calls { session: Some(d.id.clone()), period: Period::All, filter };
    y = failures_card(ui, v, y, failures, &page)?;
    Ok(y - GAP)
}

/// Names with how often each comes, the most frequent first: `fork ×5 · Explore ×2`.
pub(super) fn counted<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut by: Vec<(&str, u32)> = Vec::new();
    for name in names.filter(|n| !n.is_empty()) {
        match by.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => by.push((name, 1)),
        }
    }
    by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let parts: Vec<String> = by
        .iter()
        .map(|(name, count)| if *count > 1 { format!("{name} ×{count}") } else { (*name).to_string() })
        .collect();
    parts.join(" · ")
}

/// What a session's subagents did, summed up, as rows of a card: how many, of which
/// types, on which models, how long they ran, what they wrote. None for a session without.
pub(super) fn agent_rows(d: &SessionData) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if !d.agents.is_empty() {
        let running = d.agents.iter().filter(|a| a.running).count();
        let mut started = num(d.agents.len() as u64);
        if running > 0 {
            started = format!("{started} · {}", f("{0} running", &[&running]));
        }
        rows.push((t("Started"), started));
        rows.push((t("Types"), counted(d.agents.iter().map(|a| a.kind.as_str()))));
        rows.push((t("Models"), counted(d.agents.iter().filter_map(|a| a.model.as_deref()))));
        // Each from its first reply to its last; agents that ran side by side count each.
        let ran: Vec<i64> = d.agents.iter().filter_map(|a| Some((a.last_at? - a.first_at?).max(0))).collect();
        rows.push((t("Ran for"), f("{0} in total", &[&duration(ran.iter().sum())])));
        rows.push((t("Longest"), duration(ran.iter().copied().max().unwrap_or(0))));
        rows.retain(|(_, value)| !value.is_empty());
    }
    // A kept session has its agents' replies, not the agents themselves.
    if d.summary.agent_output > 0 {
        rows.push((t("Tokens written"), tokens(d.summary.agent_output)));
        rows.push((t("API value"), stats::dollars(d.summary.agent_cost)));
    }
    rows
}

/// What a session's page shows besides its sums, worked out from its transcript's numbers.
pub(super) struct SessionTallies {
    /// Activity per hour, the active hours only.
    hourly: BTreeMap<i64, Activity>,
    /// Calls per tool, most first.
    pub(super) tools: Vec<(String, f64)>,
    /// Files changed: shown name, edits, path; most edited first.
    pub(super) changed: Vec<(String, f64, String)>,
    /// The five longest turns.
    pub(super) turns: Vec<Turn>,
    /// The five most frequent failures.
    pub(super) failures: Vec<stats::Failure>,
}

pub(super) fn session_tallies(s: &stats::Stats) -> SessionTallies {
    let mut hourly: BTreeMap<i64, Activity> = BTreeMap::new();
    let hour = |t: i64| t - t.rem_euclid(HOUR);
    for p in &s.prompts {
        hourly.entry(hour(p.at)).or_default().prompts += 1;
    }
    for r in &s.replies {
        let a = hourly.entry(hour(r.at)).or_default();
        a.replies += 1;
        a.output += r.tokens.output;
        a.cost += s.reply_cost(r);
    }
    for c in &s.calls {
        let a = hourly.entry(hour(c.at)).or_default();
        a.tool_calls += 1;
        a.errors += u32::from(c.error.is_some() && !c.declined());
    }
    let mut tools: Vec<(String, f64)> = Vec::new();
    for c in &s.calls {
        match tools.iter_mut().find(|(k, _)| *k == c.tool) {
            Some((_, n)) => *n += 1.0,
            None => tools.push((c.tool.clone(), 1.0)),
        }
    }
    tools.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut edits: Vec<(String, f64)> = Vec::new();
    // Edits that went through: one that failed or was declined changed nothing.
    for c in s.calls.iter().filter(|c| c.edits() && c.error.is_none()) {
        if let Some(p) = &c.path {
            // One file, however its path was written (C:\a.rs, c:/a.rs).
            let same = |k: &String| k.replace('\\', "/").eq_ignore_ascii_case(&p.replace('\\', "/"));
            match edits.iter_mut().find(|(k, _)| same(k)) {
                Some((_, n)) => *n += 1.0,
                None => edits.push((p.clone(), 1.0)),
            }
        }
    }
    let paths: Vec<&str> = edits.iter().map(|(p, _)| p.as_str()).collect();
    let names = distinct_names(&paths);
    let mut changed: Vec<(String, f64, String)> =
        names.into_iter().zip(&edits).map(|(name, (path, n))| (name, *n, path.clone())).collect();
    changed.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut turns = s.turns();
    turns.sort_by_key(|t| std::cmp::Reverse(t.secs));
    turns.truncate(5);
    let mut failures = stats::failures(s.calls.iter());
    failures.truncate(5);
    SessionTallies { hourly, tools, changed, turns, failures }
}

/// A name to show for each path: the file's name, with as many folders in
/// front as it takes to tell files of the same name apart (`ui/mod.rs`,
/// `core/mod.rs`). A click finds the file by this name.
fn distinct_names(paths: &[&str]) -> Vec<String> {
    let parts: Vec<Vec<&str>> =
        paths.iter().map(|p| p.split(['/', '\\']).filter(|s| !s.is_empty()).collect()).collect();
    let name =
        |parts: &[&str], depth: usize| parts.get(parts.len().saturating_sub(depth)..).unwrap_or_default().join("/");
    let mut depth = vec![1usize; paths.len()];
    loop {
        let names: Vec<String> = parts.iter().zip(&depth).map(|(p, d)| name(p, *d)).collect();
        let mut grew = false;
        for i in 0..names.len() {
            let twin = names.iter().enumerate().any(|(j, n)| j != i && *n == names[i]);
            if twin && depth[i] < parts[i].len() {
                depth[i] += 1;
                grew = true;
            }
        }
        if !grew {
            return names;
        }
    }
}

/// Most subagents the map shows.
const MAP_AGENTS: usize = 12;

/// The session and the subagents it started, as a tree: the session on the
/// left, one box per agent on the right (a blue dot while it runs); hover a
/// box for its numbers. Returns where the card ends.
fn agent_map(ui: &Ui, v: &View, d: &SessionData, title: &str, y: f32) -> Result<f32> {
    let pal = ui.pal;
    let s = &d.stats;
    let running = d.agents.iter().filter(|a| a.running).count();
    let mut note = plural(d.agents.len() as u64, "{0} agent", "{0} agents");
    if running > 0 {
        note = format!("{note} · {}", f("{0} running", &[&running]));
    }
    // The first few, or all of them (the page scrolls).
    let all = v.order.all_agents || d.agents.len() <= MAP_AGENTS;
    let shown = d.agents.get(..if all { d.agents.len() } else { MAP_AGENTS }).unwrap_or(d.agents.as_slice());
    let (node_h, node_gap) = (42.0, 6.0);
    let rows_h = shown.len() as f32 * (node_h + node_gap) - node_gap;
    let more = d.agents.len() - shown.len();
    let h = 12.0 + 18.0 + 10.0 + rows_h + if more > 0 { 28.0 } else { 0.0 } + 16.0;
    let link = match (more > 0, d.agents.len() > MAP_AGENTS) {
        (true, _) => Some((t("Show all"), Action::AllAgents(true))),
        (false, true) => Some((t("Show fewer"), Action::AllAgents(false))),
        _ => None,
    };
    let top = ui.card(X0, y, W, h, t("Agent map"), &note, link)?;
    let (lx, lw) = (X0 + 16.0, W * 0.38);
    let (cx, cw) = (X0 + W * 0.5, W * 0.5 - 16.0);
    let mid_of = |i: usize| top + i as f32 * (node_h + node_gap) + node_h / 2.0;
    let main_y = (mid_of(0) + mid_of(shown.len() - 1)) / 2.0 - node_h / 2.0;
    let now = v.m.now;

    // A box: dot, a bold first line and a dim second line. Returns whether it's hovered.
    let node = |x: f32, y: f32, w: f32, dot: Color, first: &str, second: &str| -> Result<bool> {
        let hovered = ui.hit(x, y, w, node_h, Action::Hover, format!("{first}, {second}"));
        let Some(c) = ui.c else { return Ok(hovered) };
        c.fill_round_rect(x, y, w, node_h, 6.0, if hovered { pal.card_hover } else { pal.window });
        c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, node_h - 1.0, 6.0, 1.0, pal.stroke);
        c.fill_circle(x + 14.0, y + 13.0, 3.5, dot);
        let a = ui.text(first, 12.5, true, Some(w - 36.0))?;
        let b = ui.text(second, 11.0, false, Some(w - 36.0))?;
        c.text(&a, x + 26.0, y + 5.0, pal.text);
        c.text(&b, x + 26.0, y + 7.0 + a.height, pal.text_dim);
        Ok(hovered)
    };

    // The connecting lines first, under the boxes.
    if let Some(c) = ui.c {
        let line = pal.text_dim.with_alpha(0.35);
        let jx = (lx + lw + cx) / 2.0;
        c.fill_rect(lx + lw, main_y + node_h / 2.0, jx - lx - lw, 1.0, line);
        c.fill_rect(jx, mid_of(0), 1.0, mid_of(shown.len() - 1) - mid_of(0) + 1.0, line);
        for i in 0..shown.len() {
            c.fill_rect(jx, mid_of(i), cx - jx, 1.0, line);
        }
    }

    let model = s.main_model().unwrap_or_default();
    let context = d.context.last().map_or(0, |c| c.1);
    let main_line = f("{0} · {1} in context", &[&model, &tokens(context)]);
    node(lx, main_y, lw, pal.idle, title, &main_line)?;

    for (i, a) in shown.iter().enumerate() {
        let secs = a.last_at.zip(a.first_at).map_or(0, |(l, f)| l - f);
        let line = f("{0} · {1} written · {2} calls", &[&duration(secs), &tokens(a.output), &a.tool_calls]);
        let dot = if a.running { pal.working } else { pal.idle };
        let y = mid_of(i) - node_h / 2.0;
        if node(cx, y, cw, dot, &a.description, &line)? {
            let mut lines = Vec::new();
            if !a.kind.is_empty() {
                lines.push(f("Type: {0}", &[&a.kind]));
            }
            if let Some(m) = &a.model {
                lines.push(f("Model: {0}", &[m]));
            }
            lines.push(f("{0} tokens written, {1} in context at the end", &[&tokens(a.output), &tokens(a.context)]));
            lines.push(f("{0} tool calls, {1} failed", &[&a.tool_calls, &a.errors]));
            lines.push(f("API value: {0}", &[&stats::dollars(a.cost)]));
            if let Some(start) = a.first_at {
                lines.push(f("Started {0}, ran {1}", &[&when(start, now), &duration(secs)]));
            }
            lines.push(if a.running { t("Still running").to_string() } else { t("Finished").to_string() });
            ui.tip(cx + cw / 2.0, y, a.description.clone(), lines);
        }
    }
    if more > 0 {
        // A link under the last box that shows the rest.
        let n = ui.text(&f("Show {0} more", &[&more]), 12.0, false, None)?;
        let (lx, ly) = (cx, top + rows_h + 8.0);
        let name = f("Show {0} more", &[&more]);
        let hovered = ui.hit(lx - 6.0, ly - 4.0, n.width + 12.0, n.height + 8.0, Action::AllAgents(true), name);
        if let Some(c) = ui.c {
            if hovered {
                c.fill_round_rect(lx - 6.0, ly - 4.0, n.width + 12.0, n.height + 8.0, 5.0, pal.row_hover);
            }
            c.text(&n, lx, ly, if hovered { pal.text } else { pal.accent });
        }
    }
    Ok(y + h)
}

/// What a session loads, as rows for [`setup_card`].
pub(super) fn setup_rows(s: &Setup) -> Vec<(&'static str, String)> {
    let mcp = if s.mcp_tools > 0 {
        f("{0} · {1} tools", &[&s.mcp_servers, &s.mcp_tools])
    } else {
        num(s.mcp_servers.into())
    };
    vec![
        (t("Skills"), num(s.skills.into())),
        (t("MCP servers"), mcp),
        (t("Agent types"), num(s.agents.into())),
        (t("Instruction files"), num(s.instruction_files.into())),
        (t("Memory index"), if s.memory { t("loaded") } else { t("not loaded") }.to_string()),
    ]
}

/// The "Setup" card: what is loaded, one row each.
pub(super) fn setup_card(ui: &Ui, x: f32, y: f32, w: f32, note: &str, rows: &[(&str, String)]) -> Result<()> {
    let cy = ui.card(x, y, w, CHART_H, t("Setup"), note, None)?;
    let Some(c) = ui.c else { return Ok(()) };
    if rows.is_empty() {
        let n = ui.text(t("Not in this transcript."), 12.0, false, None)?;
        c.text(&n, x + 16.0, cy, ui.pal.text_dim);
        return Ok(());
    }
    let mut ly = cy;
    for (label, value) in rows {
        let l = ui.text(label, 12.0, false, None)?;
        let v = ui.text(value, 12.0, true, Some(w * 0.55))?;
        c.text(&l, x + 16.0, ly, ui.pal.text_dim);
        c.text(&v, x + w - 16.0 - v.width, ly, ui.pal.text);
        ly += 26.0;
    }
    Ok(())
}

/// The starting context split into its parts: estimates of what the
/// transcript lists, and the rest of the first reply's context.
fn starting_card(ui: &Ui, x: f32, y: f32, w: f32, setup: &Setup, context: Option<u64>) -> Result<()> {
    let pal = ui.pal;
    let note = context.map_or(String::new(), |c| f("{0} before the first reply", &[&tokens(c)]));
    let cy = ui.card(x, y, w, CHART_H, t("Starting context"), &note, None)?;
    let parts = setup.parts(context.unwrap_or(0));
    let Some(c) = ui.c else { return Ok(()) };
    if parts.is_empty() {
        let n = ui.text(t("Not in this transcript."), 12.0, false, None)?;
        c.text(&n, x + 16.0, cy, pal.text_dim);
        return Ok(());
    }
    let color = |p: Part| match p {
        Part::System => pal.accent,
        Part::Skills => pal.plan_to,
        Part::Mcp => pal.codex,
        Part::Agents => pal.done,
        Part::Instructions => pal.plan_from,
        Part::Memory => pal.needs_input,
        Part::Rest => pal.text_dim.with_alpha(0.35),
    };
    let total = parts.iter().map(|p| p.1).sum::<u64>().max(1) as f32;
    let (bx, bw) = (x + 16.0, w - 32.0);
    let mut px = bx;
    c.fill_round_rect(bx, cy, bw, 10.0, 5.0, pal.track);
    for &(p, v) in &parts {
        let pw = bw * v as f32 / total;
        if pw >= 1.0 {
            c.fill_rect(px, cy, pw, 10.0, color(p));
        }
        px += pw;
    }
    let mut ly = cy + 22.0;
    for &(p, v) in &parts {
        c.fill_circle(bx + 4.0, ly + 8.0, 4.0, color(p));
        let n = ui.text(t(p.label()), 12.0, false, None)?;
        let value = ui.text(&format!("~{}", tokens(v)), 12.0, true, None)?;
        let share = ui.text(&format!("{:.0}%", v as f32 / total * 100.0), 12.0, false, None)?;
        c.text(&n, bx + 14.0, ly, pal.text_dim);
        c.text(&share, bx + bw - share.width, ly, pal.text_dim);
        c.text(&value, bx + bw - 44.0 - value.width, ly, pal.text);
        ly += 22.0;
    }
    Ok(())
}

fn token_mix(ui: &Ui, x: f32, y: f32, w: f32, sum: &stats::Summary) -> Result<()> {
    let pal = ui.pal;
    let t = sum.tokens;
    let cy = ui.card(x, y, w, CHART_H, i18n::t("Tokens"), &f("{0} thinking", &[&tokens(t.thinking)]), None)?;
    let parts = [
        (i18n::t("Cache read"), t.cache_read, pal.accent),
        (i18n::t("Cache write"), t.cache_write, pal.warn),
        (i18n::t("Input"), t.input, pal.text_dim),
        (i18n::t("Output"), t.output, pal.done),
        (i18n::t("By agents"), sum.agent_output, pal.done.with_alpha(0.5)),
    ];
    let total = parts.iter().map(|p| p.1).sum::<u64>().max(1) as f32;
    let Some(c) = ui.c else { return Ok(()) };
    let (bx, bw) = (x + 16.0, w - 32.0);
    let mut px = bx;
    c.fill_round_rect(bx, cy, bw, 10.0, 5.0, pal.track);
    for (_, v, color) in parts {
        let pw = bw * v as f32 / total;
        if pw >= 1.0 {
            c.fill_rect(px, cy, pw, 10.0, color);
        }
        px += pw;
    }
    let mut ly = cy + 24.0;
    for (name, v, color) in parts {
        c.fill_circle(bx + 4.0, ly + 8.0, 4.0, color);
        let n = ui.text(name, 12.0, false, None)?;
        let value = ui.text(&tokens(v), 12.0, true, None)?;
        let share = ui.text(&format!("{:.0}%", v as f32 / total * 100.0), 12.0, false, None)?;
        c.text(&n, bx + 14.0, ly, pal.text_dim);
        c.text(&share, bx + bw - share.width, ly, pal.text_dim);
        c.text(&value, bx + bw - 44.0 - value.width, ly, pal.text);
        ly += 24.0;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_a_folder_for_the_shell_it_is_pasted_into() {
        assert_eq!(shell_word(r"C:\dev\app", false), r"C:\dev\app");
        assert_eq!(shell_word("/home/me/app", true), "/home/me/app");
        // Nothing in it is expanded or run.
        assert_eq!(shell_word(r"C:\dev\my app $(calc)", false), r"'C:\dev\my app $(calc)'");
        assert_eq!(shell_word("/home/me/$(reboot) `x`", true), "'/home/me/$(reboot) `x`'");
        assert_eq!(shell_word(r"C:\dev\it's", false), r"'C:\dev\it''s'");
        assert_eq!(shell_word("/home/me/it's", true), r"'/home/me/it'\''s'");
        assert_eq!(shell_word(r"C:\dev\a;b", false), r"'C:\dev\a;b'");
        assert_eq!(shell_word("", false), "''");
    }

    #[test]
    fn tells_files_of_the_same_name_apart() {
        let names = distinct_names(&[r"C:\p\src\ui\mod.rs", r"C:\p\src\core\mod.rs", "/home/u/p/README.md", "a.rs"]);
        assert_eq!(names, ["ui/mod.rs", "core/mod.rs", "README.md", "a.rs"]);
        // The same path twice can't be told apart: as far as it goes, and no endless loop.
        assert_eq!(distinct_names(&["x/a.rs", "x/a.rs"]), ["x/a.rs", "x/a.rs"]);
        assert!(distinct_names(&[]).is_empty());
    }

    #[test]
    fn resumes_in_a_folder_with_brackets() {
        let windows = resume_command("s1", r"C:\dev\app [old]", false);
        assert_eq!(windows, r"cd -LiteralPath 'C:\dev\app [old]'; claude --resume s1");
        assert_eq!(resume_command("s1", r"C:\dev\shop", false), r"cd C:\dev\shop; claude --resume s1");
        assert_eq!(resume_command("s1", "/home/me/app [old]", true), "cd '/home/me/app [old]'; claude --resume s1");
        assert_eq!(
            resume_command("copilot:abc", r"C:\x [1]", false),
            r"cd -LiteralPath 'C:\x [1]'; copilot --resume abc"
        );
    }
}
