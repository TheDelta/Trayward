//! The page that combines projects: other folders' sessions counted as part of one project (it was
//! renamed or moved, or they're its parts), and the ones combined with it made projects of their
//! own again. Which folders belong together is the core's (`projects.rs`).

use crate::hits::Kind;
use crate::i18n::{f, t};
use crate::stats::{ProjectInfo, ProjectPart, project_name};
use trayward_core::projects;
use windows::core::Result;

use super::ui::{Ui, header, plural, when};
use super::{Action, CHECK, View, W, X0, memo};

const UNLINK: char = '\u{E711}';
const BOX: char = '\u{E739}';
const BOX_TICKED: char = '\u{E73A}';
const ROW_H: f32 = 48.0;

/// What's combined with the project `path`, and every other project to pick from.
pub(super) fn combine_page(ui: &Ui, v: &View, path: &str, l: &[ProjectInfo], y: f32) -> Result<f32> {
    let now = v.m.now;
    let right = X0 + W - ui.search_box(X0 + W, y + 2.0, v.search)? - 12.0;
    let title = f("Combine with {0}", &[&project_name(path)]);
    let about = t("The projects you pick are counted as part of this one. No files are changed.");
    let mut y = header(ui, y, right - X0, &title, about)?;

    let heading = |y: f32, text: &str| -> Result<f32> {
        let text = ui.text(text, 13.0, true, Some(W))?;
        if let Some(c) = ui.c {
            c.text(&text, X0, y, ui.pal.text_dim);
        }
        Ok(y + text.height + 6.0)
    };
    let of = l.iter().find(|p| p.parts.iter().any(|part| projects::same(&part.path, path)));
    let parts = of.map(|p| p.parts.as_slice()).unwrap_or_default();
    if parts.len() > 1 {
        y = heading(y, t("Combined"))?;
        for (i, part) in parts.iter().enumerate() {
            part_row(ui, now, y, part, i == 0)?;
            y += ROW_H + 2.0;
        }
        y += 14.0;
    }

    // The button's place is kept while nothing is ticked, so the rows stay where they are.
    if !v.picked.is_empty() {
        let label = plural(v.picked.len() as u64, "Combine {0} project", "Combine {0} projects");
        ui.button(X0 + W, y, CHECK, &label, Action::Combine)?;
    }
    y = heading(y + 10.0, t("Other projects"))?;
    let found = memo(&("combine", path, v.search), || {
        let rows = projects::candidates(l, path);
        let rows = rows.into_iter().filter(|p| trayward_core::lists::project_matches(p, v.search));
        rows.filter_map(|p| l.iter().position(|all| std::ptr::eq(all, p))).collect::<Vec<usize>>()
    });
    if found.is_empty() {
        let none =
            ui.text(if v.search.is_empty() { t("No other projects") } else { t("Nothing found") }, 13.0, false, None)?;
        if let Some(c) = ui.c {
            c.text(&none, X0, y, ui.pal.text_dim);
        }
        return Ok(y + none.height);
    }
    for p in found.iter().filter_map(|i| l.get(*i)) {
        other_row(ui, now, y, p, v.picked.contains(&p.path))?;
        y += ROW_H + 2.0;
    }
    Ok(y)
}

/// "3 sessions · last used yesterday".
fn about(sessions: u32, last: Option<i64>, now: i64) -> String {
    let sessions = plural(sessions.into(), "{0} session", "{0} sessions");
    match last {
        Some(at) => format!("{sessions} · {}", f("last used {0}", &[&when(at, now)])),
        None => sessions,
    }
}

/// A folder of the project, with a button that takes it out (but for the `main` one).
fn part_row(ui: &Ui, now: i64, y: f32, part: &ProjectPart, main: bool) -> Result<()> {
    let name = project_name(&part.path);
    let taken = if main {
        0.0
    } else {
        let w = ui.button(X0 + W, y + 9.0, UNLINK, t("Unlink"), Action::Unlink(part.path.clone()))?;
        ui.describe(|d| d.name = f("Unlink {0}", &[&name]));
        w + 12.0
    };
    let said = about(part.sessions, part.last_at, now);
    texts(ui, (X0 + 10.0, y, W - 20.0 - taken), &name, &part.path, &said, false)
}

/// A project to pick: a click ticks it, another takes that back.
fn other_row(ui: &Ui, now: i64, y: f32, p: &ProjectInfo, picked: bool) -> Result<()> {
    let hovered = ui.hit(X0, y, W, ROW_H, Action::Pick(p.path.clone()), p.name.as_str());
    ui.describe(|d| (d.kind, d.state, d.help) = (Kind::Switch, Some(picked), p.path.clone()));
    if !ui.shown(y, ROW_H) {
        return Ok(());
    }
    if let Some(c) = ui.c {
        if hovered || picked {
            c.fill_round_rect(X0, y, W, ROW_H, 6.0, ui.pal.row_hover);
        }
        let tick = ui.g.glyph(if picked { BOX_TICKED } else { BOX }, 16.0)?;
        let color = if picked { ui.pal.accent } else { ui.pal.text_dim };
        c.text(&tick, X0 + 10.0, y + (ROW_H - tick.height) / 2.0, color);
    }
    let mut said = about(p.sessions, p.last_at, now);
    if p.parts.len() > 1 {
        said = format!("{} · {said}", f("{0} folders", &[&p.parts.len()]));
    }
    texts(ui, (X0 + 38.0, y, W - 48.0), &p.name, &p.path, &said, hovered)
}

/// A row's name with its path below, and what's `said` of it at the right.
fn texts(ui: &Ui, (x, y, w): (f32, f32, f32), name: &str, path: &str, said: &str, hovered: bool) -> Result<()> {
    let Some(c) = ui.c.filter(|_| ui.shown(y, ROW_H)) else { return Ok(()) };
    let pal = ui.pal;
    let said = ui.text(said, 12.0, false, Some(w / 2.0))?;
    c.text(&said, x + w - said.width, y + (ROW_H - said.height) / 2.0, pal.text_dim);
    let room = Some(w - said.width - 16.0);
    let name = ui.text(name, 13.0, true, room)?;
    c.text(&name, x, y + 7.0, if hovered { pal.accent } else { pal.text });
    let path = ui.text(path, 12.0, false, room)?;
    c.text(&path, x, y + 9.0 + name.height, pal.text_dim);
    Ok(())
}
