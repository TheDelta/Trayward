//! The settings window's cards and controls: switches, segmented choices, buttons,
//! drop-down lists and text fields, laid out (and drawn, with a canvas) by `Layout`.

use super::forms::budget_tip;
use super::{Action, CARD_H, Field, GAP, NAV_W, PAD, SAME_SOUND, Select, WIDTH, destructive, thumb, view_h};
use crate::gfx::{self, Canvas, NORMAL};
use crate::hits::{self, Desc};
use crate::i18n::{t, tr};
use crate::settings::{Prefs, SoundChoice};
use crate::sound::{self, Kind};
use crate::theme::{Color, Palette};
use windows::core::Result;

/// A card with its buttons under the description.
const BUTTONS_CARD_H: f32 = 100.0;

/// A text field's box.
pub(super) const FIELD_H: f32 = 30.0;
/// A field's label above its box, and the gap between them.
pub(super) const FIELD_LABEL_H: f32 = 17.0;

const PLAY: char = '\u{E768}';
/// The "?" after a card's title that leads to its help.
const HELP: char = '\u{E9CE}';
/// How wide the help's hover box is.
const HELP_TIP_W: f32 = 300.0;
const FOLDER: char = '\u{E8B7}';
/// The icons of the Edit and Paste buttons.
const PENCIL: char = '\u{E70F}';
const CLIPBOARD: char = '\u{E77F}';
/// Segoe MDL2's waste bin, on Remove.
const BIN: char = '\u{E74D}';
/// Two turning arrows, on New certificate.
const RENEW: char = '\u{E72C}';
/// The arrow of a drop-down list.
const CHEVRON: char = '\u{E70D}';
/// The space between buttons side by side.
pub(super) const BUTTON_SPACE: f32 = 8.0;

/// The icon in front of a button's label, for the actions that have one.
fn button_icon(action: &Action) -> Option<char> {
    match action {
        Action::Edit(_) => Some(PENCIL),
        Action::PasteMailbox | Action::PasteForm | Action::PasteToken(..) => Some(CLIPBOARD),
        Action::RemovePush
        | Action::RemoveBroker
        | Action::RemoveToken(..)
        | Action::RemoveDevice(_)
        | Action::RemoveAllDevices
        | Action::ForgetWeb
        | Action::ClearActivity => Some(BIN),
        Action::RenewCertificate => Some(RENEW),
        _ => None,
    }
}

/// What a layout gives: the clickable areas, the text fields, and the
/// descriptions cut short, which show all of themselves on hover (DIPs).
#[derive(Default)]
pub(super) struct Drawn {
    pub(super) hits: Vec<Hit>,
    pub(super) fields: Vec<crate::edit::Want<Field>>,
    /// Where each field comes in the Tab order: before the hit at this index.
    pub(super) field_at: Vec<usize>,
    pub(super) tips: Vec<Rect>,
    /// Where the open drop-down list's options start in `hits`: over
    /// everything else, the only ones a click reaches while it's open.
    pub(super) top: Option<usize>,
    /// Its chosen option's hit.
    pub(super) chosen: Option<usize>,
    /// How high the whole page is, with what's scrolled out of view.
    pub(super) content_h: f32,
}

/// x, y, width, height (DIPs).
pub(super) type Rect = (f32, f32, f32, f32);

/// A card's title and description, translated: what screen readers say with its controls.
pub(super) type CardText = (String, String);

/// An option of a set of choices or a list: its label, what it does, whether it's chosen.
pub(super) type Choice = (String, Action, bool);

pub(super) fn inside((x, y, w, h): Rect, (px, py): (f32, f32)) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

/// How a card's description is drawn when it says how something stands.
#[derive(Clone, Copy)]
pub(super) struct DescStyle {
    pub(super) color: Color,
    /// A turning arrow in front of it (the angle): something is being looked for.
    pub(super) spin: Option<u16>,
}

pub(super) type Hit = crate::hits::Hit<Action>;

pub(super) struct Layout<'a> {
    pub(super) c: Option<&'a Canvas<'a>>,
    pub(super) g: std::rc::Rc<gfx::Gfx>,
    pub(super) pal: Palette,
    pub(super) hits: Vec<Hit>,
    /// Hovered hit index from the previous layout.
    pub(super) hover: Option<usize>,
    /// Cards go into this column (x, width) instead of the page's whole width.
    pub(super) column: Option<(f32, f32)>,
    /// The next card's description, drawn this way (taken by `card`).
    pub(super) desc_style: Option<DescStyle>,
    /// The next card's title and description are the user's: not translated, no help.
    pub(super) verbatim: bool,
    /// The next card's "?" is this topic's, not its title's (a card titled with a name).
    pub(super) help_topic: Option<&'static str>,
    /// The hovered "?": where it is and its short help, drawn last (on top).
    pub(super) help_tip: Option<(f32, f32, &'static str)>,
    /// The text fields laid out so far, and where each comes among the hits.
    pub(super) fields: Vec<crate::edit::Want<Field>>,
    pub(super) field_at: Vec<usize>,
    /// Where the mouse is (DIPs), for the tooltips of descriptions cut short.
    pub(super) mouse: Option<(f32, f32)>,
    /// The descriptions cut short so far.
    pub(super) tips: Vec<Rect>,
    /// The hovered one: where it is and all of it, in its colour; drawn last.
    pub(super) desc_tip: Option<(Rect, String, Color)>,
    /// The drop-down list that's open.
    pub(super) select: Option<Select>,
    /// Pointing at the daily budget's card: the card's place and this week's plan,
    /// drawn last (over everything).
    pub(super) budget_tip: Option<(Rect, Option<crate::forecast::Plan>)>,
    /// Its box and its options, drawn last (over everything), and its card's title and
    /// description (for screen readers).
    pub(super) popup: Option<(Rect, Vec<Choice>, Option<CardText>)>,
    /// The card laid out last: its title and description, translated. Screen readers
    /// say the title with the name of each of its controls, and the description after.
    pub(super) card: Option<CardText>,
    /// How far the page is scrolled: what's laid out is where it shows in the window.
    pub(super) scroll: f32,
    /// Where what's laid out ends so far (in the window).
    pub(super) bottom: f32,
}

#[cfg(test)]
thread_local! {
    /// The titles of cards laid out without a "?", for tests.
    pub(super) static NO_HELP: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Layout<'_> {
    pub(super) fn next_hovered(&self) -> bool {
        self.hover == Some(self.hits.len())
    }

    /// The page goes down to `y` at least.
    pub(super) fn reach(&mut self, y: f32) {
        self.bottom = self.bottom.max(y);
    }

    /// Words under the cards, from `y`, across the page.
    pub(super) fn note(&mut self, y: f32, text: &str) -> Result<()> {
        let x = NAV_W + PAD;
        let note = self.g.wrapped(text, 12.0, NORMAL, WIDTH - x - PAD - 8.0)?;
        if let Some(c) = self.c {
            c.text(&note, x + 4.0, y + 8.0, self.pal.text_dim);
        }
        self.reach(y + 8.0 + note.height);
        Ok(())
    }

    pub(super) fn push(&mut self, x: f32, y: f32, w: f32, h: f32, action: Action, desc: Desc) {
        self.reach(y + h);
        self.hits.push(Hit { desc, ..Hit::new(x, y, w, h, action, ()) });
    }

    /// What a screen reader says about a control showing `own` (translated) in the card
    /// laid out last: its name with the card's title after it (unless it's the card's own
    /// title, a switch's), the card's description as more about it.
    pub(super) fn desc(&self, own: &str, kind: hits::Kind, state: Option<bool>) -> Desc {
        in_card(&self.card, own, kind, state)
    }

    /// Whether the card titled `title`, whose own area comes after its "?"
    /// (if it has help), is hovered.
    fn card_hovered(&self, title: &str) -> bool {
        let help = !self.verbatim && crate::help::tip(title).is_some();
        self.hover == Some(self.hits.len() + usize::from(help))
    }

    /// A text field `w` wide with its label above it, from `y`; returns its height.
    /// The field itself is a child window over the box drawn here (see `edit.rs`).
    #[allow(clippy::too_many_arguments, reason = "a text field's position, size, text, state and action")]
    pub(super) fn field(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        id: Field,
        kind: crate::edit::Kind,
        hint: &str,
        text: &str,
    ) -> Result<f32> {
        let label = self.g.text(&tr(label), 12.0, NORMAL, Some(w))?;
        let by = y + FIELD_LABEL_H;
        if let Some(c) = self.c {
            c.text(&label, x + 2.0, y, self.pal.text_dim);
            c.fill_round_rect(x, by, w, FIELD_H, 4.0, self.pal.window);
            c.stroke_round_rect(x + 0.5, by + 0.5, w - 1.0, FIELD_H - 1.0, 4.0, 1.0, self.pal.divider.with_alpha(2.5));
        }
        // The edit control inside the box, its line centred (13 px text).
        let line = 18.0;
        self.field_at.push(self.hits.len());
        self.fields.push(crate::edit::Want {
            id,
            rect: (x + 9.0, by + (FIELD_H - line) / 2.0, w - 18.0, line),
            kind,
            hint: hint.to_string(),
            text: text.to_string(),
        });
        Ok(FIELD_LABEL_H + FIELD_H)
    }

    /// How wide the button for `label` and `action` is: its label, and its
    /// icon in front when it has one.
    pub(super) fn button_w(&self, label: &str, action: &Action) -> Result<f32> {
        let icon = button_icon(action).map(|i| self.g.glyph(i, 13.0)).transpose()?;
        Ok(self.g.text(&tr(label), 13.0, NORMAL, None)?.width + 24.0 + icon.map_or(0.0, |i| i.width + 7.0))
    }

    /// A button from `x` (or ending at `x` when `right`), centred on `cy`:
    /// primary (the main action, in the accent colour) or secondary (a quiet
    /// fill with an outline). Returns its width.
    pub(super) fn button(
        &mut self,
        x: f32,
        right: bool,
        cy: f32,
        label: &str,
        primary: bool,
        action: Action,
    ) -> Result<f32> {
        let text = self.g.text(&tr(label), 13.0, NORMAL, None)?;
        let icon = button_icon(&action).map(|i| self.g.glyph(i, 13.0)).transpose()?;
        let (w, h) = (self.button_w(label, &action)?, 30.0);
        let x = if right { x - w } else { x };
        let y = cy - h / 2.0;
        let hovered = self.next_hovered();
        if let Some(c) = self.c {
            let pal = self.pal;
            // Removing something: red, so it doesn't look like the others.
            let destructive = destructive(&action);
            if primary {
                c.fill_round_rect(x, y, w, h, 5.0, pal.accent.with_alpha(if hovered { 0.85 } else { 1.0 }));
            } else if destructive {
                c.fill_round_rect(x, y, w, h, 5.0, pal.crit.with_alpha(if hovered { 0.16 } else { 0.06 }));
                c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 5.0, 1.0, pal.crit);
            } else {
                c.fill_round_rect(x, y, w, h, 5.0, if hovered { pal.button_hover } else { pal.button });
                c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 5.0, 1.0, pal.divider.with_alpha(2.0));
            }
            let color = match (primary, destructive) {
                (true, _) => pal.on_accent,
                (false, true) => pal.crit,
                (false, false) => pal.button_text,
            };
            let mut tx = x + 12.0;
            if let Some(i) = &icon {
                c.text(i, tx, cy - i.height / 2.0, color);
                tx += i.width + 7.0;
            }
            c.text(&text, tx, cy - text.height / 2.0, color);
        }
        let desc = self.desc(&tr(label), hits::Kind::Button, None);
        self.push(x, y, w, h, action, desc);
        Ok(w)
    }

    /// The buttons under a form: Save and Cancel on the left, Paste on the right.
    pub(super) fn form_buttons(&mut self, x: f32, w: f32, cy: f32, paste: &str) -> Result<()> {
        let save = self.button(x, false, cy, "Save", true, Action::SaveForm)?;
        self.button(x + save + 8.0, false, cy, "Cancel", false, Action::CancelForm)?;
        self.button(x + w, true, cy, paste, false, Action::PasteForm)?;
        Ok(())
    }

    /// The hits, after drawing the open drop-down list and the hovered help's
    /// box on top of everything.
    pub(super) fn finish(mut self) -> Result<Drawn> {
        let (mut top, mut chosen_at) = (None, None);
        // (Without what lies over the page: the lists and tips below.)
        let content_h = (self.bottom + self.scroll + PAD).max(view_h());
        if let (Some(c), Some((top, h))) = (self.c, thumb(content_h, self.scroll)) {
            c.fill_round_rect(WIDTH - 9.0, top, 5.0, h, 2.5, self.pal.text_dim.with_alpha(0.45));
        }
        if let Some(((bx, by, bw, bh), options, card)) = self.popup.take() {
            let pad = 4.0;
            // Rows 30 high, lower when a long list wouldn't fit under or over its box.
            let rows = options.len() as f32;
            let space = (view_h() - 8.0 - (by + bh + 4.0)).max(by - 4.0 - 8.0);
            let ih =
                if rows * 30.0 + 2.0 * pad <= space { 30.0 } else { ((space - 2.0 * pad) / rows).clamp(20.0, 30.0) };
            let h = rows * ih + 2.0 * pad;
            // Under the box, or above it when there's no room.
            let ly = if by + bh + 4.0 + h <= view_h() - 8.0 { by + bh + 4.0 } else { (by - 4.0 - h).max(8.0) };
            let pal = self.pal;
            if let Some(c) = self.c {
                c.fill_round_rect(bx, ly, bw, h, 6.0, pal.window);
                c.stroke_round_rect(bx + 0.5, ly + 0.5, bw - 1.0, h - 1.0, 6.0, 1.0, pal.divider.with_alpha(2.5));
            }
            top = Some(self.hits.len());
            for (i, (label, action, chosen)) in options.into_iter().enumerate() {
                let iy = ly + pad + i as f32 * ih;
                let (ix, iw) = (bx + pad, bw - 2.0 * pad);
                let hovered = self.next_hovered();
                if let Some(c) = self.c {
                    if chosen {
                        c.fill_round_rect(ix, iy, iw, ih, 4.0, pal.row_hover.with_alpha(1.6));
                        c.fill_round_rect(ix, iy + 9.0, 3.0, ih - 18.0, 1.5, pal.accent);
                    } else if hovered {
                        c.fill_round_rect(ix, iy, iw, ih, 4.0, pal.row_hover);
                    }
                    let text = self.g.text(&tr(&label), 13.0, NORMAL, None)?;
                    c.text(&text, bx + 12.0, iy + (ih - text.height) / 2.0, pal.text);
                }
                if chosen {
                    chosen_at = Some(self.hits.len());
                }
                let desc = in_card(&card, &tr(&label), hits::Kind::Item, Some(chosen));
                self.push(ix, iy, iw, ih, action, desc);
            }
        }
        if let (Some(c), Some((card, plan)), None) = (self.c, self.budget_tip.take(), self.help_tip) {
            budget_tip(c, &self.g, &self.pal, card, plan.as_ref())?;
        }
        if let (Some(c), Some((x, y, tip))) = (self.c, self.help_tip) {
            let pal = self.pal;
            let text = self.g.wrapped(&tr(tip), 12.0, NORMAL, HELP_TIP_W - 24.0)?;
            let more = self.g.text(t("Click for the full help"), 11.0, NORMAL, None)?;
            let h = 12.0 + text.height + 6.0 + more.height + 10.0;
            // Below the "?", or above it when there's no room; inside the window.
            let bx = (x - 12.0).clamp(8.0, WIDTH - HELP_TIP_W - 8.0);
            let by = if y + 14.0 + h <= view_h() - 8.0 { y + 14.0 } else { (y - 10.0 - h).max(8.0) };
            c.fill_round_rect(bx, by, HELP_TIP_W, h, 6.0, pal.window);
            c.stroke_round_rect(bx + 0.5, by + 0.5, HELP_TIP_W - 1.0, h - 1.0, 6.0, 1.0, pal.divider.with_alpha(2.5));
            c.text(&text, bx + 12.0, by + 12.0, pal.text);
            c.text(&more, bx + 12.0, by + 12.0 + text.height + 6.0, pal.accent);
        }
        // A description cut short, in full: under it, or above it when there's no
        // room or a text field is there (the fields are windows: they'd cover it).
        if let (Some(c), Some(((ax, ay, aw, ah), full, color))) = (self.c, &self.desc_tip) {
            let pal = self.pal;
            let w = (self.g.text(full, 12.0, NORMAL, None)?.width + 24.0).min(aw.max(HELP_TIP_W)).min(WIDTH - 16.0);
            let text = self.g.wrapped(full, 12.0, NORMAL, w - 24.0)?;
            let h = text.height + 20.0;
            let bx = (ax - 12.0).clamp(8.0, WIDTH - w - 8.0);
            let below = ay + ah + 6.0;
            let covered = self.fields.iter().any(|f| {
                let (fx, fy, fw, fh) = f.rect;
                fx < bx + w && bx < fx + fw && fy - 8.0 < below + h && below < fy + fh + 8.0
            });
            let by = if below + h <= view_h() - 8.0 && !covered { below } else { (ay - 6.0 - h).max(8.0) };
            c.fill_round_rect(bx, by, w, h, 6.0, pal.window);
            c.stroke_round_rect(bx + 0.5, by + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, pal.divider.with_alpha(2.5));
            c.text(&text, bx + 12.0, by + 10.0, *color);
        }
        Ok(Drawn {
            hits: self.hits,
            fields: self.fields,
            field_at: self.field_at,
            tips: self.tips,
            top,
            chosen: chosen_at,
            content_h,
        })
    }

    /// A card with a title and a description, leaving `control_w` on the
    /// right for its control; returns its content box.
    pub(super) fn card(
        &mut self,
        y: f32,
        h: f32,
        title: &str,
        desc: &str,
        hovered: bool,
        control_w: f32,
    ) -> Result<(f32, f32, f32)> {
        let (x, w) = self.column.unwrap_or((NAV_W + PAD, WIDTH - NAV_W - 2.0 * PAD));
        let text_w = w - 36.0 - control_w;
        // The user's own text (an extension's label): as written, without help.
        let verbatim = std::mem::take(&mut self.verbatim);
        self.reach(y + h);
        let tr = |s: &str| if verbatim { s.to_string() } else { tr(s) };
        let topic = self.help_topic.take();
        let help = match topic {
            Some(topic) => crate::help::tip(topic),
            None if verbatim => None,
            None => crate::help::tip(title),
        };
        #[cfg(test)]
        if help.is_none() && !verbatim {
            NO_HELP.with(|n| n.borrow_mut().push(title.to_string()));
        }
        let help_title = topic.unwrap_or(title);
        self.card = Some((tr(title), tr(desc)));
        // Room for the "?" after the title.
        let title_w = text_w - if help.is_some() { 22.0 } else { 0.0 };
        let title = self.g.text(&tr(title), 14.0, NORMAL, Some(title_w))?;
        let style = self.desc_style.take();
        let spin =
            style.and_then(|s| s.spin).map(|a| self.g.text("↻", 12.0, NORMAL, None).map(|t| (t, a))).transpose()?;
        let indent = spin.as_ref().map_or(0.0, |(t, _)| t.width + 5.0);
        let full = tr(desc);
        let desc_w = text_w - indent;
        let desc = (!desc.is_empty()).then(|| self.g.text(&full, 12.0, NORMAL, Some(desc_w))).transpose()?;
        let block = title.height + desc.as_ref().map_or(0.0, |d| d.height + 1.0);
        let top = if h > CARD_H { y + 14.0 } else { y + (h - block) / 2.0 };
        // Cut short: all of it on hover.
        let cut_short = match &desc {
            Some(_) => self.g.text(&full, 12.0, NORMAL, None)?.width > desc_w + 0.5,
            None => false,
        };
        if let Some(d) = desc.as_ref().filter(|_| cut_short) {
            let area = (x + 18.0 + indent, top + title.height + 1.0, desc_w, d.height);
            self.tips.push(area);
            if self.mouse.is_some_and(|m| inside(area, m)) {
                let color = style.map_or(self.pal.text, |s| s.color);
                self.desc_tip = Some((area, full.to_string(), color));
            }
        }
        if let Some(c) = self.c {
            c.fill_round_rect(x, y, w, h, 6.0, if hovered { self.pal.card_hover } else { self.pal.card });
            c.text(&title, x + 18.0, top, self.pal.text);
            if let Some(d) = &desc {
                let color = style.map_or(self.pal.text_dim, |s| s.color);
                let dy = top + title.height + 1.0;
                if let Some((arrow, angle)) = &spin {
                    c.text_rotated(arrow, x + 18.0, dy + (d.height - arrow.height) / 2.0, color, f32::from(*angle));
                }
                c.text(d, x + 18.0 + indent, dy, color);
            }
        }
        if let Some(tip) = help {
            let url = crate::help::url(help_title);
            self.help_icon(url, tip, 12.0, x + 18.0 + title.width + 6.0, top + title.height / 2.0)?;
        }
        Ok((x, y, w))
    }

    /// The "?" from `x`, `size` high, centred on `cy`: its help on hover, its
    /// section of the help page (`url`) on click.
    pub(super) fn help_icon(&mut self, url: String, tip: &'static str, size: f32, x: f32, cy: f32) -> Result<()> {
        let hovered = self.next_hovered();
        let glyph = self.g.glyph(HELP, size)?;
        if let Some(c) = self.c {
            let color = if hovered { self.pal.accent } else { self.pal.text_dim };
            c.text(&glyph, x, cy - glyph.height / 2.0, color);
        }
        if hovered {
            self.help_tip = Some((x, cy, tip));
        }
        let desc = self.desc(t("Help"), hits::Kind::Link, None);
        self.push(x - 4.0, cy - 10.0, glyph.width + 8.0, 20.0, Action::Open(url), desc);
        Ok(())
    }

    /// A card whose whole area toggles a switch.
    pub(super) fn toggle_card(&mut self, y: f32, title: &str, desc: &str, on: bool, action: Action) -> Result<f32> {
        self.toggle_card_h(y, CARD_H, title, desc, on, action)
    }

    /// A toggle card `h` high.
    pub(super) fn toggle_card_h(
        &mut self,
        y: f32,
        h: f32,
        title: &str,
        desc: &str,
        on: bool,
        action: Action,
    ) -> Result<f32> {
        let hovered = self.card_hovered(title);
        // Room for the switch and its On/Off label.
        let (x, y, w) = self.card(y, h, title, desc, hovered, 80.0)?;
        let label = self.g.text(if on { t("On") } else { t("Off") }, 13.0, NORMAL, None)?;
        if let Some(c) = self.c {
            let (tw, th) = (40.0, 20.0);
            let tx = x + w - 18.0 - tw;
            let ty = y + (h - th) / 2.0;
            if on {
                c.fill_round_rect(tx, ty, tw, th, th / 2.0, self.pal.accent);
                c.fill_circle(tx + tw - th / 2.0, ty + th / 2.0, 6.0, self.pal.on_accent);
            } else {
                c.stroke_round_rect(tx + 0.5, ty + 0.5, tw - 1.0, th - 1.0, th / 2.0, 1.0, self.pal.stroke);
                c.fill_circle(tx + th / 2.0, ty + th / 2.0, 5.0, self.pal.stroke);
            }
            c.text(&label, tx - 10.0 - label.width, y + (h - label.height) / 2.0, self.pal.text);
        }
        // Named by its title (the card's), as laid out.
        let own = self.card.as_ref().map(|(title, _)| title.clone()).unwrap_or_default();
        let desc = self.desc(&own, hits::Kind::Switch, Some(on));
        self.push(x, y, w, h, action, desc);
        Ok(h + GAP)
    }

    /// Segmented choices, right-aligned at `right` (or left-aligned at `left`),
    /// centred on `cy`. Returns the width used.
    pub(super) fn segments(
        &mut self,
        left: Option<f32>,
        right: f32,
        cy: f32,
        options: &[(String, Action, bool)],
    ) -> Result<f32> {
        let texts =
            options.iter().map(|(o, _, _)| self.g.text(&tr(o), 13.0, NORMAL, None)).collect::<Result<Vec<_>>>()?;
        let widths: Vec<f32> = texts.iter().map(|t| t.width + 22.0).collect();
        let total: f32 = widths.iter().sum();
        let h = 30.0;
        let mut x = left.unwrap_or(right - total);
        let y = cy - h / 2.0;
        if let Some(c) = self.c {
            c.stroke_round_rect(x + 0.5, y + 0.5, total - 1.0, h - 1.0, 5.0, 1.0, self.pal.divider.with_alpha(2.5));
        }
        for ((t, w), (label, action, selected)) in texts.iter().zip(&widths).zip(options) {
            let hovered = self.next_hovered();
            if let Some(c) = self.c {
                if *selected {
                    c.fill_round_rect(x + 2.0, y + 2.0, w - 4.0, h - 4.0, 4.0, self.pal.accent);
                } else if hovered {
                    c.fill_round_rect(x + 2.0, y + 2.0, w - 4.0, h - 4.0, 4.0, self.pal.row_hover);
                }
                let color = if *selected { self.pal.on_accent } else { self.pal.text };
                c.text(t, x + (w - t.width) / 2.0, cy - t.height / 2.0, color);
            }
            let desc = self.desc(&tr(label), hits::Kind::Choice, Some(*selected));
            self.push(x, y, *w, h, action.clone(), desc);
            x += w;
        }
        Ok(total)
    }

    /// A card with segmented choices on the right.
    pub(super) fn choice_card(
        &mut self,
        y: f32,
        title: &str,
        desc: &str,
        options: &[(String, Action, bool)],
    ) -> Result<f32> {
        self.choice_card_h(y, CARD_H, title, desc, options)
    }

    /// A choice card `h` high.
    pub(super) fn choice_card_h(
        &mut self,
        y: f32,
        h: f32,
        title: &str,
        desc: &str,
        options: &[(String, Action, bool)],
    ) -> Result<f32> {
        let mut control_w = 0.0;
        for (o, _, _) in options {
            control_w += self.g.text(&tr(o), 13.0, NORMAL, None)?.width + 22.0;
        }
        let (x, y, w) = self.card(y, h, title, desc, false, control_w)?;
        self.segments(None, x + w - 18.0, y + h / 2.0, options)?;
        Ok(h + GAP)
    }

    /// A card with buttons on the right, each on its own; the ones marked
    /// `true` filled (the main one).
    pub(super) fn buttons_card(
        &mut self,
        y: f32,
        title: &str,
        desc: &str,
        buttons: &[(String, Action, bool)],
    ) -> Result<f32> {
        self.buttons_card_h(y, CARD_H, title, desc, buttons)
    }

    /// A buttons card `h` high.
    pub(super) fn buttons_card_h(
        &mut self,
        y: f32,
        h: f32,
        title: &str,
        desc: &str,
        buttons: &[(String, Action, bool)],
    ) -> Result<f32> {
        let mut control_w = BUTTON_SPACE * buttons.len().saturating_sub(1) as f32;
        for (label, action, _) in buttons {
            control_w += self.button_w(label, action)?;
        }
        let (x, y, w) = self.card(y, h, title, desc, false, control_w)?;
        self.buttons(x + w - 18.0 - control_w, y + h / 2.0, buttons)?;
        Ok(h + GAP)
    }

    /// A card with its buttons on a line of their own, under the description:
    /// for a description that needs the whole width (an address, a status).
    pub(super) fn buttons_below_card(
        &mut self,
        y: f32,
        title: &str,
        desc: &str,
        buttons: &[(String, Action, bool)],
    ) -> Result<f32> {
        let (x, y, _) = self.card(y, BUTTONS_CARD_H, title, desc, false, 0.0)?;
        self.buttons(x + 18.0, y + BUTTONS_CARD_H - 30.0, buttons)?;
        Ok(BUTTONS_CARD_H + GAP)
    }

    /// Buttons side by side from `x`, centred on `cy`.
    fn buttons(&mut self, mut x: f32, cy: f32, buttons: &[(String, Action, bool)]) -> Result<()> {
        for (label, action, primary) in buttons {
            x += self.button(x, false, cy, label, *primary, action.clone())? + BUTTON_SPACE;
        }
        Ok(())
    }

    /// A card `h` high with a drop-down list on the right: the chosen option in a box,
    /// all of them under it (over everything else) while it's open.
    #[allow(clippy::too_many_arguments, reason = "a card's place, height, texts, list and options")]
    pub(super) fn select_card_h(
        &mut self,
        y: f32,
        h: f32,
        title: &str,
        desc: &str,
        select: Select,
        options: &[(String, Action, bool)],
    ) -> Result<f32> {
        self.select_and_button_card(y, h, title, desc, select, options, None)
    }

    /// A card `h` high with a drop-down list on the right and, in front of it, a button of its own (if any).
    #[allow(clippy::too_many_arguments, reason = "a card's place, height, texts, list and button")]
    pub(super) fn select_and_button_card(
        &mut self,
        y: f32,
        h: f32,
        title: &str,
        desc: &str,
        select: Select,
        options: &[Choice],
        button: Option<Choice>,
    ) -> Result<f32> {
        let bw = self.select_w(options)?;
        let before = match &button {
            Some((label, action, _)) => self.button_w(label, action)? + BUTTON_SPACE,
            None => 0.0,
        };
        let (x, y, w) = self.card(y, h, title, desc, false, bw + before)?;
        let (bx, cy) = (x + w - 18.0 - bw, y + h / 2.0);
        self.buttons(bx - before, cy, button.as_slice())?;
        self.select_box(bx, cy, (bw, 30.0), select, options, None)?;
        Ok(h + GAP)
    }

    /// A card `h` high with a few small drop-down lists on the right, each with its
    /// label (`lists`: label, list, options) above it.
    pub(super) fn selects_card(
        &mut self,
        y: f32,
        h: f32,
        title: &str,
        desc: &str,
        lists: &[(&str, Select, Vec<Choice>)],
    ) -> Result<f32> {
        const SPACE: f32 = 8.0;
        let (bh, size) = (26.0, 11.0);
        // All as wide as the widest (its options or its label); narrower than elsewhere: short
        // options, side by side.
        let mut bw = 0.0f32;
        for (label, _, options) in lists {
            let label_w = self.g.text(&tr(label), size, NORMAL, None)?.width + 2.0;
            bw = bw.max(self.select_w_min(options, 0.0, 32.0)?.max(label_w));
        }
        let n = lists.len() as f32;
        let control_w = n * bw + SPACE * (n - 1.0).max(0.0);
        let (x, y, w) = self.card(y, h, title, desc, false, control_w)?;
        let mut bx = x + w - 18.0 - control_w;
        for (label, select, options) in lists {
            let text = self.g.text(&tr(label), size, NORMAL, None)?;
            let top = y + (h - text.height - 1.0 - bh) / 2.0;
            if let Some(c) = self.c {
                c.text(&text, bx + 2.0, top, self.pal.text_dim);
            }
            let cy = top + text.height + 1.0 + bh / 2.0;
            self.select_box(bx, cy, (bw, bh), *select, options, Some(label))?;
            bx += bw + SPACE;
        }
        Ok(h + GAP)
    }

    /// How wide a drop-down list's box is: its longest option and the arrow.
    fn select_w(&self, options: &[(String, Action, bool)]) -> Result<f32> {
        self.select_w_min(options, 120.0, 44.0)
    }

    /// The same, at least `min` wide, with `pad` around its text and arrow.
    fn select_w_min(&self, options: &[(String, Action, bool)], min: f32, pad: f32) -> Result<f32> {
        let mut widest = 0.0f32;
        for (label, _, _) in options {
            widest = widest.max(self.g.text(&tr(label), 13.0, NORMAL, None)?.width);
        }
        let chevron = self.g.glyph(CHEVRON, 10.0)?;
        Ok((widest + chevron.width + pad).max(min))
    }

    /// A drop-down list's box from `bx`, `size` (width, height), centred on `cy`;
    /// `name`: its own name in its card (of several), else it's named by the card's title.
    fn select_box(
        &mut self,
        bx: f32,
        cy: f32,
        (bw, bh): (f32, f32),
        select: Select,
        options: &[(String, Action, bool)],
        name: Option<&str>,
    ) -> Result<()> {
        let chevron = self.g.glyph(CHEVRON, 10.0)?;
        let by = cy - bh / 2.0;
        let open = self.select == Some(select);
        let hovered = self.next_hovered();
        let chosen = options.iter().find(|o| o.2).map(|o| tr(&o.0)).unwrap_or_default();
        let label = self.g.text(&chosen, 13.0, NORMAL, None)?;
        if let Some(c) = self.c {
            let pal = self.pal;
            c.fill_round_rect(bx, by, bw, bh, 4.0, if hovered { pal.row_hover } else { pal.window });
            let border = if open { pal.accent } else { pal.divider.with_alpha(2.5) };
            c.stroke_round_rect(bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 4.0, 1.0, border);
            c.text(&label, bx + 12.0, by + (bh - label.height) / 2.0, pal.text);
            c.text(&chevron, bx + bw - 14.0 - chevron.width, by + (bh - chevron.height) / 2.0, pal.text_dim);
        }
        // Named by its card's title (or its own label, with the title); what's chosen is its value.
        let title = self.card.as_ref().map(|(title, _)| title.clone()).unwrap_or_default();
        let own = name.map_or(title, tr);
        let desc = Desc { value: chosen, ..self.desc(&own, hits::Kind::Select, Some(open)) };
        self.push(bx, by, bw, bh, Action::Select(select), desc);
        if open {
            // Its options are named with the list's own label, if it has one.
            let card = match (name, &self.card) {
                (Some(name), Some((_, desc))) => Some((tr(name), desc.clone())),
                _ => self.card.clone(),
            };
            self.popup = Some(((bx, by, bw, bh), options.to_vec(), card));
        }
        Ok(())
    }

    /// A small round icon button.
    fn icon_button(&mut self, cx: f32, cy: f32, glyph: char, name: &str, action: Action) -> Result<()> {
        let hovered = self.next_hovered();
        let t = self.g.glyph(glyph, 14.0)?;
        let r = 15.0;
        if let Some(c) = self.c {
            if hovered {
                c.fill_circle(cx, cy, r, self.pal.row_hover);
            }
            c.stroke_circle(cx, cy, r - 0.5, 1.0, self.pal.divider.with_alpha(2.5));
            c.text(&t, cx - t.width / 2.0, cy - t.height / 2.0, self.pal.text);
        }
        let desc = self.desc(name, hits::Kind::Button, None);
        self.push(cx - r, cy - r, 2.0 * r, 2.0 * r, action, desc);
        Ok(())
    }

    /// A sound's card, `h` high: what it is on the left; its sound in a drop-down
    /// list on the right, with Play in front (and the folder, for a file of the user's).
    pub(super) fn sound_card(&mut self, y: f32, h: f32, title: &str, kind: Kind, p: &Prefs) -> Result<f32> {
        // The cache's sound can be the "needs you" one.
        let same = kind == Kind::Cache && p.cache_sound.is_none();
        let (from, choice) = p.sound(kind);
        let desc = match &choice {
            // In English: the card translates it.
            _ if same => "Same as when a session needs you".to_string(),
            SoundChoice::Off => "No sound".to_string(),
            SoundChoice::Builtin(n) => {
                sound::descriptions(from).get(usize::from(n.saturating_sub(1))).copied().unwrap_or_default().to_string()
            }
            SoundChoice::File(path) => path.rsplit(['\\', '/']).next().unwrap_or(path).to_string(),
        };
        let mut options = Vec::new();
        if kind == Kind::Cache {
            options.push(("Same as \"needs you\"".to_string(), Action::Sound(kind, SAME_SOUND), same));
        }
        options.push(("Off".to_string(), Action::Sound(kind, 0), !same && choice == SoundChoice::Off));
        for (i, name) in sound::names(kind).iter().enumerate() {
            let n = i as u8 + 1;
            options.push((name.to_string(), Action::Sound(kind, n), !same && choice == SoundChoice::Builtin(n)));
        }
        let file = !same && matches!(choice, SoundChoice::File(_));
        options.push(("Custom".into(), Action::Sound(kind, 4), file));
        let bw = self.select_w(&options)?;
        let icons = 38.0 * (f32::from(u8::from(choice != SoundChoice::Off)) + f32::from(u8::from(file)));
        let (x, y, w) = self.card(y, h, title, &desc, false, bw + icons)?;
        let cy = y + h / 2.0;
        let bx = x + w - 18.0 - bw;
        let mut ix = bx - 8.0 - 15.0;
        if file {
            self.icon_button(ix, cy, FOLDER, t("Choose a sound file"), Action::ChooseFile(kind))?;
            ix -= 38.0;
        }
        if choice != SoundChoice::Off {
            self.icon_button(ix, cy, PLAY, t("Play"), Action::Play(kind))?;
        }
        self.select_box(bx, cy, (bw, 30.0), Select::Sound(kind), &options, None)?;
        Ok(h + GAP)
    }
}

/// What a screen reader says about a control showing `own` in `card` (its title and
/// description): see [`Layout::desc`].
fn in_card(card: &Option<CardText>, own: &str, kind: hits::Kind, state: Option<bool>) -> Desc {
    let (name, help) = match card {
        Some((title, desc)) if title != own && !own.is_empty() => (format!("{own} ({title})"), desc.clone()),
        Some((title, desc)) => (title.clone(), desc.clone()),
        None => (own.to_string(), String::new()),
    };
    Desc { name, help, kind, state, value: String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_window::status::tone_color;
    use crate::settings_window::{Form, Status, Tone};
    use crate::theme;

    #[test]
    fn each_tone_has_its_colour_and_removing_is_red() {
        let pal = &theme::palette(true);
        let colors: Vec<Color> =
            [Tone::Plain, Tone::Busy, Tone::Good, Tone::Warn, Tone::Bad].iter().map(|&t| tone_color(pal, t)).collect();
        assert_eq!(colors, [pal.text_dim, pal.accent, pal.done, pal.warn, pal.crit]);
        use crate::forge::Forge;
        for action in
            [Action::RemovePush, Action::RemoveBroker, Action::RemoveToken(Forge::GitHub, "github.com".into())]
        {
            assert!(destructive(&action));
            assert_eq!(button_icon(&action), Some(BIN));
        }
        assert!(!destructive(&Action::TestPush));
        assert_eq!(button_icon(&Action::TestPush), None);
        assert_eq!(button_icon(&Action::Edit(Form::Broker { tls: true })), Some(PENCIL));
        for action in [Action::PasteMailbox, Action::PasteForm, Action::PasteToken(Forge::GitLab, "x".into())] {
            assert_eq!(button_icon(&action), Some(CLIPBOARD));
        }
        assert_eq!(Status::bad("x"), Status::new(Tone::Bad, "x"));
    }
}
