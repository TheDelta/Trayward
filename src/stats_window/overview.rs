//! The overview of a period or of one project: its numbers and charts.

use crate::forecast;
use crate::i18n::{f, t};
use crate::provider::Provider;
use crate::stats::{self, DAY, HOUR, Overview, Period, Turn};
use crate::theme::Color;
use crate::timefmt;
use crate::transcripts::tokens;
use trayward_core::stats_text::{
    before, cache_tip, lines_tip, median_start, overview_setup_rows, price_tip, written_tip,
};
use trayward_core::week_chart::WeekChart;
use windows::core::Result;

use super::lists::session_row;
use super::session::setup_card;
use super::ui::{
    Bar, Tile, Ui, activity_lines, bucket_label, bucket_title, columns, duration, failures_card, header, list_card_h,
    num, percent, plural, tile, tiles, turn_time, turns_card, when,
};
use super::{Action, AgentLimits, CHART_H, DOWNLOAD, Filter, GAP, LINK, MARK_W, Page, View, W, X0};

/// The two rows of numbers of a period or a session: `first` and `last`
/// complete the second row.
#[allow(clippy::too_many_arguments, reason = "the numbers, the period before, links and extra tiles")]
pub(super) fn summary_tiles(
    ui: &Ui,
    y: f32,
    s: &stats::Summary,
    before: Option<(&stats::Summary, &str)>,
    calls: &dyn Fn(Filter) -> Option<Action>,
    files: Option<Action>,
    (first, last): (Option<Tile>, Option<Tile>),
) -> Result<f32> {
    let pal = ui.pal;
    // (now, before, what "before" is) for a number of the summary.
    let vs = |f: &dyn Fn(&stats::Summary) -> f64| before.map(|(b, what)| (f(s), f(b), what));
    let y = tiles(
        ui,
        y,
        &[
            tile(num(s.prompts.into()), "prompts").accent(Some(pal.accent)).versus(vs(&|x| f64::from(x.prompts))),
            tile(num(s.replies.into()), "replies").versus(vs(&|x| f64::from(x.replies))),
            tile(num(s.tool_calls.into()), "tool calls")
                .go(calls(Filter::All))
                .versus(vs(&|x| f64::from(x.tool_calls))),
            tile(num(s.agents.into()), "agents started").tip(t("Subagents the sessions started.").into()),
            tile(tokens(s.output()), "tokens written")
                .accent(Some(pal.done))
                .tip(written_tip(s))
                .versus(vs(&|x| x.output() as f64)),
            tile(percent(s.tokens.cache_hit()), "from cache").tip(cache_tip(s)),
        ],
    )?;
    let mut row: Vec<Tile> = first.into_iter().collect();
    row.extend([
        tile(num(s.errors.into()), "failed calls").accent((s.errors > 0).then_some(pal.crit)).go(calls(Filter::Failed)),
        tile(num(s.files_changed.into()), "files changed").go(files),
        tile(format!("+{}", num(s.added)), "lines written").tip(lines_tip(s)),
        tile(num(s.commits.into()), "commits").tip(t("Successful git commit commands.").into()),
        tile(num(s.web.into()), "web lookups").tip(t("Web searches and page fetches.").into()),
    ]);
    row.extend(last);
    let y = tiles(ui, y, &row)?;
    let best = |v: Option<i64>| v.map_or("–".to_string(), turn_time);
    tiles(
        ui,
        y,
        &[
            tile(stats::dollars(s.total_cost()), "API value")
                .accent(Some(pal.plan_to))
                .tip(price_tip(s))
                .versus(vs(&|x| x.total_cost())),
            tile(num(s.turns.len() as u64), "turns")
                .tip(t("Prompts that were worked on.").into())
                .versus(vs(&|x| x.turns.len() as f64)),
            tile(duration(s.working_secs()), "time working")
                .tip(
                    t("From each prompt to its last step, added up. Includes time spent waiting for your answers.")
                        .into(),
                )
                .versus(vs(&|x| x.working_secs() as f64)),
            tile(best(s.median_turn()), "median turn").tip(t("Half of the turns were shorter than this.").into()),
            tile(best(s.longest_turn()), "longest turn"),
        ],
    )
}

/// The overview of all sessions in a period, or of one project's (`project`):
/// a project's page has its models in detail where the weekly limit is (the
/// limit isn't a project's), and its sessions where the projects are; its
/// numbers don't link to lists of all sessions' calls and files.
pub(super) fn overview_page(
    ui: &Ui,
    v: &View,
    (period, project): (Period, Option<&String>),
    o: &Overview,
    y: f32,
) -> Result<f32> {
    let s = &o.summary;
    let swap = |p: Period| match project {
        Some(path) => Page::Project { path: path.clone(), period: p },
        None => Page::Overview(p),
    };
    let periods: Vec<(&str, bool, Action)> =
        Period::ALL.iter().map(|&p| (t(p.label()), p == period, Action::Swap(swap(p)))).collect();
    ui.segmented(X0 + W, y + 2.0, &periods)?;
    let mut right = X0 + W - 330.0;
    right -= ui.button(right, y + 2.0, DOWNLOAD, "CSV", Action::Export)? + 8.0;
    let since = match period {
        Period::Today => t("Today").to_string(),
        Period::All => o.first_at.map_or(t("All time").into(), |at| f("Since {0}", &[&timefmt::dated(at, v.m.now)])),
        p => f("Last {0}", &[&t(p.label())]),
    };
    let sessions_text = plural(o.sessions.into(), "{0} session", "{0} sessions");
    let hours = plural(o.active_hours.into(), "{0} active hour", "{0} active hours");
    let subtitle = match project {
        Some(_) => format!("{since} · {sessions_text} · {hours}"),
        None => format!(
            "{since} · {sessions_text} {} · {hours}",
            plural(o.projects.len() as u64, "in {0} project", "in {0} projects")
        ),
    };
    let title = project.map_or_else(|| t("Overview").to_string(), |path| stats::project_name(path));
    let mut y = header(ui, y, right - X0, &title, &subtitle)?;
    if let Some(path) = project {
        // Its folder, and the names of those combined with it.
        let with = o.combined.iter().map(|p| stats::project_name(p)).collect::<Vec<_>>().join(", ");
        let line = if with.is_empty() { path.clone() } else { format!("{path} · {}", f("with {0}", &[&with])) };
        let mut room = W;
        y -= 8.0;
        if path != trayward_core::projects::UNKNOWN {
            let combine = Action::Go(Page::Combine { path: path.clone() });
            room -= ui.button(X0 + W, y, LINK, t("Combine…"), combine)? + 12.0;
        }
        let line = ui.text(&line, 12.0, false, Some(room))?;
        if let Some(c) = ui.c {
            c.text(&line, X0, y + (30.0 - line.height) / 2.0, ui.pal.text_dim);
        }
        y += 30.0 + GAP;
    }
    let all = project.is_none();
    let calls = |filter: Filter| all.then_some(Action::Go(Page::Calls { session: None, period, filter }));
    let sessions = tile(num(o.sessions.into()), "sessions")
        .go(all.then_some(Action::Go(Page::Sessions { period, archived: None })));
    y = summary_tiles(
        ui,
        y,
        s,
        o.previous.as_ref().zip(before(period)),
        &calls,
        all.then_some(Action::Go(Page::Files { session: None, period })),
        (Some(sessions), None),
    )?;

    // Which agent did how much of it, once there's more than one.
    if o.agents.len() > 1 {
        y = agents_card(ui, y, &o.agents)? + GAP;
    }

    let (left_w, right_x, right_w) = columns();
    // Tokens per bucket.
    let chart_title = match o.bucket {
        HOUR => t("Tokens written per hour"),
        DAY => t("Tokens written per day"),
        _ => t("Tokens written per week"),
    };
    let cy = ui.card(X0, y, left_w, CHART_H, chart_title, t("incl. agents"), None)?;
    let n = o.buckets.len();
    let bars: Vec<Bar> = o
        .buckets
        .iter()
        .enumerate()
        .map(|(i, (t, a))| Bar {
            label: bucket_label(*t, o.bucket, i, n),
            value: (a.output + a.agent_output) as f64,
            title: bucket_title(*t, o.bucket),
            lines: activity_lines(a),
        })
        .collect();
    let current = o.buckets.iter().rposition(|(t, _)| *t <= v.m.now);
    ui.bars(X0 + 16.0, cy, left_w - 32.0, y + CHART_H - cy - 12.0, &bars, current)?;
    let mut second_h = CHART_H;
    if project.is_some() {
        // The project's sessions, by what they wrote.
        let rows: Vec<(String, f64)> = o.top.iter().map(|s| (s.title.clone(), s.output as f64)).collect();
        let go = |i: usize| o.top.get(i).map(|s| Action::Go(Page::Session(s.id.clone())));
        let cy = ui.card(right_x, y, right_w, CHART_H, t("Sessions"), t("tokens written"), None)?;
        ui.ranked(right_x + 16.0, cy, right_w - 32.0, &rows, 8, |v| tokens(v as u64), go)?;
        y += CHART_H + GAP;
        models_card(ui, X0, y, left_w, CHART_H, &o.models)?;
    } else {
        // Each project leads to its own page.
        let projects: Vec<(String, f64)> = o.projects.iter().map(|p| (p.name.clone(), p.output as f64)).collect();
        let cy = ui.card(right_x, y, right_w, CHART_H, t("Projects"), t("tokens written"), None)?;
        let go = |i: usize| o.projects.get(i).map(|p| Action::Go(Page::Project { path: p.path.clone(), period }));
        ui.ranked(right_x + 16.0, cy, right_w - 32.0, &projects, 8, |v| tokens(v as u64), go)?;
        y += CHART_H + GAP;
        // The weekly limits over their windows, against an even pace: higher with more than one.
        second_h = limits_h(v.m.limits.len());
        weekly_charts(ui, v, X0, y, left_w)?;
    }
    let tools: Vec<(String, f64)> = o.tools.iter().map(|(k, v)| (k.clone(), f64::from(*v))).collect();
    let cy = ui.card(
        right_x,
        y,
        right_w,
        second_h,
        t("Tools"),
        "",
        all.then(|| (t("All calls"), Action::Go(Page::Calls { session: None, period, filter: Filter::All }))),
    )?;
    ui.ranked(
        right_x + 16.0,
        cy,
        right_w - 32.0,
        &tools,
        // As many as the card has room for.
        8 + ((second_h - CHART_H) / 22.0) as usize,
        |v| format!("{v:.0}"),
        |i| {
            let (name, _) = tools.get(i).filter(|_| all)?;
            Some(Action::Go(Page::Calls { session: None, period, filter: Filter::Tool(name.clone()) }))
        },
    )?;
    y += second_h + GAP;

    // What sessions start with: the context before the first reply, and what's loaded.
    let note = median_start(o).map_or(String::new(), |m| f("median {0}", &[&tokens(m)]));
    let cy = ui.card(X0, y, left_w, CHART_H, t("Starting context"), &note, None)?;
    let points: Vec<(i64, f64)> = o.starts.iter().map(|&(t, v)| (t, v as f64)).collect();
    let span = (o.starts.first().map_or(o.from, |s| s.0), o.starts.last().map_or(o.to, |s| s.0));
    let max = o.starts.iter().map(|s| s.1).max().unwrap_or(0) as f64 * 1.15;
    let ch = y + CHART_H - cy - 26.0;
    let now = v.m.now;
    if o.starts.is_empty() {
        if let Some(c) = ui.c {
            let n = ui.text(t("Not in the transcripts of this period."), 12.0, false, None)?;
            c.text(&n, X0 + 16.0, cy, ui.pal.text_dim);
        }
    } else {
        ui.area_chart(X0 + 16.0, cy, left_w - 32.0, ch, &points, span, max, ui.pal.plan_to, &|t, v| {
            (when(t, now), vec![f("{0} tokens before the first reply", &[&tokens(v as u64)])])
        });
        if let Some(c) = ui.c {
            let a = ui.text(&when(span.0, now), 11.0, false, None)?;
            let b = ui.text(&when(span.1, now), 11.0, false, None)?;
            c.text(&a, X0 + 16.0, cy + ch + 6.0, ui.pal.text_dim);
            c.text(&b, X0 + left_w - 16.0 - b.width, cy + ch + 6.0, ui.pal.text_dim);
        }
    }
    setup_card(ui, right_x, y, right_w, t("as of the latest session"), &overview_setup_rows(o))?;
    y += CHART_H + GAP;

    // When the work happens.
    let heat_h = 12.0 + 18.0 + 10.0 + 7.0 * 21.0 + 18.0 + 14.0;
    let cy =
        ui.card(X0, y, W, heat_h, t("When you work"), t("prompts and replies by weekday and hour, local time"), None)?;
    ui.heatmap(X0 + 16.0, cy, W - 32.0, &o.heat)?;
    y += heat_h + GAP;

    let turns: Vec<(&Turn, Option<(&str, &str)>)> =
        o.longest.iter().map(|t| (&t.turn, Some((t.id.as_str(), t.title.as_str())))).collect();
    y = turns_card(ui, v, y, &turns)?;
    let page = |filter: Filter| Page::Calls { session: None, period, filter };
    y = failures_card(ui, v, y, &o.failures, &page)?;

    // Commands and models.
    let half = (W - GAP) / 2.0;
    let commands: Vec<(String, f64)> = o.commands.iter().map(|(k, v)| (k.clone(), f64::from(*v))).collect();
    // A project's page has its models above, in detail: the commands take the whole width.
    let total: u64 = o.models.iter().map(|m| m.output).sum::<u64>().max(1);
    let models: Vec<(String, f64)> = o.models.iter().map(|m| (m.name.clone(), m.output as f64)).collect();
    let h = list_card_h(commands.len().max(if all { models.len() } else { 0 }).min(8));
    let commands_w = if all { half } else { W };
    let cy = ui.card(X0, y, commands_w, h, t("Commands"), t("programs run in the shell"), None)?;
    ui.ranked(X0 + 16.0, cy, commands_w - 32.0, &commands, 8, |v| format!("{v:.0}"), |_| None)?;
    if all {
        let cy = ui.card(X0 + half + GAP, y, half, h, t("Models"), t("share of tokens written"), None)?;
        let share = |v: f64| format!("{:.0}% · {}", v / total as f64 * 100.0, tokens(v as u64));
        ui.ranked(X0 + half + GAP + 16.0, cy, half - 32.0, &models, 8, share, |_| None)?;
    }
    y += h + GAP;

    // The sessions that wrote the most.
    let rows_h = o.top.len().max(1) as f32 * 50.0;
    let h = 12.0 + 18.0 + 10.0 + rows_h + 8.0;
    let cy = ui.card(
        X0,
        y,
        W,
        h,
        t("Top sessions"),
        t("by tokens written"),
        Some((t("All sessions"), Action::Go(Page::Sessions { period: Period::All, archived: None }))),
    )?;
    let mut ry = cy - 4.0;
    for s in &o.top {
        session_row(ui, v.m.now, X0 + 6.0, ry, W - 12.0, s)?;
        ry += 50.0;
    }
    Ok(y + h)
}

/// What each agent (Claude Code, Codex, Copilot) did: its share of the tokens written as a bar,
/// its sessions, prompts, tokens and API value.
fn agents_card(ui: &Ui, y: f32, agents: &[stats::AgentUse]) -> Result<f32> {
    let row_h = 26.0;
    let h = 12.0 + 18.0 + 10.0 + agents.len() as f32 * row_h + 8.0;
    let cy = ui.card(X0, y, W, h, t("By agent"), t("share of tokens written · incl. agents"), None)?;
    let Some(c) = ui.c else { return Ok(y + h) };
    let pal = ui.pal;
    let total: u64 = agents.iter().map(|a| a.output).sum::<u64>().max(1);
    let (col, name_w) = (104.0, 116.0);
    let bar_x = X0 + 16.0 + name_w;
    let bar_w = W - 32.0 - name_w - 4.0 * col - 50.0;
    for (i, a) in agents.iter().enumerate() {
        let ry = cy + i as f32 * row_h;
        let (mark, color) = crate::widget::mark(a.agent, &pal);
        let sign = ui.text(mark, 13.0, false, None)?;
        c.text(&sign, X0 + 16.0, ry - 1.0, color);
        let name = ui.text(a.agent.name(), 12.5, true, Some(name_w - 24.0))?;
        c.text(&name, X0 + 34.0, ry, pal.text);
        let share = a.output as f64 / total as f64;
        let bar_y = ry + name.height / 2.0 - 3.0;
        c.fill_round_rect(bar_x, bar_y, bar_w, 6.0, 3.0, pal.track);
        c.fill_round_rect(bar_x, bar_y, (bar_w * share as f32).max(6.0), 6.0, 3.0, color);
        let part = ui.text(&format!("{:.0}%", share * 100.0), 12.5, true, None)?;
        c.text(&part, bar_x + bar_w + 44.0 - part.width, ry, pal.text);
        let values = [
            plural(a.sessions.into(), "{0} session", "{0} sessions"),
            plural(a.prompts.into(), "{0} prompt", "{0} prompts"),
            f("{0} tokens", &[&tokens(a.output)]),
            stats::dollars(a.cost),
        ];
        for (i, value) in values.iter().enumerate() {
            let v = ui.text(value, 12.5, false, Some(col - 6.0))?;
            c.text(&v, X0 + W - 16.0 - (3 - i) as f32 * col - v.width, ry, pal.text);
        }
    }
    Ok(y + h)
}

/// How high the weekly limits' card is with `n` agents' charts in it.
fn limits_h(n: usize) -> f32 {
    if n > 1 { 46.0 + n as f32 * LIMIT_H } else { CHART_H }
}

/// An agent's chart in a card of several: its line of words, the chart, and the space after it.
const LIMIT_H: f32 = 138.0;

/// The weekly limits' card: an agent's chart, or several's under each other, each with its sign and
/// in its colour.
fn weekly_charts(ui: &Ui, v: &View, x: f32, y: f32, w: f32) -> Result<()> {
    let (pal, m) = (ui.pal, v.m);
    let h = limits_h(m.limits.len());
    let week = |l: &AgentLimits| WeekChart::of(&l.history, l.weekly_reset);
    let [_, _, ..] = m.limits.as_slice() else {
        let week = m.limits.first().map(week).unwrap_or_else(|| WeekChart::of(&[], None));
        let cy = ui.card(x, y, w, h, t("Weekly limit"), &week.note(), None)?;
        // Whose: beside the title.
        if let Some(l) = m.limits.first() {
            let title = ui.text(t("Weekly limit"), 13.0, true, None)?;
            ui.mark(l.who, x + 16.0 + title.width + 8.0, y + 12.0 + title.height / 2.0)?;
        }
        let area = (x + 16.0, cy, w - 32.0, y + h - cy - 26.0);
        week_plot(ui, v, &week, area, pal.accent)?;
        if let (Some(c), Some(_)) = (ui.c, week.reset) {
            let legend = ui.text(week.legend(), 11.0, false, None)?;
            c.text(&legend, area.0, area.1 + area.3 + 6.0, pal.text_dim);
            let end = ui.text(&week.end(), 11.0, false, None)?;
            c.text(&end, area.0 + area.2 - end.width, area.1 + area.3 + 6.0, pal.text_dim);
        }
        return Ok(());
    };
    let weeks: Vec<(Provider, WeekChart)> = m.limits.iter().map(|l| (l.who, week(l))).collect();
    // What the lines are, once for all of them: of the chart that has the most.
    let legend = weeks.iter().max_by_key(|(_, w)| w.earlier.len()).map_or("", |(_, w)| w.legend());
    let mut cy = ui.card(x, y, w, h, t("Weekly limits"), legend, None)?;
    for (who, week) in &weeks {
        let name = ui.text(who.short_name(), 12.5, true, None)?;
        let taken = ui.mark(*who, x + 16.0, cy + name.height / 2.0)? + name.width;
        if let Some(c) = ui.c {
            c.text(&name, x + 16.0 + MARK_W, cy, pal.text);
            let said: Vec<String> = [week.note(), week.end()].into_iter().filter(|s| !s.is_empty()).collect();
            let said = ui.text(&said.join(" · "), 12.0, false, Some(w - 32.0 - taken - 12.0))?;
            c.text(&said, x + w - 16.0 - said.width, cy, pal.text_dim);
        }
        let top = cy + name.height + 6.0;
        let (_, color) = crate::widget::mark(*who, &pal);
        week_plot(ui, v, week, (x + 16.0, top, w - 32.0, cy + LIMIT_H - 16.0 - top), color)?;
        cy += LIMIT_H;
    }
    Ok(())
}

/// A weekly limit over its window in `area` (x, y, width, height): this week in `color`, the weeks
/// before in grey, an even pace as the diagonal.
fn week_plot(ui: &Ui, v: &View, week: &WeekChart, area: (f32, f32, f32, f32), color: Color) -> Result<()> {
    let (pal, m) = (ui.pal, v.m);
    let (cx, cy, cw, ch) = area;
    let Some(reset) = week.reset else {
        if let Some(c) = ui.c {
            let t = ui.text(t("No weekly limit data yet."), 12.0, false, None)?;
            c.text(&t, cx, cy, pal.text_dim);
        }
        return Ok(());
    };
    let start = reset - forecast::WEEK;
    if let Some(c) = ui.c {
        // The whole limit over the whole week: even pace is the diagonal.
        c.polyline(&[(cx, cy + ch), (cx + cw, cy)], 1.2, pal.text_dim.with_alpha(0.5));
        // Earlier weeks, fainter the older they are.
        for (i, pts) in week.earlier.iter().enumerate() {
            let line: Vec<(f32, f32)> = pts
                .iter()
                .map(|&(off, used)| {
                    (
                        cx + cw * (off as f32 / forecast::WEEK as f32),
                        cy + ch - ch * (used / 100.0).clamp(0.0, 1.0) as f32,
                    )
                })
                .collect();
            if line.len() >= 2 {
                c.polyline(&line, 1.4, pal.text_dim.with_alpha(0.75 - 0.2 * i as f32));
            }
        }
    }
    ui.area_chart(cx, cy, cw, ch, &week.samples, (start, reset), 100.0, color, &|t, used| {
        (timefmt::local_time(t, true), week.lines(t, used))
    });
    if let Some(c) = ui.c {
        if ui.mouse.is_none_or(|(mx, my)| !(mx >= cx && mx < cx + cw && my >= cy && my < cy + ch)) {
            let now_x = cx + cw * ((m.now - start) as f32 / forecast::WEEK as f32).clamp(0.0, 1.0);
            if let Some(&(_, used)) = week.samples.last() {
                c.fill_circle(now_x, cy + ch - (used / 100.0) as f32 * ch, 4.0, color);
            }
        }
    }
    Ok(())
}

/// The models of a project in a table, a chart card high: each one's share of
/// the tokens written, the tokens it wrote and read, its replies and API value.
pub(super) fn models_card(ui: &Ui, x: f32, y: f32, w: f32, h: f32, models: &[stats::ModelUse]) -> Result<()> {
    let cy = ui.card(x, y, w, h, t("Models"), t("incl. agents · at API prices"), None)?;
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    if models.is_empty() {
        let n = ui.text(t("Not in the transcripts of this period."), 12.0, false, None)?;
        c.text(&n, x + 16.0, cy, pal.text_dim);
        return Ok(());
    }
    let total: u64 = models.iter().map(|m| m.output).sum::<u64>().max(1);
    let heads = [t("share"), t("written"), t("read"), t("replies"), t("API value")];
    let col = 62.0;
    let right = |i: usize| x + w - 16.0 - (heads.len() - 1 - i) as f32 * col;
    for (i, head) in heads.iter().enumerate() {
        let h = ui.text(head, 11.0, false, None)?;
        c.text(&h, right(i) - h.width, cy, pal.text_dim);
    }
    let mut ry = cy + 22.0;
    for m in models.iter().take(7) {
        let name_w = right(0) - col - (x + 16.0);
        let name = ui.text(&m.name, 12.5, true, Some(name_w))?;
        // As many as the card has room for, whole.
        if ry + name.height + 6.0 > y + h {
            break;
        }
        c.text(&name, x + 16.0, ry, pal.text);
        let share = m.output as f64 / total as f64;
        let values = [
            format!("{:.0}%", share * 100.0),
            tokens(m.output),
            tokens(m.input),
            num(m.replies.into()),
            stats::dollars(m.cost),
        ];
        for (i, v) in values.iter().enumerate() {
            let t = ui.text(v, 12.5, i == 0, None)?;
            c.text(&t, right(i) - t.width, ry, if i == 0 { pal.accent } else { pal.text });
        }
        // How much of the writing it did, as a thin bar under its name.
        let bar_w = name_w.min(160.0);
        c.fill_round_rect(x + 16.0, ry + name.height + 2.0, bar_w, 3.0, 1.5, pal.track);
        c.fill_round_rect(x + 16.0, ry + name.height + 2.0, (bar_w * share as f32).max(3.0), 3.0, 1.5, pal.accent);
        ry += name.height + 12.0;
    }
    Ok(())
}
