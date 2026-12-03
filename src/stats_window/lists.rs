//! The list pages: tool calls, files, sessions and projects, sorted, filtered and
//! searched; and the storage page.

use crate::hits::Kind;
use crate::i18n::{f, t};
use crate::stats::{self, CallRow, FileRow, Period, SessionInfo, Storage};
use crate::timefmt;
use crate::transcripts::tokens;
use windows::core::Result;

use super::ui::{Ui, duration, failure_row, file_name, header, local_path, num, parent, plural, when};
use super::{
    Action, DOWNLOAD, FOLDER, FileSort, Filter, GAP, Listing, Order, Page, ProjectSort, SessionSort, View, W, X0, memo,
};

/// What a folder or file of Claude Code's own is for, if it's a known one.
pub(super) fn storage_label(name: &str) -> Option<&'static str> {
    Some(t(match name {
        "projects" => "Transcripts",
        "file-history" => "File history (undo)",
        "shell-snapshots" => "Shell snapshots",
        "session-env" => "Session environments",
        "plugins" => "Plugins",
        "skills" => "Skills",
        "todos" => "To-do lists",
        "plans" => "Plans",
        "cache" => "Cache",
        "backups" => "Backups",
        "debug" => "Debug logs",
        "statsig" => "Feature flags",
        "ide" => "IDE connections",
        "sessions" => "Running sessions",
        "history.jsonl" => "Prompt history",
        "settings.json" => "Settings",
        _ => return None,
    }))
}

/// Every project: its sessions summed, the latest used first. A project leads to its page.
pub(super) fn projects_page(ui: &Ui, v: &View, l: &[stats::ProjectInfo], y: f32) -> Result<f32> {
    let subtitle = f(
        "{0} · {1}",
        &[
            &plural(l.len() as u64, "{0} project", "{0} projects"),
            &plural(l.iter().map(|p| u64::from(p.sessions)).sum(), "{0} session", "{0} sessions"),
        ],
    );
    ui.button(X0 + W, y + 2.0, DOWNLOAD, "CSV", Action::Export)?;
    let mut y = header(ui, y, W - 150.0, t("Projects"), &subtitle)?;
    let o = v.order;
    let sorts = sort_items(&ProjectSort::ALL, o.projects, o.projects_desc, ProjectSort::label, Action::SortProjects);
    y = ui.sort_row(y, t("Sort by"), &sorts)?;
    let picked = memo(&("projects", format!("{:?}", v.order)), || indices(l, &project_rows(l, &v.order)));
    for p in picked.iter().filter_map(|i| l.get(*i)) {
        project_row(ui, v.m.now, X0, y, W, p)?;
        y += 50.0;
    }
    Ok(y)
}

/// A project in the list; it opens on all time, as the list counts.
fn project_row(ui: &Ui, now: i64, x: f32, y: f32, w: f32, p: &stats::ProjectInfo) -> Result<()> {
    let h = 48.0;
    let hovered =
        ui.hit(x, y, w, h, Action::Go(Page::Project { name: p.name.clone(), period: Period::All }), p.name.as_str());
    ui.describe(|d| d.kind = Kind::Row);
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    if hovered {
        c.fill_round_rect(x, y, w, h, 6.0, pal.row_hover);
    }
    let cols = [
        (t("sessions"), num(p.sessions.into())),
        (t("prompts"), num(p.prompts.into())),
        (t("tokens"), tokens(p.output)),
        (t("API value"), stats::dollars(p.cost)),
    ];
    let col_w = 76.0;
    let text_w = w - 20.0 - cols.len() as f32 * col_w - 12.0;
    let title = ui.text(&p.name, 13.0, true, Some(text_w))?;
    c.text(&title, x + 10.0, y + 7.0, if hovered { pal.accent } else { pal.text });
    let mut sub = Vec::new();
    if let Some(last) = p.last_at {
        sub.push(f("last used {0}", &[&when(last, now)]));
    }
    if let Some(first) = p.first_at {
        sub.push(f("since {0}", &[&timefmt::local_date(first)]));
    }
    if p.errors > 0 {
        sub.push(plural(p.errors.into(), "{0} failed call", "{0} failed calls"));
    }
    let sub = ui.text(&sub.join(" · "), 12.0, false, Some(text_w))?;
    c.text(&sub, x + 10.0, y + 9.0 + title.height, pal.text_dim);
    for (i, (label, value)) in cols.iter().enumerate() {
        let right = x + w - 10.0 - (cols.len() - 1 - i) as f32 * col_w;
        let vt = ui.text(value, 13.0, true, None)?;
        let lt = ui.text(label, 11.0, false, None)?;
        c.text(&vt, right - vt.width, y + 7.0, pal.text);
        c.text(&lt, right - lt.width, y + 9.0 + vt.height, pal.text_dim);
    }
    Ok(())
}

pub(super) fn session_row(ui: &Ui, now: i64, x: f32, y: f32, w: f32, s: &SessionInfo) -> Result<()> {
    let h = 48.0;
    let hovered = ui.hit(x, y, w, h, Action::Go(Page::Session(s.id.clone())), s.title.as_str());
    ui.describe(|d| (d.kind, d.help) = (Kind::Row, s.project.clone()));
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    if hovered {
        c.fill_round_rect(x, y, w, h, 6.0, pal.row_hover);
    }
    let cols = [
        (t("prompts"), num(s.prompts.into())),
        (t("tokens"), tokens(s.output)),
        (t("API value"), stats::dollars(s.cost)),
        (t("size"), stats::bytes(s.size.bytes)),
    ];
    let show_size = s.size.bytes > 0;
    let col_w = 76.0;
    let ncols = if show_size { 4.0 } else { 3.0 };
    let text_w = w - 20.0 - ncols * col_w - 12.0;
    let mut tag_w = 0.0;
    if s.archived {
        let tag = ui.text(t("archived"), 10.5, false, None)?;
        tag_w = tag.width + 14.0;
        let tx = x + 10.0 + text_w - tag_w;
        c.fill_round_rect(tx, y + 8.0, tag.width + 10.0, tag.height + 2.0, 4.0, pal.track.with_alpha(0.6));
        c.text(&tag, tx + 5.0, y + 9.0, pal.text_dim);
    }
    let title = ui.text(&s.title, 13.0, true, Some(text_w - tag_w))?;
    c.text(&title, x + 10.0, y + 7.0, if hovered { pal.accent } else { pal.text });
    let mut sub = vec![s.project.clone()];
    if let Some(d) = &s.distro {
        sub.push(format!("WSL {d}"));
    }
    if let (Some(a), Some(b)) = (s.first_at, s.last_at) {
        sub.push(format!("{} · {}", when(b, now), duration(b - a)));
    }
    if s.errors > 0 {
        sub.push(plural(s.errors.into(), "{0} failed call", "{0} failed calls"));
    }
    let sub = ui.text(&sub.join(" · "), 12.0, false, Some(text_w))?;
    c.text(&sub, x + 10.0, y + 9.0 + title.height, pal.text_dim);
    for (i, (label, value)) in cols.iter().take(ncols as usize).enumerate() {
        let right = x + w - 10.0 - (ncols as usize - 1 - i) as f32 * col_w;
        let vt = ui.text(value, 13.0, true, None)?;
        let lt = ui.text(label, 11.0, false, None)?;
        c.text(&vt, right - vt.width, y + 7.0, pal.text);
        c.text(&lt, right - lt.width, y + 9.0 + vt.height, pal.text_dim);
    }
    Ok(())
}

/// A file or folder with its size, share and an open button.
#[allow(clippy::too_many_arguments, reason = "position, width, texts, size, share, action")]
pub(super) fn storage_row(
    ui: &Ui,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    note: &str,
    size: stats::Size,
    total: u64,
    action: Action,
) -> Result<()> {
    let h = 24.0;
    let hovered = ui.hit(x, y, w, h, action, label);
    let help = [stats::bytes(size.bytes), note.to_string()].into_iter().filter(|s| !s.is_empty());
    ui.describe(|d| (d.kind, d.help) = (Kind::Row, help.collect::<Vec<_>>().join(" · ")));
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    if hovered {
        c.fill_round_rect(x, y, w, h, 5.0, pal.row_hover);
    }
    let icon = ui.g.glyph(FOLDER, 12.0)?;
    let value = ui.text(&stats::bytes(size.bytes), 12.0, true, None)?;
    let files = ui.text(&plural(size.files, "{0} file", "{0} files"), 12.0, false, None)?;
    let label_w = w * 0.40;
    let l = ui.text(label, 12.0, false, Some(label_w))?;
    c.text(&l, x + 8.0, y + (h - l.height) / 2.0, if hovered { pal.accent } else { pal.text });
    if !note.is_empty() {
        let n = ui.text(note, 11.0, false, Some(label_w - l.width - 8.0))?;
        c.text(&n, x + 8.0 + l.width + 8.0, y + (h - n.height) / 2.0, pal.text_dim);
    }
    let right = x + w - 8.0 - icon.width - 10.0;
    c.text(
        &icon,
        x + w - 8.0 - icon.width,
        y + (h - icon.height) / 2.0 + 1.0,
        if hovered { pal.accent } else { pal.text_dim },
    );
    c.text(&value, right - value.width, y + (h - value.height) / 2.0, pal.text);
    let files_right = right - 76.0;
    c.text(&files, files_right - files.width, y + (h - files.height) / 2.0, pal.text_dim);
    // The share of the total, where there's room for it.
    let bar_x = x + 8.0 + label_w + 12.0;
    let bar_w = files_right - 100.0 - bar_x;
    if bar_w >= 80.0 {
        let mid = y + h / 2.0;
        c.fill_round_rect(bar_x, mid - 3.0, bar_w, 6.0, 3.0, pal.track.with_alpha(0.6));
        let share = if total > 0 { size.bytes as f32 / total as f32 } else { 0.0 };
        c.fill_round_rect(bar_x, mid - 3.0, (bar_w * share).max(6.0), 6.0, 3.0, pal.accent);
    }
    Ok(())
}

/// A tool call in a list, with its error; with `session`, also which
/// session it belongs to (and clicking opens it).
fn call_row(
    ui: &Ui,
    now: i64,
    x: f32,
    y: f32,
    w: f32,
    call: &stats::Call,
    session: Option<&(String, String)>,
) -> Result<()> {
    let h = if call.error.is_some() { 48.0 } else { 30.0 };
    let action = session.map_or(Action::Hover, |(id, _)| Action::Go(Page::Session(id.clone())));
    let hovered = ui.hit(x, y, w, h, action, format!("{} {}", call.tool, call.detail));
    let help = [call.error.clone(), session.map(|(_, title)| title.clone())];
    let help = help.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    ui.describe(|d| (d.kind, d.help) = (if session.is_some() { Kind::Row } else { Kind::Info }, help));
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    if hovered {
        c.fill_round_rect(x, y, w, h, 6.0, pal.row_hover);
    }
    let dot = match () {
        _ if call.declined() => pal.warn,
        _ if call.error.is_some() => pal.crit,
        _ => pal.accent.with_alpha(0.7),
    };
    let time = ui.text(&when(call.at, now), 12.0, false, Some(84.0))?;
    c.text(&time, x + 10.0, y + 7.0, pal.text_dim);
    c.fill_circle(x + 104.0, y + 15.0, 3.5, dot);
    let tool = ui.text(&call.tool, 13.0, true, Some(126.0))?;
    c.text(&tool, x + 114.0, y + 6.0, pal.text);
    let dx = x + 250.0;
    let session_w = if session.is_some() { 170.0 } else { 0.0 };
    let detail_w = x + w - 10.0 - session_w - dx;
    let detail = ui.text(&call.detail, 12.5, false, Some(detail_w))?;
    c.text(&detail, dx, y + 7.0, pal.text);
    if let Some((_, title)) = session {
        let t = ui.text(title, 12.0, false, Some(session_w - 12.0))?;
        c.text(&t, x + w - 10.0 - t.width, y + 7.0, if hovered { pal.accent } else { pal.text_dim });
    }
    if let Some(e) = &call.error {
        let color = if call.declined() { pal.warn } else { pal.crit };
        let et = ui.text(e, 12.0, false, Some(x + w - 10.0 - dx))?;
        c.text(&et, dx, y + 26.0, color);
    }
    if hovered {
        let mut lines = vec![call.detail.clone()];
        if let Some(e) = &call.error {
            lines.push(if call.declined() { f("Declined or blocked: {0}", &[e]) } else { f("Error: {0}", &[e]) });
        }
        let title = match session {
            Some((_, t)) => format!("{} · {}", call.tool, t),
            None => call.tool.clone(),
        };
        let mx = ui.mouse.map_or(dx, |(mx, _)| mx);
        ui.tip(mx, y + 2.0, title, lines);
    }
    Ok(())
}

pub(super) fn calls_page(
    ui: &Ui,
    v: &View,
    l: &Listing<CallRow>,
    (session, period): (Option<&String>, Period),
    filter: &Filter,
    y: f32,
) -> Result<f32> {
    let failed = |r: &&CallRow| r.call.error.is_some() && !r.call.declined();
    let title = match filter {
        Filter::All => t("Tool calls").to_string(),
        Filter::Failed => t("Failed tool calls").to_string(),
        Filter::Tool(tool) => f("{0} calls", &[tool]),
        Filter::Error(_) => t("Failures like this").to_string(),
    };
    let tools_w = list_tools(ui, y, v.search)?;
    let mut y = header(ui, y, W - tools_w, &title, &l.title)?;
    let page = |filter: Filter| Page::Calls { session: session.cloned(), period, filter };
    // Worked out once per data, filter, search and order, not for every frame.
    let key = ("calls", format!("{filter:?}"), v.search, v.order.calls_oldest_first);
    let list = memo(&key, || {
        let mut counts: Vec<(String, u64)> = Vec::new();
        for r in &l.items {
            match counts.iter_mut().find(|(k, _)| *k == r.call.tool) {
                Some((_, n)) => *n += 1,
                None => counts.push((r.call.tool.clone(), 1)),
            }
        }
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut groups = Vec::new();
        if matches!(filter, Filter::Failed | Filter::Error(_)) {
            groups = stats::failures(l.items.iter().map(|r| &r.call));
            groups.truncate(6);
        }
        CallList {
            counts,
            failed: l.items.iter().filter(failed).count(),
            groups,
            rows: call_rows(l, filter, v.search, &v.order),
        }
    });
    let counts = &list.counts;
    let mut chips = vec![
        (f("All  {0}", &[&num(l.items.len() as u64)]), *filter == Filter::All, Action::Swap(page(Filter::All))),
        (f("Failed  {0}", &[&num(list.failed as u64)]), *filter == Filter::Failed, Action::Swap(page(Filter::Failed))),
    ];
    for (tool, n) in counts.iter().take(12) {
        let tool_filter = Filter::Tool(tool.clone());
        chips.push((format!("{tool}  {}", num(*n)), *filter == tool_filter, Action::Swap(page(tool_filter))));
    }
    y = ui.chips(X0, y, W, &chips)?;
    let oldest = v.order.calls_oldest_first;
    y = ui.sort_row(
        y,
        t("Order"),
        &[
            (t("Newest first").to_string(), !oldest, Action::CallsOldestFirst(false)),
            (t("Oldest first").to_string(), oldest, Action::CallsOldestFirst(true)),
        ],
    )?;
    {
        // The failures grouped by kind; click one to list only those.
        let groups = &list.groups;
        if !groups.is_empty() {
            let h = 12.0 + 18.0 + 10.0 + groups.len() as f32 * 46.0 + 8.0;
            let cy = ui.card(X0, y, W, h, t("Common failures"), t("click one to list only those"), None)?;
            let mut ry = cy - 4.0;
            for g in groups {
                let selected = *filter == Filter::Error(g.signature.clone());
                let target = if selected { Filter::Failed } else { Filter::Error(g.signature.clone()) };
                failure_row(ui, v.m.now, X0 + 6.0, ry, W - 12.0, g, selected, Action::Swap(page(target)))?;
                ry += 46.0;
            }
            y += h + GAP;
        }
    }
    if list.rows.is_empty() {
        let t = ui.text(t("Nothing here."), 13.0, false, None)?;
        if let Some(c) = ui.c {
            c.text(&t, X0, y, ui.pal.text_dim);
        }
        return Ok(y + 24.0);
    }
    // A long list shows its start: every row is a clickable area, laid out
    // for each frame. The CSV has all of them.
    let rows = list.rows.iter().take(MAX_ROWS).filter_map(|i| l.items.get(*i));
    y = capped_note(ui, y, list.rows.len())?;
    let height = |r: &CallRow| if r.call.error.is_some() { 48.0 } else { 30.0 };
    let total: f32 = rows.clone().map(height).sum();
    if let Some(c) = ui.c {
        c.fill_round_rect(X0, y, W, total + 12.0, 8.0, ui.pal.card);
    }
    let mut ry = y + 6.0;
    for r in rows {
        call_row(ui, v.m.now, X0 + 6.0, ry, W - 12.0, &r.call, r.session.as_ref())?;
        ry += height(r);
    }
    Ok(ry + 6.0)
}

/// Most rows a list shows: each is a clickable area laid out for every
/// frame. The CSV has all of them.
pub(super) const MAX_ROWS: usize = 2000;

/// Above a list longer than [`MAX_ROWS`], a line that says so; returns where the list starts.
fn capped_note(ui: &Ui, y: f32, all: usize) -> Result<f32> {
    if all <= MAX_ROWS {
        return Ok(y);
    }
    let (shown, all) = (num(MAX_ROWS as u64), num(all as u64));
    let note = f("Showing the first {0} of {1}. Search or filter to narrow it down; the CSV has all.", &[&shown, &all]);
    let note = ui.text(&note, 12.0, false, Some(W))?;
    if let Some(c) = ui.c {
        c.text(&note, X0, y, ui.pal.text_dim);
    }
    Ok(y + note.height + 8.0)
}

/// What the tool call list shows, worked out from the page's data.
struct CallList {
    /// Calls per tool, most first.
    counts: Vec<(String, u64)>,
    failed: usize,
    /// The failures by kind (on the failed lists).
    groups: Vec<stats::Failure>,
    /// The listed calls in order, as indices into the data's items.
    rows: Vec<usize>,
}

/// Search field and CSV button at the right of a list page's title; returns their width.
fn list_tools(ui: &Ui, y: f32, search: &str) -> Result<f32> {
    let w = ui.search_box(X0 + W, y + 2.0, search)?;
    let b = ui.button(X0 + W - w - 8.0, y + 2.0, DOWNLOAD, "CSV", Action::Export)?;
    Ok(w + 8.0 + b + 12.0)
}

/// Case-insensitive match of `search` in any of `fields`.
pub(super) fn matches(search: &str, fields: &[&str]) -> bool {
    search.is_empty() || {
        let s = search.to_lowercase();
        fields.iter().any(|f| f.to_lowercase().contains(&s))
    }
}

/// The sort pills of a list: the selected one shows its direction.
pub(super) fn sort_items<T: Copy + PartialEq>(
    all: &[T],
    selected: T,
    desc: bool,
    label: impl Fn(T) -> &'static str,
    action: impl Fn(T) -> Action,
) -> Vec<(String, bool, Action)> {
    all.iter()
        .map(|&s| {
            let on = s == selected;
            let text =
                if on { format!("{} {}", label(s), if desc { "↓" } else { "↑" }) } else { label(s).to_string() };
            (text, on, action(s))
        })
        .collect()
}

/// The calls the list shows, in order, as indices into `l.items`.
pub(super) fn call_rows(l: &Listing<CallRow>, filter: &Filter, search: &str, order: &Order) -> Vec<usize> {
    let mut rows: Vec<usize> = l
        .items
        .iter()
        .enumerate()
        .filter(|(_, r)| match filter {
            Filter::All => true,
            Filter::Failed => r.call.error.is_some() && !r.call.declined(),
            Filter::Tool(t) => r.call.tool == *t,
            Filter::Error(sig) => r.call.signature().as_ref() == Some(sig),
        })
        .filter(|(_, r)| {
            let session = r.session.as_ref().map_or("", |(_, t)| t.as_str());
            matches(search, &[&r.call.tool, &r.call.detail, r.call.error.as_deref().unwrap_or(""), session])
        })
        .map(|(i, _)| i)
        .collect();
    // Listed newest first.
    if order.calls_oldest_first {
        rows.reverse();
    }
    rows
}

/// Where each of `picked` (references into `all`) is in `all`.
pub(super) fn indices<T>(all: &[T], picked: &[&T]) -> Vec<usize> {
    let (base, size) = (all.as_ptr() as usize, std::mem::size_of::<T>().max(1));
    picked.iter().map(|r| (*r as *const T as usize).wrapping_sub(base) / size).collect()
}

pub(super) fn file_rows<'a>(l: &'a Listing<FileRow>, search: &str, order: &Order) -> Vec<&'a FileRow> {
    let mut rows: Vec<&FileRow> = l.items.iter().filter(|f| matches(search, &[&f.path])).collect();
    rows.sort_by(|a, b| {
        let o = match order.files {
            FileSort::Edits => a.edits.cmp(&b.edits).then(a.reads.cmp(&b.reads)),
            FileSort::Lines => (a.added + a.removed).cmp(&(b.added + b.removed)),
            FileSort::Reads => a.reads.cmp(&b.reads),
            FileSort::Recent => a.last_at.cmp(&b.last_at),
            FileSort::Name => file_name(&a.path).to_lowercase().cmp(&file_name(&b.path).to_lowercase()),
        };
        if order.files_desc { o.reverse() } else { o }
    });
    rows
}

/// The projects in the order the list shows them (and the CSV has them).
pub(super) fn project_rows<'a>(l: &'a [stats::ProjectInfo], order: &Order) -> Vec<&'a stats::ProjectInfo> {
    let mut rows: Vec<&stats::ProjectInfo> = l.iter().collect();
    rows.sort_by(|a, b| {
        let o = match order.projects {
            ProjectSort::Recent => a.last_at.cmp(&b.last_at),
            ProjectSort::Sessions => a.sessions.cmp(&b.sessions),
            ProjectSort::Prompts => a.prompts.cmp(&b.prompts),
            ProjectSort::Tokens => a.output.cmp(&b.output),
            ProjectSort::Cost => a.cost.total_cmp(&b.cost),
            ProjectSort::Failures => a.errors.cmp(&b.errors),
            ProjectSort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        // Equal ones: the one used last first, then by name, whichever way the sort goes.
        let o = if order.projects_desc { o.reverse() } else { o };
        o.then(b.last_at.cmp(&a.last_at)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    rows
}

pub(super) fn session_rows<'a>(
    l: &'a [SessionInfo],
    archived: Option<bool>,
    search: &str,
    order: &Order,
) -> Vec<&'a SessionInfo> {
    let mut rows: Vec<&SessionInfo> = l
        .iter()
        .filter(|s| archived.is_none_or(|a| s.archived == a))
        .filter(|s| matches(search, &[&s.title, &s.project, &s.id, s.distro.as_deref().unwrap_or("")]))
        .collect();
    let length = |s: &SessionInfo| s.last_at.zip(s.first_at).map_or(0, |(l, f)| l - f);
    rows.sort_by(|a, b| {
        let o = match order.sessions {
            SessionSort::Recent => a.last_at.cmp(&b.last_at),
            SessionSort::Prompts => a.prompts.cmp(&b.prompts),
            SessionSort::Tokens => a.output.cmp(&b.output),
            SessionSort::Cost => a.cost.total_cmp(&b.cost),
            SessionSort::Size => a.size.bytes.cmp(&b.size.bytes),
            SessionSort::Length => length(a).cmp(&length(b)),
            SessionSort::Failures => a.errors.cmp(&b.errors),
            SessionSort::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
        };
        let o = o.then(a.last_at.cmp(&b.last_at));
        if order.sessions_desc { o.reverse() } else { o }
    });
    rows
}

pub(super) fn files_page(ui: &Ui, v: &View, l: &Listing<FileRow>, y: f32) -> Result<f32> {
    let edited = l.items.iter().filter(|f| f.edits > 0).count() as u64;
    let subtitle = format!(
        "{} · {} · {}",
        l.title,
        f("{0} changed", &[&num(edited)]),
        f("{0} only read", &[&num(l.items.len() as u64 - edited)])
    );
    let tools_w = list_tools(ui, y, v.search)?;
    let mut y = header(ui, y, W - tools_w, t("Files"), &subtitle)?;
    let o = v.order;
    let sorts = sort_items(&FileSort::ALL, o.files, o.files_desc, FileSort::label, Action::SortFiles);
    y = ui.sort_row(y, t("Sort by"), &sorts)?;
    // Filtered and sorted once per data, search and order, not for every frame.
    let picked =
        memo(&("files", v.search, format!("{:?}", v.order)), || indices(&l.items, &file_rows(l, v.search, &v.order)));
    let items: Vec<&FileRow> = picked.iter().take(MAX_ROWS).filter_map(|i| l.items.get(*i)).collect();
    if items.is_empty() {
        let t = ui.text(t("No files read or changed."), 13.0, false, None)?;
        if let Some(c) = ui.c {
            c.text(&t, X0, y, ui.pal.text_dim);
        }
        return Ok(y + 24.0);
    }
    let h = 30.0;
    y = capped_note(ui, y, picked.len())?;
    if let Some(c) = ui.c {
        c.fill_round_rect(X0, y, W, items.len() as f32 * h + 12.0, 8.0, ui.pal.card);
    }
    y += 6.0;
    let pal = ui.pal;
    for f in items {
        let (x, w) = (X0 + 6.0, W - 12.0);
        let hovered = ui.hit(x, y, w, h, Action::Reveal(local_path(&f.path, f.distro.as_ref())), file_name(&f.path));
        ui.describe(|d| d.help = f.path.clone());
        if ui.shown(y, h) {
            if let Some(c) = ui.c {
                if hovered {
                    c.fill_round_rect(x, y, w, h, 6.0, pal.row_hover);
                }
                let name = ui.text(file_name(&f.path), 13.0, true, Some(220.0))?;
                c.text(&name, x + 10.0, y + 6.0, if hovered { pal.accent } else { pal.text });
                let cols_x = x + w - 330.0;
                let dir =
                    ui.text(parent(&f.path), 12.0, false, Some(cols_x - (x + 10.0 + name.width + 10.0) - 10.0))?;
                c.text(&dir, x + 10.0 + name.width + 10.0, y + 7.0, pal.text_dim);
                let mut cx = cols_x;
                if f.edits > 0 {
                    let e = ui.text(&plural(f.edits.into(), "{0} edit", "{0} edits"), 12.0, false, None)?;
                    c.text(&e, cx, y + 7.0, pal.text);
                    let added = ui.text(&format!("+{}", num(f.added)), 12.0, false, None)?;
                    let removed = ui.text(&format!("−{}", num(f.removed)), 12.0, false, None)?;
                    // After the count, however long its words are.
                    let ax = cx + (e.width + 8.0).max(70.0);
                    c.text(&added, ax, y + 7.0, pal.done);
                    c.text(&removed, ax + added.width + 5.0, y + 7.0, pal.crit);
                }
                cx += 150.0;
                if f.reads > 0 {
                    let r = ui.text(&plural(f.reads.into(), "{0} read", "{0} reads"), 12.0, false, None)?;
                    c.text(&r, cx, y + 7.0, pal.text_dim);
                }
                let t = ui.text(&when(f.last_at, v.m.now), 12.0, false, None)?;
                let icon = ui.g.glyph(FOLDER, 12.0)?;
                c.text(&t, x + w - 34.0 - t.width, y + 7.0, pal.text_dim);
                c.text(&icon, x + w - 10.0 - icon.width, y + 9.0, if hovered { pal.accent } else { pal.text_dim });
            }
        }
        y += h;
    }
    Ok(y + 6.0)
}

pub(super) fn sessions_page(ui: &Ui, v: &View, l: &[SessionInfo], archived: Option<bool>, y: f32) -> Result<f32> {
    let total_size: u64 = l.iter().map(|s| s.size.bytes).sum();
    let subtitle = format!(
        "{} · {} · {}",
        plural(l.len() as u64, "{0} session", "{0} sessions"),
        f("{0} on disk", &[&stats::bytes(total_size)]),
        t("past and archived sessions included")
    );
    let tools_w = list_tools(ui, y, v.search)?;
    let mut y = header(ui, y, W - tools_w, t("All sessions"), &subtitle)?;
    let n_archived = l.iter().filter(|s| s.archived).count() as u64;
    let chips = [
        (f("All  {0}", &[&num(l.len() as u64)]), archived.is_none(), Action::Swap(Page::Sessions { archived: None })),
        (
            f("Not archived  {0}", &[&num(l.len() as u64 - n_archived)]),
            archived == Some(false),
            Action::Swap(Page::Sessions { archived: Some(false) }),
        ),
        (
            f("Archived  {0}", &[&num(n_archived)]),
            archived == Some(true),
            Action::Swap(Page::Sessions { archived: Some(true) }),
        ),
    ];
    y = ui.chips(X0, y, W, &chips)?;
    let o = v.order;
    let sorts = sort_items(&SessionSort::ALL, o.sessions, o.sessions_desc, SessionSort::label, Action::SortSessions);
    y = ui.sort_row(y, t("Sort by"), &sorts)?;
    let picked = memo(&("sessions", archived, v.search, format!("{:?}", v.order)), || {
        indices(l, &session_rows(l, archived, v.search, &v.order))
    });
    let rows: Vec<&SessionInfo> = picked.iter().take(MAX_ROWS).filter_map(|i| l.get(*i)).collect();
    if rows.is_empty() {
        let t = ui.text(t("Nothing here."), 13.0, false, None)?;
        if let Some(c) = ui.c {
            c.text(&t, X0, y, ui.pal.text_dim);
        }
        return Ok(y + 24.0);
    }
    let y = capped_note(ui, y, picked.len())?;
    if let Some(c) = ui.c {
        c.fill_round_rect(X0, y, W, rows.len() as f32 * 50.0 + 12.0, 8.0, ui.pal.card);
    }
    let mut ry = y + 6.0;
    for s in rows {
        session_row(ui, v.m.now, X0 + 6.0, ry, W - 12.0, s)?;
        ry += 50.0;
    }
    Ok(ry + 6.0)
}

pub(super) fn storage_page(ui: &Ui, roots: &[Storage], y: f32) -> Result<f32> {
    let total: u64 = roots.iter().map(|s| s.total.bytes).sum();
    let files: u64 = roots.iter().map(|s| s.total.files).sum();
    let subtitle =
        f("{0} in {1} · Claude Code's own folders", &[&stats::bytes(total), &plural(files, "{0} file", "{0} files")]);
    ui.button(X0 + W, y + 2.0, DOWNLOAD, "CSV", Action::Export)?;
    let mut y = header(ui, y, W - 150.0, t("Storage"), &subtitle)?;
    for s in roots {
        let rows = s.entries.len().min(14);
        let h = 12.0 + 18.0 + 10.0 + rows as f32 * 26.0 + 10.0;
        let note = format!("{} · {}", stats::bytes(s.total.bytes), s.dir.display());
        let cy = ui.card(X0, y, W, h, &s.label, &note, Some((t("Open"), Action::Open(s.dir.clone()))))?;
        let mut ry = cy - 3.0;
        for u in s.entries.iter().take(rows) {
            let action = if u.dir { Action::Open(u.path.clone()) } else { Action::Reveal(u.path.clone()) };
            // Known names get a description, with the name itself as a note.
            let (label, note) = match storage_label(&u.label) {
                Some(label) => (label, u.label.as_str()),
                None => (u.label.as_str(), ""),
            };
            storage_row(ui, X0 + 8.0, ry, W - 16.0, label, note, u.size, s.total.bytes, action)?;
            ry += 26.0;
        }
        y += h + GAP;
        if !s.projects.is_empty() {
            let rows = s.projects.len().min(12);
            let h = 12.0 + 18.0 + 10.0 + rows as f32 * 26.0 + 10.0;
            let projects_total: u64 = s.projects.iter().map(|p| p.size.bytes).sum();
            let title = f("Transcripts per project · {0}", &[&s.label]);
            let cy = ui.card(X0, y, W, h, &title, t("largest first"), None)?;
            let mut ry = cy - 3.0;
            for u in s.projects.iter().take(rows) {
                storage_row(
                    ui,
                    X0 + 8.0,
                    ry,
                    W - 16.0,
                    &u.label,
                    "",
                    u.size,
                    projects_total,
                    Action::Open(u.path.clone()),
                )?;
                ry += 26.0;
            }
            y += h + GAP;
        }
    }
    Ok(y - GAP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_projects() {
        let p = |name: &str, sessions: u32, cost: f64, last: i64| stats::ProjectInfo {
            name: name.into(),
            sessions,
            cost,
            last_at: Some(last),
            ..Default::default()
        };
        let list = [p("beta", 5, 1.0, 10), p("Alpha", 9, 1.0, 5), p("gamma", 1, 7.5, 20)];
        let names = |order: Order| project_rows(&list, &order).iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        // As before there was a choice: the one used last first.
        assert_eq!(names(Order::default()), ["gamma", "beta", "Alpha"]);
        let by = |projects, projects_desc| Order { projects, projects_desc, ..Order::default() };
        assert_eq!(names(by(ProjectSort::Sessions, true)), ["Alpha", "beta", "gamma"]);
        assert_eq!(names(by(ProjectSort::Sessions, false)), ["gamma", "beta", "Alpha"]);
        assert_eq!(names(by(ProjectSort::Name, false)), ["Alpha", "beta", "gamma"]);
        // Equal ones: the one used last first, either way.
        assert_eq!(names(by(ProjectSort::Cost, true)), ["gamma", "beta", "Alpha"]);
        assert_eq!(names(by(ProjectSort::Cost, false)), ["beta", "Alpha", "gamma"]);
    }

    #[test]
    fn sorts_sessions() {
        let s = |id: &str, prompts: u32, last: i64, title: &str| SessionInfo {
            id: id.into(),
            title: title.into(),
            project: "p".into(),
            distro: None,
            first_at: Some(0),
            last_at: Some(last),
            prompts,
            output: 0,
            errors: 0,
            cost: 0.0,
            size: stats::Size::default(),
            archived: false,
            kept: false,
        };
        let list = [s("a", 5, 10, "beta"), s("b", 9, 5, "Alpha"), s("c", 1, 20, "gamma")];
        let ids = |order: Order| session_rows(&list, None, "", &order).iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(Order::default()), ["c", "a", "b"]);
        let by = |sessions, sessions_desc| Order { sessions, sessions_desc, ..Order::default() };
        assert_eq!(ids(by(SessionSort::Prompts, true)), ["b", "a", "c"]);
        assert_eq!(ids(by(SessionSort::Prompts, false)), ["c", "a", "b"]);
        assert_eq!(ids(by(SessionSort::Title, false)), ["b", "a", "c"]);
    }
}
