//! The overview of a period or of one project: its numbers and charts.

use crate::forecast;
use crate::i18n::{self, f, t};
use crate::stats::{self, DAY, HOUR, Overview, Period, Turn};
use crate::timefmt;
use crate::transcripts::tokens;
use windows::core::Result;

use super::lists::session_row;
use super::session::{setup_card, setup_rows};
use super::ui::{
    Bar, Tile, Ui, activity_lines, bucket_label, bucket_title, columns, duration, failures_card, header, list_card_h,
    num, percent, plural, tile, tiles, turn_time, turns_card, when,
};
use super::{Action, CHART_H, DOWNLOAD, Filter, GAP, Model, Page, View, W, X0};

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
    let context = s.tokens.context();
    let y = tiles(
        ui,
        y,
        &[
            tile(num(s.prompts.into()), "prompts").accent(Some(pal.accent)).versus(vs(&|x| f64::from(x.prompts))),
            tile(num(s.replies.into()), "replies").versus(vs(&|x| f64::from(x.replies))),
            tile(num(s.tool_calls.into()), "tool calls")
                .go(calls(Filter::All))
                .versus(vs(&|x| f64::from(x.tool_calls))),
            tile(num(s.agents.into()), "agents started").tip(t("Subagents Claude started with the Agent tool.").into()),
            tile(tokens(s.output()), "tokens written")
                .accent(Some(pal.done))
                .tip(f(
                    "{0} by the session itself, {1} by subagents. {2} of it was thinking.",
                    &[&tokens(s.tokens.output), &tokens(s.agent_output), &tokens(s.tokens.thinking)],
                ))
                .versus(vs(&|x| x.output() as f64)),
            tile(percent(s.tokens.cache_hit()), "from cache").tip(f(
                "{0} of {1} input tokens were read from the prompt cache, which is cheaper and faster.",
                &[&tokens(s.tokens.cache_read), &tokens(context)],
            )),
        ],
    )?;
    let mut row: Vec<Tile> = first.into_iter().collect();
    row.extend([
        tile(num(s.errors.into()), "failed calls").accent((s.errors > 0).then_some(pal.crit)).go(calls(Filter::Failed)),
        tile(num(s.files_changed.into()), "files changed").go(files),
        tile(format!("+{}", num(s.added)), "lines written")
            .tip(f("{0} lines written and {1} lines replaced by edits.", &[&s.added, &s.removed])),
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
            tile(stats::dollars(s.total_cost()), "API value").accent(Some(pal.plan_to)).tip(f(
                "What these tokens would cost at Anthropic's API prices ({0} of it by subagents). Your plan is billed differently.",
                &[&stats::dollars(s.agent_cost)],
            ))
            .versus(vs(&|x| x.total_cost())),
            tile(num(s.turns.len() as u64), "turns")
                .tip(t("Prompts that were worked on.").into())
                .versus(vs(&|x| x.turns.len() as f64)),
            tile(duration(s.working_secs()), "time working")
                .tip(t("From each prompt to its last step, added up. Includes time spent waiting for your answers.").into())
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
        Some(name) => Page::Project { name: name.clone(), period: p },
        None => Page::Overview(p),
    };
    let periods: Vec<(&str, bool, Action)> =
        Period::ALL.iter().map(|&p| (t(p.label()), p == period, Action::Swap(swap(p)))).collect();
    ui.segmented(X0 + W, y + 2.0, &periods)?;
    ui.button(X0 + W - 330.0, y + 2.0, DOWNLOAD, "CSV", Action::Export)?;
    let since = match period {
        Period::Today => t("Today").to_string(),
        Period::All => o
            .buckets
            .first()
            .map_or(t("All time").into(), |(at, _)| f("Since {0}", &[&timefmt::local_date(*at + 12 * HOUR)])),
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
    let title = project.map_or(t("Overview"), String::as_str);
    let mut y = header(ui, y, W - 420.0, title, &subtitle)?;
    let all = project.is_none();
    let calls = |filter: Filter| all.then_some(Action::Go(Page::Calls { session: None, period, filter }));
    let sessions =
        tile(num(o.sessions.into()), "sessions").go(all.then_some(Action::Go(Page::Sessions { archived: None })));
    let before = match period {
        Period::Today => t("yesterday until this time"),
        Period::Week => t("the 7 days before"),
        Period::Month => t("the 30 days before"),
        Period::All => "",
    };
    y = summary_tiles(
        ui,
        y,
        s,
        o.previous.as_ref().map(|p| (p, before)),
        &calls,
        all.then_some(Action::Go(Page::Files { session: None, period })),
        (Some(sessions), None),
    )?;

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
    if project.is_some() {
        // The project's sessions, by what they wrote.
        let rows: Vec<(String, f64)> = o.top.iter().map(|s| (s.title.clone(), s.output as f64)).collect();
        let go = |title: &str| o.top.iter().find(|s| s.title == title).map(|s| Action::Go(Page::Session(s.id.clone())));
        let cy = ui.card(right_x, y, right_w, CHART_H, t("Sessions"), t("tokens written"), None)?;
        ui.ranked(right_x + 16.0, cy, right_w - 32.0, &rows, 8, |v| tokens(v as u64), go)?;
        y += CHART_H + GAP;
        models_card(ui, X0, y, left_w, CHART_H, &o.models)?;
    } else {
        // Each project leads to its own page.
        let projects: Vec<(String, f64)> = o.projects.iter().map(|p| (p.name.clone(), p.output as f64)).collect();
        let cy = ui.card(right_x, y, right_w, CHART_H, t("Projects"), t("tokens written"), None)?;
        let go = |name: &str| Some(Action::Go(Page::Project { name: name.to_string(), period }));
        ui.ranked(right_x + 16.0, cy, right_w - 32.0, &projects, 8, |v| tokens(v as u64), go)?;
        y += CHART_H + GAP;
        // The weekly limit over its window, against an even pace.
        weekly_chart(ui, v.m, X0, y, left_w)?;
    }
    let tools: Vec<(String, f64)> = o.tools.iter().map(|(k, v)| (k.clone(), f64::from(*v))).collect();
    let cy = ui.card(
        right_x,
        y,
        right_w,
        CHART_H,
        t("Tools"),
        "",
        all.then(|| (t("All calls"), Action::Go(Page::Calls { session: None, period, filter: Filter::All }))),
    )?;
    ui.ranked(
        right_x + 16.0,
        cy,
        right_w - 32.0,
        &tools,
        8,
        |v| format!("{v:.0}"),
        |name| all.then(|| Action::Go(Page::Calls { session: None, period, filter: Filter::Tool(name.to_string()) })),
    )?;
    y += CHART_H + GAP;

    // What sessions start with: the context before the first reply, and what's loaded.
    let mut sizes: Vec<u64> = o.starts.iter().map(|s| s.1).collect();
    sizes.sort_unstable();
    let note = sizes.get(sizes.len() / 2).map_or(String::new(), |m| f("median {0}", &[&tokens(*m)]));
    let cy = ui.card(X0, y, left_w, CHART_H, t("Starting context"), &note, None)?;
    let points: Vec<(i64, f64)> = o.starts.iter().map(|&(t, v)| (t, v as f64)).collect();
    let span = (o.starts.first().map_or(o.from, |s| s.0), o.starts.last().map_or(o.to, |s| s.0));
    let max = sizes.last().copied().unwrap_or(0) as f64 * 1.15;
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
    let mut rows = o.setup.as_ref().map(|(s, _)| setup_rows(s)).unwrap_or_default();
    rows.push((t("Memory files"), f("{0} in all projects", &[&o.memory_files])));
    setup_card(ui, right_x, y, right_w, t("as of the latest session"), &rows)?;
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
        Some((t("All sessions"), Action::Go(Page::Sessions { archived: None }))),
    )?;
    let mut ry = cy - 4.0;
    for s in &o.top {
        session_row(ui, v.m.now, X0 + 6.0, ry, W - 12.0, s)?;
        ry += 50.0;
    }
    Ok(y + h)
}

/// The weekly limit chart.
fn weekly_chart(ui: &Ui, m: &Model, x: f32, y: f32, w: f32) -> Result<()> {
    let pal = ui.pal;
    // Earlier weekly windows from the history, newest first: (reset, samples by time into the week).
    let mut earlier: Vec<(i64, Vec<(i64, f64)>)> = Vec::new();
    if let Some(reset) = m.weekly_reset {
        for s in &m.history {
            let Some(r) = s.resets_at.filter(|r| *r < reset - 3600) else { continue };
            if s.at < r - forecast::WEEK || s.at > r {
                continue;
            }
            match earlier.iter_mut().find(|(r0, _)| (r0 - r).abs() < 3600) {
                Some((_, pts)) => pts.push((s.at - (r - forecast::WEEK), s.used)),
                None => earlier.push((r, vec![(s.at - (r - forecast::WEEK), s.used)])),
            }
        }
    }
    earlier.sort_by_key(|(r, _)| std::cmp::Reverse(*r));
    earlier.truncate(3);
    let ago = |i: usize| if i == 0 { t("last week").to_string() } else { f("{0} weeks ago", &[&(i + 1)]) };
    let mut note = m.history.last().map_or(String::new(), |s| f("{0}% now", &[&format!("{:.0}", s.used)]));
    if let Some((_, pts)) = earlier.first() {
        if let Some((_, used)) = pts.iter().max_by_key(|(off, _)| *off) {
            note += &format!(" · {}", f("last week ended at {0}%", &[&format!("{used:.0}")]));
        }
    }
    let cy = ui.card(x, y, w, CHART_H, t("Weekly limit"), &note, None)?;
    let Some(reset) = m.weekly_reset else {
        if let Some(c) = ui.c {
            let t = ui.text(t("No weekly limit data yet."), 12.0, false, None)?;
            c.text(&t, x + 16.0, cy, pal.text_dim);
        }
        return Ok(());
    };
    let start = reset - forecast::WEEK;
    let (cx, cw, ch) = (x + 16.0, w - 32.0, y + CHART_H - cy - 26.0);
    let samples: Vec<(i64, f64)> = m
        .history
        .iter()
        .filter(|s| s.at >= start && s.resets_at.is_some_and(|r| (r - reset).abs() < 3600))
        .map(|s| (s.at, s.used))
        .collect();
    if let Some(c) = ui.c {
        // The whole limit over the whole week: even pace is the diagonal.
        c.polyline(&[(cx, cy + ch), (cx + cw, cy)], 1.2, pal.text_dim.with_alpha(0.5));
        // Earlier weeks, fainter the older they are.
        for (i, (_, pts)) in earlier.iter().enumerate() {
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
    let even = |t: i64| (t - start) as f64 / forecast::WEEK as f64 * 100.0;
    ui.area_chart(cx, cy, cw, ch, &samples, (start, reset), 100.0, pal.accent, &|t, used| {
        let mut lines = vec![
            i18n::f("{0}% used", &[&format!("{used:.0}")]),
            i18n::f("{0}% at an even pace", &[&format!("{:.0}", even(t))]),
        ];
        let off = t - start;
        for (i, (_, pts)) in earlier.iter().enumerate() {
            if let Some((o, u)) = pts.iter().min_by_key(|(o, _)| (o - off).abs()) {
                if (o - off).abs() <= 6 * 3600 {
                    lines.push(format!("{}: {u:.0}%", ago(i)));
                }
            }
        }
        (timefmt::local_time(t, true), lines)
    });
    if let Some(c) = ui.c {
        if ui.mouse.is_none_or(|(mx, my)| !(mx >= cx && mx < cx + cw && my >= cy && my < cy + ch)) {
            let now_x = cx + cw * ((m.now - start) as f32 / forecast::WEEK as f32).clamp(0.0, 1.0);
            if let Some(&(_, used)) = samples.last() {
                c.fill_circle(now_x, cy + ch - (used / 100.0) as f32 * ch, 4.0, pal.accent);
            }
        }
        let legend = if earlier.is_empty() {
            t("diagonal: even pace over the week")
        } else {
            t("diagonal: even pace · grey: earlier weeks")
        };
        let legend = ui.text(legend, 11.0, false, None)?;
        c.text(&legend, cx, cy + ch + 6.0, pal.text_dim);
        let end = ui.text(&f("resets {0}", &[&timefmt::local_time(reset, true)]), 11.0, false, None)?;
        c.text(&end, cx + cw - end.width, cy + ch + 6.0, pal.text_dim);
    }
    Ok(())
}

/// A session in a list, clickable.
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
