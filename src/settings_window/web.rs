//! The web companion's page: where it listens (and its port), pairing a phone, sending
//! text from the phone (and its PIN), the paired devices, the certificate.

use super::layout::{BUTTON_SPACE, DescStyle, FIELD_H, Layout, inside};
use super::status::tone_color;
use super::{Action, ActivityRow, DeviceRow, Field, Form, GAP, Model, NAV_W, PAD, Tone, WIDTH};
use crate::gfx::{NORMAL, SEMIBOLD};
use crate::i18n::{f, t, tr};
use crate::web::companion::PORTS;
use crate::web_companion;
use windows::core::Result;

/// The page's cards with a control on the right.
const H: f32 = super::CARD_H;
/// A paired device's row.
const ROW_H: f32 = 38.0;
/// Rows on a page of the list; Older and Newer show the others.
pub(super) const DEVICE_ROWS: usize = 5;
/// An entry of the activity log.
const ACTIVITY_ROW_H: f32 = 34.0;
/// The activity log's entries on a page of it.
pub(super) const ACTIVITY_ROWS: usize = 10;

/// Lays out (and draws) the page from `y`, with `form` open.
pub(super) fn page(l: &mut Layout, m: &Model, mut y: f32, form: Option<Form>) -> Result<()> {
    let web = &m.web;
    // The activity log, in place of the cards.
    if let Some(Form::WebActivity(at)) = form {
        return activity(l, &web.activity, at, y);
    }
    if form == Some(Form::WebPort) {
        y += port_form(l, y, m.prefs.web_port, web.note.as_deref())?;
    } else {
        let status = web_companion::status(&web.state);
        l.desc_style = Some(DescStyle { color: tone_color(&l.pal, status.tone), spin: None });
        // Pairing needs it to listen: its button is there only then.
        let mut buttons = vec![("Port".to_string(), Action::Edit(Form::WebPort), false)];
        if web.state.listening() {
            buttons.push(("Pair a phone".to_string(), Action::PairPhone, true));
        }
        y += l.buttons_card_h(y, H, "Address", &status.text, &buttons)?;
    }
    y += if form == Some(Form::WebPin) {
        pin_form(l, y, web.pin_set, web.note.as_deref())?
    } else {
        send_card(l, y, m.prefs.web_send, web.pin_set)?
    };
    y += answer_card(l, y, m.prefs.web_answer, m.prefs.web_send)?;
    let at = match form {
        Some(Form::WebDevices(at)) => at,
        _ => 0,
    };
    y = devices(l, &web.devices, at, m.prefs.web_send, web.state.listening(), y)?;
    certificate(l, m, y)?;
    Ok(())
}

/// Sending text from the phone: how it stands, its PIN, and Off / On.
fn send_card(l: &mut Layout, y: f32, on: bool, pin_set: bool) -> Result<f32> {
    let title = "Send from the phone (experimental)";
    let desc = match (on, pin_set) {
        (true, _) => {
            l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Warn), spin: None });
            t("On · allowed phones type into sessions")
        }
        (false, true) => t("Off · PIN set"),
        (false, false) => t("Off · needs a PIN"),
    };
    let options = [("Off".to_string(), Action::WebSend(false), !on), ("On".to_string(), Action::WebSend(true), on)];
    let mut segments_w = 0.0;
    for (o, _, _) in &options {
        segments_w += l.g.text(&crate::i18n::tr(o), 13.0, NORMAL, None)?.width + 22.0;
    }
    let pin = Action::Edit(Form::WebPin);
    let pin_w = l.button_w("PIN", &pin)?;
    let (x, y, w) = l.card(y, H, title, desc, false, pin_w + BUTTON_SPACE + segments_w)?;
    let cy = y + H / 2.0;
    let right = x + w - 18.0;
    l.segments(None, right, cy, &options)?;
    l.button(right - segments_w - BUTTON_SPACE - pin_w, false, cy, "PIN", false, pin)?;
    Ok(H + GAP)
}

/// Answering a session's dialogs from the phone: how it stands, and Off / On.
fn answer_card(l: &mut Layout, y: f32, on: bool, sending: bool) -> Result<f32> {
    let title = "Answer from the phone (experimental)";
    let desc = match (on, sending) {
        (true, true) => {
            l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Warn), spin: None });
            t("On · allowed phones answer a session's dialogs")
        }
        (true, false) => {
            l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Info), spin: None });
            t("On · works while sending is on")
        }
        (false, _) => t("Off · a session's dialogs are answered here"),
    };
    let options = [("Off".to_string(), Action::WebAnswer(false), !on), ("On".to_string(), Action::WebAnswer(true), on)];
    let mut segments_w = 0.0;
    for (o, _, _) in &options {
        segments_w += l.g.text(&crate::i18n::tr(o), 13.0, NORMAL, None)?.width + 22.0;
    }
    let (x, y, w) = l.card(y, H, title, desc, false, segments_w)?;
    l.segments(None, x + w - 18.0, y + H / 2.0, &options)?;
    Ok(H + GAP)
}

/// The sending card while its PIN is typed: the PIN in a field (dots), Save and Cancel;
/// what was wrong with the last one, in red.
fn pin_form(l: &mut Layout, y: f32, pin_set: bool, note: Option<&str>) -> Result<f32> {
    let desc = match note {
        Some(note) => {
            l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Bad), spin: None });
            note.to_string()
        }
        None if pin_set => t("Replaces the old one").to_string(),
        None => f("{0} characters or more", &[&crate::web::send::PIN_MIN]),
    };
    let save_w = l.button_w("Save", &Action::SaveForm)?;
    let cancel_w = l.button_w("Cancel", &Action::CancelForm)?;
    let field_w = 90.0;
    let control_w = field_w + 2.0 * BUTTON_SPACE + save_w + cancel_w;
    l.help_topic = Some("Send from the phone (experimental)");
    let (x, y, w) = l.card(y, H, "PIN for sending", &desc, false, control_w)?;
    let cy = y + H / 2.0;
    let mut bx = x + w - 18.0 - control_w;
    let by = cy - FIELD_H / 2.0;
    if let Some(c) = l.c {
        c.fill_round_rect(bx, by, field_w, FIELD_H, 4.0, l.pal.window);
        c.stroke_round_rect(bx + 0.5, by + 0.5, field_w - 1.0, FIELD_H - 1.0, 4.0, 1.0, l.pal.divider.with_alpha(2.5));
    }
    let line = 18.0;
    l.field_at.push(l.hits.len());
    l.fields.push(crate::edit::Want {
        id: Field::WebPin,
        rect: (bx + 9.0, cy - line / 2.0, field_w - 18.0, line),
        kind: crate::edit::Kind::Password,
        hint: t("PIN").to_string(),
        text: String::new(),
    });
    bx += field_w + BUTTON_SPACE;
    bx += l.button(bx, false, cy, "Save", true, Action::SaveForm)? + BUTTON_SPACE;
    l.button(bx, false, cy, "Cancel", false, Action::CancelForm)?;
    Ok(H + GAP)
}

/// The Address card while its port is edited: the port in a field, Save and Cancel; what
/// was wrong with the last one typed, in red.
fn port_form(l: &mut Layout, y: f32, port: u16, note: Option<&str>) -> Result<f32> {
    let desc = match note {
        Some(note) => {
            l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Bad), spin: None });
            note.to_string()
        }
        // The default shows in the field when it's empty.
        None => f("Port {0} to {1}", &[PORTS.start(), PORTS.end()]),
    };
    let save_w = l.button_w("Save", &Action::SaveForm)?;
    let cancel_w = l.button_w("Cancel", &Action::CancelForm)?;
    let field_w = 76.0;
    let control_w = field_w + 2.0 * BUTTON_SPACE + save_w + cancel_w;
    let (x, y, w) = l.card(y, H, "Address", &desc, false, control_w)?;
    let cy = y + H / 2.0;
    let mut bx = x + w - 18.0 - control_w;
    let by = cy - FIELD_H / 2.0;
    if let Some(c) = l.c {
        c.fill_round_rect(bx, by, field_w, FIELD_H, 4.0, l.pal.window);
        c.stroke_round_rect(bx + 0.5, by + 0.5, field_w - 1.0, FIELD_H - 1.0, 4.0, 1.0, l.pal.divider.with_alpha(2.5));
    }
    let line = 18.0;
    l.field_at.push(l.hits.len());
    l.fields.push(crate::edit::Want {
        id: Field::WebPort,
        rect: (bx + 9.0, cy - line / 2.0, field_w - 18.0, line),
        kind: crate::edit::Kind::Number,
        hint: crate::web::server::PORT.to_string(),
        text: port.to_string(),
    });
    bx += field_w + BUTTON_SPACE;
    bx += l.button(bx, false, cy, "Save", true, Action::SaveForm)? + BUTTON_SPACE;
    l.button(bx, false, cy, "Cancel", false, Action::CancelForm)?;
    Ok(H + GAP)
}

/// The paired devices, page `at` of them (0: the newest): a heading with its help and
/// Remove all, then a row each (its name, when it was paired and last seen, Remove; while
/// sending is on, whether it may send, and Allow or Stop), or that there are none; with more
/// than a page, which of how many it shows, with Newer and Older. Where it ends.
fn devices(l: &mut Layout, rows: &[DeviceRow], at: usize, sending: bool, listening: bool, y: f32) -> Result<f32> {
    let pal = l.pal;
    let (x, w) = (NAV_W + PAD, WIDTH - NAV_W - 2.0 * PAD);
    let top = y;
    // One card: its head (the title, "?", Remove all), a line, then a row per phone.
    let head_h = 36.0;
    let pages = rows.len().div_ceil(DEVICE_ROWS).max(1);
    let at = at.min(pages - 1);
    let page: Vec<&DeviceRow> = rows.iter().skip(at * DEVICE_ROWS).take(DEVICE_ROWS).collect();
    // A page's room stays the same, so Newer and Older don't move under the mouse.
    let slots = if pages > 1 { DEVICE_ROWS } else { page.len().max(1) };
    let foot_h = if pages > 1 { 34.0 } else { 0.0 };
    let card_h = head_h + slots as f32 * ROW_H + foot_h + 6.0;
    l.reach(y + card_h);
    if let Some(c) = l.c {
        c.fill_round_rect(x, y, w, card_h, 6.0, pal.card);
        c.line(x + 12.0, y + head_h, x + w - 12.0, y + head_h, 1.0, pal.divider.with_alpha(2.5));
    }
    let title = l.g.text(&tr("Paired devices"), 14.0, NORMAL, None)?;
    let cy = y + head_h / 2.0;
    if let Some(c) = l.c {
        c.text(&title, x + 18.0, cy - title.height / 2.0, pal.text);
    }
    l.card = Some((tr("Paired devices"), String::new()));
    if let Some(tip) = crate::help::tip("Paired devices") {
        l.help_icon(crate::help::url("Paired devices"), tip, 12.0, x + 18.0 + title.width + 6.0, cy)?;
    }
    // What phones did and tried; then removing all of them, which is for more than one.
    let mut right = x + w - 18.0;
    if rows.len() > 1 {
        right -= l.button(right, true, cy, "Remove all", false, Action::RemoveAllDevices)? + BUTTON_SPACE;
    }
    l.button(right, true, cy, "Activity", false, Action::ShowActivity(0))?;
    let mut y = y + head_h + 3.0;
    if rows.is_empty() {
        let none = l.g.text(t("No phone paired yet."), 12.0, NORMAL, None)?;
        if let Some(c) = l.c {
            c.text(&none, x + 18.0, y + (ROW_H - none.height) / 2.0, pal.text_dim);
        }
        y += ROW_H;
    }
    for row in page {
        let mut detail = f("Paired {0} · {1}", &[&row.paired, &row.seen]);
        // While it may send: that (or when it last did) in place of when it was paired.
        if sending && row.may_send {
            detail = match &row.sent {
                Some(sent) => f("{0} · {1}", &[&row.seen, sent]),
                None => f("{0} · may send", &[&row.seen]),
            };
        }
        let remove_w = l.button_w("Remove", &Action::RemoveDevice(row.id.clone()))?;
        // While sending is on: Allow sending (only while it listens: the server gives the
        // right), or Stop sending.
        let allow = (sending && (row.may_send || listening)).then(|| {
            let label = if row.may_send { "Stop sending" } else { "Allow sending" };
            (label, Action::MaySend(row.id.clone(), !row.may_send))
        });
        let allow_w = match &allow {
            Some((label, action)) => l.button_w(label, action)? + BUTTON_SPACE,
            None => 0.0,
        };
        let text_w = w - 36.0 - remove_w - allow_w - 12.0;
        // The name (as long as it fits), and under it when it was paired and seen.
        let name = l.g.text(&row.name, 13.0, SEMIBOLD, Some(text_w))?;
        let info = l.g.text(&detail, 11.0, NORMAL, Some(text_w))?;
        let mid = y + ROW_H / 2.0;
        let top = mid - (name.height + info.height) / 2.0;
        if let Some(c) = l.c {
            c.text(&name, x + 18.0, top, pal.text);
            c.text(&info, x + 18.0, top + name.height, pal.text_dim);
        }
        // Screen readers: "Remove (Pixel 9)", and when it was paired and seen.
        if let Some((label, action)) = allow {
            l.card = Some((row.name.clone(), detail.clone()));
            l.button(x + w - 18.0 - remove_w - BUTTON_SPACE, true, mid, label, false, action)?;
        }
        l.card = Some((row.name.clone(), detail));
        l.button(x + w - 18.0, true, mid, "Remove", false, Action::RemoveDevice(row.id.clone()))?;
        y += ROW_H;
    }
    // Which phones, of how many; Newer and Older.
    if pages > 1 {
        let fy = top + card_h - 3.0 - foot_h / 2.0;
        let first = at * DEVICE_ROWS + 1;
        let last = (first + DEVICE_ROWS - 1).min(rows.len());
        let which = l.g.text(&f("{0}–{1} of {2}", &[&first, &last, &rows.len()]), 11.0, NORMAL, None)?;
        if let Some(c) = l.c {
            c.text(&which, x + 18.0, fy - which.height / 2.0, pal.text_dim);
        }
        l.card = Some((tr("Paired devices"), String::new()));
        let mut right = x + w - 18.0;
        if at + 1 < pages {
            right -= l.button(right, true, fy, "Older", false, Action::ShowDevices(at + 1))? + BUTTON_SPACE;
        }
        if at > 0 {
            l.button(right, true, fy, "Newer", false, Action::ShowDevices(at - 1))?;
        }
    }
    Ok(top + card_h + GAP)
}

/// The activity log, page `at` of it (0: the newest): a heading with its help, Clear log and
/// Back; an entry a row (a dot in its tone, who did what, and when, where, why not, how often;
/// all of it on hover when it's cut short), or that there's none; then which of how many it
/// shows, with Newer and Older.
fn activity(l: &mut Layout, rows: &[ActivityRow], at: usize, y: f32) -> Result<()> {
    let pal = l.pal;
    let (x, w) = (NAV_W + PAD, WIDTH - NAV_W - 2.0 * PAD);
    let pages = rows.len().div_ceil(ACTIVITY_ROWS).max(1);
    let at = at.min(pages - 1);
    let shown: Vec<&ActivityRow> = rows.iter().skip(at * ACTIVITY_ROWS).take(ACTIVITY_ROWS).collect();
    let (head_h, foot_h) = (36.0, 36.0);
    let card_h = head_h + 3.0 + ACTIVITY_ROWS as f32 * ACTIVITY_ROW_H + foot_h;
    l.reach(y + card_h);
    if let Some(c) = l.c {
        c.fill_round_rect(x, y, w, card_h, 6.0, pal.card);
        c.line(x + 12.0, y + head_h, x + w - 12.0, y + head_h, 1.0, pal.divider.with_alpha(2.5));
    }
    let title = l.g.text(&tr("Phone activity"), 14.0, NORMAL, None)?;
    let cy = y + head_h / 2.0;
    if let Some(c) = l.c {
        c.text(&title, x + 18.0, cy - title.height / 2.0, pal.text);
    }
    l.card = Some((tr("Phone activity"), String::new()));
    if let Some(tip) = crate::help::tip("Phone activity") {
        l.help_icon(crate::help::url("Phone activity"), tip, 12.0, x + 18.0 + title.width + 6.0, cy)?;
    }
    let mut right = x + w - 18.0;
    right -= l.button(right, true, cy, "Back", false, Action::CancelForm)? + BUTTON_SPACE;
    if !rows.is_empty() {
        l.button(right, true, cy, "Clear log", false, Action::ClearActivity)?;
    }
    let mut ry = y + head_h + 3.0;
    if rows.is_empty() {
        let none = l.g.text(t("Nothing yet: what phones send, answer or try shows here."), 12.0, NORMAL, None)?;
        if let Some(c) = l.c {
            c.text(&none, x + 18.0, ry + (ACTIVITY_ROW_H - none.height) / 2.0, pal.text_dim);
        }
    }
    let text_x = x + 34.0;
    let text_w = w - 34.0 - 18.0;
    for row in shown {
        let headline = l.g.text(&row.headline, 12.0, SEMIBOLD, Some(text_w))?;
        let detail = l.g.text(&row.detail, 11.0, NORMAL, Some(text_w))?;
        let top = ry + (ACTIVITY_ROW_H - headline.height - detail.height) / 2.0;
        let color = tone_color(&pal, row.tone);
        if let Some(c) = l.c {
            c.fill_round_rect(x + 18.0, top + headline.height / 2.0 - 4.0, 8.0, 8.0, 4.0, color);
            c.text(&headline, text_x, top, pal.text);
            c.text(&detail, text_x, top + headline.height, pal.text_dim);
        }
        // For screen readers: who did what, then the rest; nothing to click.
        let desc = crate::hits::Desc {
            name: row.headline.clone(),
            help: row.detail.clone(),
            kind: crate::hits::Kind::Info,
            ..Default::default()
        };
        l.push(x + 12.0, ry, w - 24.0, ACTIVITY_ROW_H, Action::Entry, desc);
        // Cut short: all of it on hover, as a card's description.
        let cut = l.g.text(&row.headline, 12.0, SEMIBOLD, None)?.width > text_w + 0.5
            || l.g.text(&row.detail, 11.0, NORMAL, None)?.width > text_w + 0.5;
        if cut {
            let area = (text_x, top, text_w, headline.height + detail.height);
            l.tips.push(area);
            if l.mouse.is_some_and(|m| inside(area, m)) {
                l.desc_tip = Some((
                    area,
                    format!(
                        "{}
{}",
                        row.headline, row.detail
                    ),
                    pal.text,
                ));
            }
        }
        ry += ACTIVITY_ROW_H;
    }
    // Which entries, of how many; Newer and Older.
    let fy = y + card_h - foot_h / 2.0;
    if !rows.is_empty() {
        let first = at * ACTIVITY_ROWS + 1;
        let last = (first + ACTIVITY_ROWS - 1).min(rows.len());
        let which = l.g.text(&f("{0}–{1} of {2}", &[&first, &last, &rows.len()]), 11.0, NORMAL, None)?;
        if let Some(c) = l.c {
            c.text(&which, x + 18.0, fy - which.height / 2.0, pal.text_dim);
        }
    }
    l.card = Some((tr("Phone activity"), String::new()));
    let mut right = x + w - 18.0;
    if at + 1 < pages {
        right -= l.button(right, true, fy, "Older", false, Action::ShowActivity(at + 1))? + BUTTON_SPACE;
    }
    if at > 0 {
        l.button(right, true, fy, "Newer", false, Action::ShowActivity(at - 1))?;
    }
    Ok(())
}

/// The certificate's card: the CA's fingerprint and until when it's valid, then New
/// certificate and Forget everything on a line of their own.
fn certificate(l: &mut Layout, m: &Model, y: f32) -> Result<()> {
    let desc = match web_companion::cert_line(m.web.state.cert.as_ref()) {
        Some((fingerprint, until)) => f("CA {0} · valid until {1}", &[&fingerprint, &until]),
        None => t("Made when the web companion first listens").to_string(),
    };
    let buttons = [
        ("New certificate".to_string(), Action::RenewCertificate, false),
        ("Forget everything".to_string(), Action::ForgetWeb, false),
    ];
    l.buttons_below_card(y, "Certificate", &desc, &buttons)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::layout::Drawn;
    use super::super::pages::render;
    use super::super::tests::model;
    use super::super::{HEIGHT, Web, destructive, page, page_shown};
    use super::*;
    use crate::gfx;
    use crate::hits::Kind;
    use crate::i18n::{self, Choice};
    use crate::web::companion::{Failure, Phase, State};

    fn with(web: Web) -> Model {
        Model { web, ..model() }
    }

    fn rows(n: usize) -> Vec<DeviceRow> {
        (0..n)
            .map(|i| DeviceRow {
                id: format!("d{i}"),
                name: format!("Phone {i}"),
                paired: "12 Nov".into(),
                seen: "seen 4m ago".into(),
                may_send: i == 0,
                sent: (i == 0).then(|| "sent 2m ago".into()),
            })
            .collect()
    }

    /// Laid out and drawn (dark, light; 100 and 150 %): the same areas, inside the window,
    /// nothing cut off.
    fn draw(m: &Model, form: Option<Form>) -> Drawn {
        let laid = render(None, m, page::WEB, None, form, None, None).unwrap();
        for (dark, scale) in [(true, 1.0f32), (false, 1.5)] {
            let m = Model { dark, ..m.clone() };
            let mut drawn = None;
            let (w, h) = ((WIDTH * scale) as i32, (HEIGHT * scale) as i32);
            let px = gfx::testing::offscreen(w, h, 96.0 * scale, |c| {
                drawn = Some(render(Some(c), &m, page::WEB, None, form, None, None).unwrap());
            })
            .unwrap();
            assert!(gfx::testing::drew(&px));
            let at = |d: &Drawn| d.hits.iter().map(|h| (h.action.clone(), h.y)).collect::<Vec<_>>();
            assert_eq!(at(&drawn.unwrap()), at(&laid));
        }
        let bottom = laid.hits.iter().map(|h| h.y + h.h).fold(0.0, f32::max);
        assert!(bottom <= laid.content_h, "ends at {bottom}");
        let cut = gfx::take_cut();
        assert!(cut.is_empty(), "cut off: {cut:?}");
        laid
    }

    fn has(d: &Drawn, action: &Action) -> bool {
        d.hits.iter().any(|h| h.action == *action)
    }

    /// Up to two devices, each with Remove (red, named by the device); more on further pages;
    /// Remove all only for more than one.
    #[test]
    fn lists_the_paired_devices() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for n in [0, 1, 3, 5] {
                let m = with(Web { devices: rows(n), ..model().web });
                let d = draw(&m, None);
                let removes: Vec<_> = d.hits.iter().filter(|h| matches!(h.action, Action::RemoveDevice(_))).collect();
                assert_eq!(removes.len(), n.min(DEVICE_ROWS), "{n}");
                assert_eq!(has(&d, &Action::RemoveAllDevices), n > 1, "for more than one");
                assert_eq!(has(&d, &Action::ShowDevices(1)), n > DEVICE_ROWS, "Older for more than a page");
                assert!(removes.iter().all(|h| destructive(&h.action)));
                if lang == Choice::English && n > 0 {
                    let first = &removes[0].desc;
                    assert_eq!(first.name, "Remove (Phone 0)");
                    assert_eq!(first.help, "Paired 12 Nov · seen 4m ago");
                }
            }
        }
        i18n::set(Choice::English);
    }

    /// More phones than a page: Older and Newer reach every one, each with its Remove and,
    /// while sending is on, its right to send; which of how many shows. The keyboard and
    /// screen readers reach the buttons; the page fits, whatever it shows.
    #[test]
    fn every_paired_device_can_be_reached() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let prefs = crate::settings::Prefs { web_send: true, ..model().prefs };
            let m = Model { prefs, web: Web { devices: rows(2 * DEVICE_ROWS + 1), ..model().web }, ..model() };
            let mut reached = Vec::new();
            for at in 0..3 {
                let d = draw(&m, Some(Form::WebDevices(at)));
                for h in &d.hits {
                    if let Action::RemoveDevice(id) = &h.action {
                        reached.push(id.clone());
                        assert!(has(&d, &Action::MaySend(id.clone(), id != "d0")), "{id}: its right");
                    }
                }
                assert_eq!(has(&d, &Action::ShowDevices(at + 1)), at < 2, "Older on {at}");
                assert_eq!(has(&d, &Action::ShowDevices(at.wrapping_sub(1))), at > 0, "Newer on {at}");
                let tab = super::super::stops(&d.hits, &[], None, page::WEB, true);
                for action in [Action::ShowDevices(at + 1), Action::ShowDevices(at.wrapping_sub(1))] {
                    if let Some(i) = d.hits.iter().position(|h| h.action == action) {
                        assert!(tab.contains(&super::super::Stop::Hit(i)), "{action:?} takes the focus");
                        assert!(!d.hits[i].desc.name.is_empty());
                        assert_eq!(d.hits[i].desc.kind, Kind::Button);
                    }
                }
                // The rest of the page as without paging.
                assert!(has(&d, &Action::PairPhone) && has(&d, &Action::RenewCertificate));
            }
            assert_eq!(reached, (0..=2 * DEVICE_ROWS).map(|i| format!("d{i}")).collect::<Vec<_>>());
            // A page past the last (phones removed meanwhile) shows the last.
            let d = draw(&m, Some(Form::WebDevices(9)));
            assert!(
                has(&d, &Action::RemoveDevice(format!("d{}", 2 * DEVICE_ROWS))) && !has(&d, &Action::ShowDevices(3))
            );
            if lang == Choice::English {
                let older = d.hits.iter().find(|h| h.action == Action::ShowDevices(1)).unwrap();
                assert_eq!(older.desc.name, "Newer (Paired devices)");
            }
            // The same layout for a page of one: Older and Newer stay where they were.
            let at = |d: &Drawn, a: &Action| d.hits.iter().find(|h| h.action == *a).map(|h| h.y);
            let one = draw(&m, Some(Form::WebDevices(2)));
            let two = draw(&m, Some(Form::WebDevices(1)));
            assert_eq!(at(&one, &Action::ShowDevices(1)), at(&two, &Action::ShowDevices(0)));
        }
        i18n::set(Choice::English);
    }

    /// Pairing only while it listens: its button is in the Address card then.
    #[test]
    fn pairs_only_while_listening() {
        i18n::set(Choice::English);
        let d = draw(&model(), None);
        let pair = d.hits.iter().find(|h| h.action == Action::PairPhone).unwrap();
        assert_eq!((pair.desc.name.as_str(), pair.desc.kind), ("Pair a phone (Address)", Kind::Button));
        let address = d.hits.iter().find(|h| h.action == Action::Edit(Form::WebPort)).unwrap();
        assert_eq!(address.desc.name, "Port (Address)");
        assert_eq!(address.desc.help, "Listening on https://192.168.1.20:47832");
        for phase in [
            Phase::Off,
            Phase::Starting,
            Phase::NoNetwork,
            Phase::Failed(Failure::PortTaken(47832)),
            Phase::Failed(Failure::Certificate("no key".into())),
        ] {
            let web = Web { state: State { phase, ..model().web.state }, ..model().web };
            let d = draw(&with(web), None);
            assert!(!has(&d, &Action::PairPhone));
            // The rest is there all the same.
            assert!(has(&d, &Action::RenewCertificate) && has(&d, &Action::ForgetWeb));
        }
        // No certificate yet: said so.
        let web = Web { state: State { cert: None, ..model().web.state }, ..model().web };
        draw(&with(web), None);
    }

    /// Sending from the phone: Off / On and its PIN; while on, each device row says whether
    /// it may send, with Allow or Stop; the PIN in a field of dots. All of it fits.
    #[test]
    fn sending_has_its_card_its_pin_and_a_right_per_device() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for (on, pin_set) in [(false, false), (false, true), (true, true)] {
                let prefs = crate::settings::Prefs { web_send: on, ..model().prefs };
                let m = Model { prefs, web: Web { devices: rows(3), pin_set, ..model().web }, ..model() };
                let d = draw(&m, None);
                assert!(has(&d, &Action::WebSend(false)) && has(&d, &Action::WebSend(true)));
                assert!(has(&d, &Action::Edit(Form::WebPin)));
                let switch = d.hits.iter().find(|h| h.action == Action::WebSend(on)).unwrap();
                assert_eq!(switch.desc.state, Some(true), "the chosen one");
                // Per device, only while on: the first may send, the others may not.
                assert_eq!(has(&d, &Action::MaySend("d0".into(), false)), on);
                assert_eq!(has(&d, &Action::MaySend("d1".into(), true)), on);
                if lang == Choice::English && on {
                    let stop = d.hits.iter().find(|h| h.action == Action::MaySend("d0".into(), false)).unwrap();
                    assert_eq!(stop.desc.name, "Stop sending (Phone 0)");
                    assert_eq!(stop.desc.help, "seen 4m ago · sent 2m ago");
                }
            }
            // The PIN typed in dots, with Save and Cancel; a note in its place.
            for note in [None, Some("A PIN of 6 to 64 characters".to_string())] {
                let m = with(Web { note, ..model().web });
                let d = draw(&m, Some(Form::WebPin));
                assert_eq!(d.fields.len(), 1);
                assert_eq!((d.fields[0].id, d.fields[0].kind), (Field::WebPin, crate::edit::Kind::Password));
                assert!(d.fields[0].text.is_empty(), "never shown");
                assert!(has(&d, &Action::SaveForm) && !has(&d, &Action::WebSend(true)));
            }
        }
        i18n::set(Choice::English);
    }

    /// The whole page can be scrolled to, at its fullest: listening, sending
    /// and answering on, more phones than the list shows, the PIN or the port being typed.
    #[test]
    fn the_page_goes_down_to_its_last_control() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for form in [None, Some(Form::WebPin), Some(Form::WebPort), Some(Form::WebDevices(1))] {
                let prefs = crate::settings::Prefs { web_send: true, web_answer: true, ..model().prefs };
                let state = crate::web_companion::demo_state(47832);
                let web = Web { devices: rows(DEVICE_ROWS + 2), pin_set: true, state, ..model().web };
                let d = draw(&Model { prefs, web, ..model() }, form);
                let bottom = d.hits.iter().map(|h| h.y + h.h).fold(0.0f32, f32::max);
                assert!(bottom <= d.content_h - 8.0, "{lang:?} {form:?}: down to {bottom}");
            }
        }
        i18n::set(Choice::English);
    }

    /// Answering has a switch of its own, which says whether it works (only with sending).
    #[test]
    fn answering_has_its_own_switch() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for (send, answer) in [(false, false), (false, true), (true, false), (true, true)] {
                let prefs = crate::settings::Prefs { web_send: send, web_answer: answer, ..model().prefs };
                let d = draw(&Model { prefs, ..model() }, None);
                let switch = d.hits.iter().find(|h| h.action == Action::WebAnswer(answer)).unwrap();
                assert_eq!(switch.desc.state, Some(true), "the chosen one");
                assert!(has(&d, &Action::WebAnswer(!answer)));
            }
        }
        i18n::set(Choice::English);
    }

    /// The port in a field, with Save and Cancel; what was wrong with the last one in red.
    #[test]
    fn the_port_is_edited_in_its_card() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for note in [None, Some("Not a port: 1024 to 65535".to_string())] {
                let m = with(Web { note, ..model().web });
                let d = draw(&m, Some(Form::WebPort));
                assert_eq!(d.fields.len(), 1);
                let field = &d.fields[0];
                assert_eq!(
                    (field.id, field.text.as_str(), field.kind),
                    (Field::WebPort, "47832", crate::edit::Kind::Number)
                );
                assert!(has(&d, &Action::SaveForm) && has(&d, &Action::CancelForm));
                assert!(!has(&d, &Action::Edit(Form::WebPort)));
            }
        }
        i18n::set(Choice::English);
    }

    /// Its page shows only while it's on; its switch says what it does, and warns while on.
    #[test]
    fn its_switch_warns_and_its_page_comes_with_it() {
        i18n::set(Choice::English);
        let on = model();
        assert!(page_shown(page::WEB, &on.prefs));
        let off = Model { prefs: crate::settings::Prefs { web_companion: false, ..on.prefs.clone() }, ..on.clone() };
        assert!(!page_shown(page::WEB, &off.prefs));
        let switch = |m: &Model| {
            let d = render(None, m, page::EXTENSIONS, None, None, None, None).unwrap();
            gfx::take_cut();
            d.hits.into_iter().find(|h| h.action == Action::WebCompanion).unwrap()
        };
        let (on_hit, off_hit) = (switch(&on), switch(&off));
        assert_eq!(on_hit.desc.name, "Web companion (experimental)");
        assert_eq!((on_hit.desc.state, off_hit.desc.state), (Some(true), Some(false)));
        assert!(on_hit.desc.help.starts_with("On: "));
        assert!(off_hit.desc.help.starts_with("Limits, sessions"));
        // The certificate's buttons are red, Remove-like.
        assert!(destructive(&Action::RenewCertificate) && destructive(&Action::ForgetWeb));
        assert!(!destructive(&Action::PairPhone));
    }

    /// Paired devices has Activity, which opens the log in place of the cards.
    #[test]
    fn the_activity_log_opens_from_the_devices() {
        for n in [0, 1, 3] {
            let d = draw(&with(Web { devices: rows(n), ..model().web }), None);
            assert!(has(&d, &Action::ShowActivity(0)), "{n}");
        }
        assert!(destructive(&Action::ClearActivity));
    }

    /// The log, ten entries a page: Back and Clear log at its top, Newer and Older below, as
    /// far as there are more; none: no Clear log, no pages.
    #[test]
    fn the_activity_log_shows_a_page_at_a_time() {
        let entries = model().web.activity;
        assert_eq!(entries.len(), 23);
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let m = model();
            let d = draw(&m, Some(Form::WebActivity(0)));
            assert!(has(&d, &Action::CancelForm) && has(&d, &Action::ClearActivity));
            assert!(
                has(&d, &Action::ShowActivity(1))
                    && !d.hits.iter().any(|h| h.action == Action::ShowActivity(usize::MAX))
            );
            // Nothing of the page's cards.
            assert!(!has(&d, &Action::PairPhone) && !has(&d, &Action::ShowActivity(0)));
            let d = draw(&m, Some(Form::WebActivity(1)));
            assert!(has(&d, &Action::ShowActivity(0)) && has(&d, &Action::ShowActivity(2)));
            // The last page; one past it shows the last.
            for at in [2, 9] {
                let d = draw(&m, Some(Form::WebActivity(at)));
                assert!(has(&d, &Action::ShowActivity(1)) && !has(&d, &Action::ShowActivity(3)), "{at}");
            }
            let empty = with(Web { activity: Vec::new(), ..model().web });
            let d = draw(&empty, Some(Form::WebActivity(0)));
            assert!(has(&d, &Action::CancelForm));
            assert!(
                !has(&d, &Action::ClearActivity) && !d.hits.iter().any(|h| matches!(h.action, Action::ShowActivity(_)))
            );
        }
        i18n::set(Choice::English);
    }

    /// Screen readers read each entry, its headline and then the rest; the keyboard passes
    /// them by, and the mouse shows no hand over them.
    #[test]
    fn screen_readers_read_the_entries() {
        let m = model();
        let d = draw(&m, Some(Form::WebActivity(0)));
        let entries: Vec<_> = d.hits.iter().filter(|h| h.action == Action::Entry).collect();
        assert_eq!(entries.len(), ACTIVITY_ROWS);
        let first = &m.web.activity[0];
        assert_eq!(
            (entries[0].desc.name.as_str(), entries[0].desc.help.as_str()),
            (first.headline.as_str(), first.detail.as_str())
        );
        assert!(entries.iter().all(|h| h.desc.kind == Kind::Info));
        let tab = super::super::stops(&d.hits, &[], None, page::WEB, true);
        assert!(tab.iter().all(|s| !matches!(s, super::super::Stop::Hit(i) if d.hits[*i].action == Action::Entry)));
    }

    /// An entry too long for its row is cut short, and shows all of itself on hover.
    #[test]
    fn a_long_entry_shows_in_full_on_hover() {
        let long = ActivityRow {
            headline: format!("Pixel sent: {}", "word ".repeat(16)),
            detail: "now".into(),
            tone: Tone::Good,
        };
        let m = with(Web { activity: vec![long], ..model().web });
        let laid = render(None, &m, page::WEB, None, Some(Form::WebActivity(0)), None, None).unwrap();
        let _ = gfx::take_cut();
        assert_eq!(laid.tips.len(), 1);
        let (x, y, w, h) = laid.tips[0];
        let hovered =
            render(None, &m, page::WEB, None, Some(Form::WebActivity(0)), None, Some((x + w / 2.0, y + h / 2.0)))
                .unwrap();
        let _ = gfx::take_cut();
        assert_eq!(hovered.tips.len(), 1);
    }
}
