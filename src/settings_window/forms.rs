//! The settings edited in fields in their cards (Away after, the days' budgets,
//! the MQTT broker, the push service), and cards of their own: the daily budget's,
//! with this week's budgets on hover, and the mailbox's inboxes.

use super::layout::{BUTTON_SPACE, DescStyle, FIELD_H, FIELD_LABEL_H, Layout, Rect, inside};
use super::status::tone_color;
use super::{Action, CARD_H, Field, Form, GAP, InboxRow, Model, NAV_W, PAD, Status, Tone, WIDTH, view_h};
use crate::gfx::{self, Canvas, NORMAL, SEMIBOLD};
use crate::i18n::{f, t, tr};
use crate::provider::Provider;
use crate::settings::{self, Prefs};
use crate::theme::Palette;
use windows::core::Result;

/// The broker's card while it's edited.
const BROKER_FORM_H: f32 = 252.0;
/// The push service's card while it's edited.
const PUSH_FORM_H: f32 = 198.0;

/// The daily budget's card while its days' budgets are edited.
const DAY_BUDGETS_FORM_H: f32 = 150.0;

/// Away mode's own time, edited in its card: the minutes in a field, Save and Cancel.
pub(super) fn away_minutes_form(l: &mut Layout, y: f32, minutes: u32) -> Result<f32> {
    let desc = f("Minutes, 0 to {0}; 0: always", &[&settings::AWAY_MAX]);
    let save_w = l.button_w("Save", &Action::SaveForm)?;
    let cancel_w = l.button_w("Cancel", &Action::CancelForm)?;
    let field_w = 64.0;
    let control_w = field_w + 2.0 * BUTTON_SPACE + save_w + cancel_w;
    let (x, y, w) = l.card(y, CARD_H, "Away after", &desc, false, control_w)?;
    let cy = y + CARD_H / 2.0;
    let mut bx = x + w - 18.0 - control_w;
    // The box without a label above it, centred on the card.
    let by = cy - FIELD_H / 2.0;
    if let Some(c) = l.c {
        c.fill_round_rect(bx, by, field_w, FIELD_H, 4.0, l.pal.window);
        c.stroke_round_rect(bx + 0.5, by + 0.5, field_w - 1.0, FIELD_H - 1.0, 4.0, 1.0, l.pal.divider.with_alpha(2.5));
    }
    let line = 18.0;
    l.field_at.push(l.hits.len());
    l.fields.push(crate::edit::Want {
        id: Field::AwayMinutes,
        rect: (bx + 9.0, cy - line / 2.0, field_w - 18.0, line),
        kind: crate::edit::Kind::Number,
        hint: "10".to_string(),
        text: minutes.to_string(),
    });
    bx += field_w + BUTTON_SPACE;
    bx += l.button(bx, false, cy, "Save", true, Action::SaveForm)? + BUTTON_SPACE;
    l.button(bx, false, cy, "Cancel", false, Action::CancelForm)?;
    Ok(CARD_H + GAP)
}

/// The daily budget's card: Adaptive or Even, and Edit for the days' own budgets.
/// Pointing at it shows this week's budgets and what's still available.
pub(super) fn daily_budget_card(
    l: &mut Layout,
    y: f32,
    h: f32,
    p: &Prefs,
    who: Provider,
    plan: Option<crate::forecast::Plan>,
) -> Result<f32> {
    use crate::forecast::Budget;
    let own = p.limits(who);
    let option = |label: &str, b| (label.to_string(), Action::DailyBudget(who, b), own.daily_budget == b);
    let options = [option("Adaptive", Budget::Adaptive), option("Even", Budget::Even)];
    let edit = Action::Edit(Form::DayBudgets(who));
    let mut segments_w = 0.0;
    for (o, _, _) in &options {
        segments_w += l.g.text(&tr(o), 13.0, NORMAL, None)?.width + 22.0;
    }
    let button_w = l.button_w("Edit", &edit)?;
    let line = crate::forecast::budgets_line(own.day_budgets);
    if line.tone == Tone::Warn {
        l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Warn), spin: None });
    }
    let desc = line.text;
    let hovered = l.mouse.is_some_and(|m| inside((NAV_W + PAD, y, WIDTH - NAV_W - 2.0 * PAD, h), m));
    let (x, y, w) = l.card(y, h, "Daily budget", &desc, false, segments_w + BUTTON_SPACE + button_w)?;
    // Pointing at it: this week's budgets, over everything (the window repaints on the way in and out).
    l.tips.push((x, y, w, h));
    if hovered {
        l.budget_tip = Some(((x, y, w, h), plan));
    }
    let right = x + w - 18.0;
    l.button(right, true, y + h / 2.0, "Edit", false, edit)?;
    l.segments(None, right - button_w - BUTTON_SPACE, y + h / 2.0, &options)?;
    Ok(h + GAP)
}

/// This week's budgets under the daily budget's card (above it when there's no
/// room): the days as parts of a bar as wide as their budgets, each filled by
/// what it used (yellow over it, darker beyond it), today outlined, each day's
/// name and budget under it; then what today and the week have left.
pub(super) fn budget_tip(
    c: &Canvas,
    g: &gfx::Gfx,
    pal: &Palette,
    card: Rect,
    plan: Option<&crate::forecast::Plan>,
) -> Result<()> {
    let (x, cy, w, ch) = card;
    let Some(plan) = plan else {
        let note = g.text(t("No weekly limit data yet."), 12.0, NORMAL, None)?;
        let h = note.height + 24.0;
        let y = cy + ch + 4.0;
        c.fill_round_rect(x, y, w, h, 6.0, pal.window);
        c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, pal.divider.with_alpha(2.5));
        c.text(&note, x + 16.0, y + 12.0, pal.text_dim);
        return Ok(());
    };
    const BAR_H: f32 = 8.0;
    const GAP_W: f32 = 3.0;
    let h = 122.0;
    let y = if cy + ch + 4.0 + h <= view_h() - 8.0 { cy + ch + 4.0 } else { (cy - 4.0 - h).max(8.0) };
    c.fill_round_rect(x, y, w, h, 6.0, pal.window);
    c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, pal.divider.with_alpha(2.5));
    let (ix, iw) = (x + 16.0, w - 32.0);
    let title = g.text(t("This week"), 13.0, SEMIBOLD, None)?;
    c.text(&title, ix, y + 12.0, pal.text);
    let reset = plan.days[6].end;
    let resets = g.text(&f("resets {0}", &[&crate::timefmt::local_time(reset, true)]), 12.0, NORMAL, None)?;
    c.text(&resets, ix + iw - resets.width, y + 13.0, pal.text_dim);
    // The parts: as wide as their budgets (a day without one still a sliver).
    let total: f64 = plan.days.iter().map(|d| d.budget.max(0.0)).sum::<f64>().max(1e-9);
    let room = iw - 6.0 * GAP_W;
    let widths: Vec<f32> = plan.days.iter().map(|d| (d.budget.max(0.0) / total) as f32 * room).collect();
    let by = y + 42.0;
    let mut bx = ix;
    for (i, (d, &dw)) in plan.days.iter().zip(&widths).enumerate() {
        let dw = dw.max(BAR_H);
        c.fill_round_rect(bx, by, dw, BAR_H, BAR_H / 2.0, pal.track);
        let over = d.over();
        let fill = match (d.used, d.budget > 0.0) {
            (Some(u), true) => (u / d.budget) as f32,
            (Some(u), false) if u > 0.0 => 1.0,
            _ => 0.0,
        };
        let color = if over { pal.warn } else { pal.done };
        if fill > 0.0 {
            c.fill_round_rect(bx, by, (dw * fill.min(1.0)).max(BAR_H), BAR_H, BAR_H / 2.0, color);
        }
        if over && fill > 1.0 {
            let from = bx + dw / fill;
            c.push_clip(from, by, bx + dw - from + 1.0, BAR_H);
            c.fill_round_rect(bx, by, dw, BAR_H, BAR_H / 2.0, color.darker(0.35));
            c.pop_clip();
        }
        let today = i == plan.today;
        if today {
            let ring = if over { pal.warn } else { pal.accent };
            c.stroke_round_rect(bx - 1.5, by - 1.5, dw + 3.0, BAR_H + 3.0, (BAR_H + 3.0) / 2.0, 1.0, ring);
        }
        // Its name and budget under it, or its first letter where they don't fit.
        let name = crate::timefmt::weekday(d.begin + (d.end - d.begin) / 2);
        let weight = if today { SEMIBOLD } else { NORMAL };
        let color = if today { pal.text } else { pal.text_dim };
        let label = g.text(&name, 11.0, weight, None)?;
        let budget = g.text(&format!("{:.0}%", d.budget), 11.0, NORMAL, None)?;
        if label.width <= dw + GAP_W {
            c.text(&label, bx + (dw - label.width) / 2.0, by + BAR_H + 4.0, color);
        } else if let Some(first) = name.chars().next() {
            let s = g.text(&first.to_string(), 11.0, weight, None)?;
            c.text(&s, bx + (dw - s.width) / 2.0, by + BAR_H + 4.0, color);
        }
        if budget.width <= dw + GAP_W {
            c.text(&budget, bx + (dw - budget.width) / 2.0, by + BAR_H + 4.0 + label.height, pal.text_dim);
        }
        bx += dw + GAP_W;
    }
    // What's left: today of its budget, the week of its limit.
    let d = plan.today_day();
    let today_left = (d.budget - d.used.unwrap_or(0.0)).max(0.0);
    let line = f(
        "Today {0} of {1} used, {2} left · the week {3} used, {4} left",
        &[
            &format!("{:.1}%", d.used.unwrap_or(0.0)),
            &format!("{:.1}%", d.budget),
            &format!("{today_left:.1}%"),
            &format!("{:.0}%", plan.used),
            &format!("{:.0}%", (100.0 - plan.used).max(0.0)),
        ],
    );
    let line = g.text(&line, 12.0, NORMAL, Some(iw))?;
    c.text(&line, ix, y + h - 12.0 - line.height, pal.text);
    Ok(())
}

/// The daily budget's card while the days' budgets are edited: a percentage of
/// the week for each weekday, empty where it shares the rest (its field then
/// shows what it gets now), then Save, Cancel, and All automatic.
pub(super) fn day_budgets_form(
    l: &mut Layout,
    y: f32,
    who: Provider,
    budgets: Option<crate::forecast::DayBudgets>,
    plan: Option<&crate::forecast::Plan>,
) -> Result<f32> {
    let desc = t("Percent of the week for any weekday; empty: shares the rest");
    let (x, y, w) = l.card(y, DAY_BUDGETS_FORM_H, "Daily budget", desc, false, 0.0)?;
    let (cx, cw) = (x + 18.0, w - 36.0);
    let ry = y + 52.0;
    let gap = 10.0;
    let field_w = (cw - 6.0 * gap) / 7.0;
    for (d, name) in crate::timefmt::weekday_names().iter().enumerate() {
        let fx = cx + d as f32 * (field_w + gap);
        let text = budgets.and_then(|b| b[d]).map(|v| v.to_string()).unwrap_or_default();
        // An empty field shows what the day gets this week.
        let now = plan
            .and_then(|p| p.weekdays.iter().position(|&wd| wd == d).map(|i| p.days[i].budget))
            .map_or_else(|| t("auto").to_string(), |b| format!("{b:.0}"));
        l.field(fx, ry, field_w, name, Field::DayBudget(d), crate::edit::Kind::Number, &now, &text)?;
    }
    let cy = ry + FIELD_LABEL_H + FIELD_H + 12.0 + 15.0;
    let save = l.button(cx, false, cy, "Save", true, Action::SaveForm)?;
    l.button(cx + save + 8.0, false, cy, "Cancel", false, Action::CancelForm)?;
    l.button(cx + cw, true, cy, "All automatic", false, Action::DayBudgetsAuto(who))?;
    Ok(DAY_BUDGETS_FORM_H + GAP)
}

/// The broker's card while it's edited: the protocol, address and port, user
/// name and password, as Home Assistant's MQTT settings show them. Starts with
/// the saved broker; the password stays empty (left empty, the saved one is kept).
pub(super) fn broker_form(
    l: &mut Layout,
    y: f32,
    m: &Model,
    saved: Option<&crate::mqtt::Broker>,
    tls: bool,
) -> Result<f32> {
    use crate::edit::Kind;
    let status = m.mqtt_line.clone().unwrap_or_else(|| Status::new(Tone::Plain, t("Enter saves, Escape cancels")));
    l.desc_style = Some(DescStyle { color: tone_color(&l.pal, status.tone), spin: None });
    let desc = status.text;
    let (x, y, w) = l.card(y, BROKER_FORM_H, "Broker", &desc, false, 0.0)?;
    let (cx, cw) = (x + 18.0, w - 36.0);
    let mut ry = y + 58.0;
    let label = l.g.text(t("Protocol"), 12.0, NORMAL, None)?;
    if let Some(c) = l.c {
        c.text(&label, cx + 2.0, ry + (30.0 - label.height) / 2.0, l.pal.text_dim);
    }
    let options = [
        ("mqtt://".to_string(), Action::FormTls(false), !tls),
        ("mqtts:// (TLS)".to_string(), Action::FormTls(true), tls),
    ];
    l.segments(Some(cx + label.width + 14.0), 0.0, ry + 15.0, &options)?;
    ry += 40.0;
    let port_w = 84.0;
    let host = saved.map_or("", |b| b.host.as_str());
    let default_port = if tls { 8883 } else { 1883 };
    let port = saved.map(|b| b.port).filter(|p| *p != default_port).map(|p| p.to_string()).unwrap_or_default();
    l.field(
        cx,
        ry,
        cw - port_w - 12.0,
        "Address",
        Field::MqttHost,
        Kind::Text,
        t("homeassistant.local or 192.168.1.10"),
        host,
    )?;
    let port_hint = default_port.to_string();
    ry += l.field(cx + cw - port_w, ry, port_w, "Port", Field::MqttPort, Kind::Number, &port_hint, &port)? + 8.0;
    let half = (cw - 12.0) / 2.0;
    let user = saved.and_then(|b| b.user.as_deref()).unwrap_or("");
    l.field(cx, ry, half, "User name", Field::MqttUser, Kind::Text, t("None"), user)?;
    let hint = if m.mqtt_password_set { t("Saved: leave empty to keep it") } else { t("None") };
    ry += l.field(cx + half + 12.0, ry, half, "Password", Field::MqttPassword, Kind::Password, hint, "")? + 12.0;
    l.form_buttons(cx, cw, ry + 15.0, "Paste address")?;
    Ok(BROKER_FORM_H + GAP)
}

/// The push setup's card while it's edited: the service, then what it needs.
/// The server starts as saved; secrets (topic, tokens, a webhook's address,
/// which is its secret) start empty, and left empty they stay as saved.
pub(super) fn push_form(
    l: &mut Layout,
    y: f32,
    desc: &str,
    service: crate::push::Service,
    saved: Option<&crate::push::Config>,
) -> Result<f32> {
    use crate::edit::Kind;
    use crate::push::Service;
    let (x, y, w) = l.card(y, PUSH_FORM_H, "Push service", desc, false, 0.0)?;
    let (cx, cw) = (x + 18.0, w - 36.0);
    let mut ry = y + 58.0;
    let label = l.g.text(t("Service"), 12.0, NORMAL, None)?;
    if let Some(c) = l.c {
        c.text(&label, cx + 2.0, ry + (30.0 - label.height) / 2.0, l.pal.text_dim);
    }
    let options: Vec<_> =
        Service::ALL.iter().map(|&s| (s.name().to_string(), Action::FormService(s), s == service)).collect();
    l.segments(Some(cx + label.width + 14.0), 0.0, ry + 15.0, &options)?;
    ry += 40.0;
    // A saved secret of this service: the field says so instead of showing it.
    let same = saved.filter(|c| c.service() == service);
    let kept = |set: bool, none: &'static str| if set { t("Saved: empty keeps it") } else { t(none) };
    let server = same.and_then(crate::push::Config::server).unwrap_or("");
    match service {
        // In one row: the server, then the topic and token.
        Service::Ntfy => {
            let third = (cw - 24.0) / 3.0;
            l.field(cx, ry, third, "Server", Field::PushServer, Kind::Text, crate::push::NTFY_SERVER, server)?;
            let hint = kept(same.is_some(), "e.g. my-phone-7f3a");
            l.field(cx + third + 12.0, ry, third, "Topic", Field::PushTopic, Kind::Password, hint, "")?;
            let token = matches!(same, Some(crate::push::Config::Ntfy { token: Some(_), .. }));
            let hint = kept(token, "Optional (tk_…)");
            ry += l.field(
                cx + 2.0 * (third + 12.0),
                ry,
                third,
                "Access token",
                Field::PushToken,
                Kind::Password,
                hint,
                "",
            )?;
        }
        Service::Gotify => {
            let half = (cw - 12.0) / 2.0;
            let hint = t("https://gotify.example.org");
            l.field(cx, ry, half, "Server", Field::PushServer, Kind::Text, hint, server)?;
            let hint = kept(same.is_some(), "Gotify → Apps → its token");
            ry += l.field(cx + half + 12.0, ry, half, "App token", Field::PushToken, Kind::Password, hint, "")?;
        }
        Service::Discord | Service::Slack | Service::Webhook => {
            let none = match service {
                Service::Discord => "Discord → channel settings → Integrations → Webhooks",
                Service::Slack => "Slack → Incoming Webhooks: https://hooks.slack.com/…",
                _ => "https://… (it gets JSON: title, message, source)",
            };
            let hint = kept(same.is_some(), none);
            ry += l.field(cx, ry, cw, "Webhook address", Field::PushAddress, Kind::Password, hint, "")?;
        }
    }
    l.form_buttons(cx, cw, ry + 12.0 + 15.0, "Paste address")?;
    Ok(PUSH_FORM_H + GAP)
}

/// Most inboxes the Mailbox page lists.
const INBOX_ROWS: usize = 40;

/// The mailbox's inboxes as a table: inbox, unread (and how long the oldest
/// waited), handled, last handled, whether a session runs for it. Returns where it ends.
pub(super) fn inbox_list(l: &mut Layout, rows: &[InboxRow], x: f32, y: f32) -> Result<f32> {
    let pal = l.pal;
    let w = WIDTH - x - PAD;
    // Column starts, from the card's left edge.
    let cols = [12.0, w * 0.36, w * 0.56, w * 0.72, w * 0.88];
    let heads = ["Inbox", "Unread", "Handled", "Last handled", "Session"];
    let mut y = y + 2.0;
    if let Some(c) = l.c {
        for (head, cx) in heads.iter().zip(cols) {
            let t = l.g.text(&tr(head), 11.0, NORMAL, None)?;
            c.text(&t, x + cx, y, pal.text_dim);
        }
    }
    y += 18.0;
    let shown = rows.len().min(INBOX_ROWS);
    if let Some(c) = l.c {
        c.fill_round_rect(x, y - 2.0, w, shown as f32 * 22.0 + 4.0, 6.0, pal.card);
    }
    for row in rows.iter().take(INBOX_ROWS) {
        let name = l.g.text(&row.name, 12.5, SEMIBOLD, Some(cols[1] - cols[0] - 8.0))?;
        let unread = match (&row.waiting, row.unread) {
            (_, 0) => "0".to_string(),
            (Some(waited), n) => f("{0} · {1}", &[&n, waited]),
            (None, n) => n.to_string(),
        };
        let unread = l.g.text(&unread, 12.0, if row.unread > 0 { SEMIBOLD } else { NORMAL }, None)?;
        let done = l.g.text(&row.done.to_string(), 12.0, NORMAL, None)?;
        let last = l.g.text(row.last_done.as_deref().map_or("–", |s| s), 12.0, NORMAL, None)?;
        let session = l.g.text(if row.session { t("running") } else { "–" }, 12.0, NORMAL, None)?;
        if let Some(c) = l.c {
            let mid = y + 9.0;
            let at = |t: &gfx::Text| mid - t.height / 2.0;
            c.text(&name, x + cols[0], at(&name), pal.text);
            c.text(&unread, x + cols[1], at(&unread), if row.unread > 0 { pal.warn } else { pal.text_dim });
            c.text(&done, x + cols[2], at(&done), pal.text_dim);
            c.text(&last, x + cols[3], at(&last), pal.text_dim);
            if row.session {
                c.fill_circle(x + cols[4] + 4.0, mid, 3.5, pal.done);
                c.text(&session, x + cols[4] + 12.0, at(&session), pal.text);
            } else {
                c.text(&session, x + cols[4], at(&session), pal.text_dim);
            }
        }
        y += 22.0;
    }
    if rows.len() > INBOX_ROWS {
        let more = l.g.text(&f("{0} more", &[&(rows.len() - INBOX_ROWS)]), 11.0, NORMAL, None)?;
        if let Some(c) = l.c {
            c.text(&more, x + cols[0], y + 4.0, pal.text_dim);
        }
        y += more.height + 4.0;
    }
    l.reach(y);
    Ok(y + 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::settings_window::pages::render;
    use crate::settings_window::tests::model;
    use crate::settings_window::{PAGES, page};

    #[test]
    fn the_forms_fit_with_their_fields() {
        let page = |name: &str| PAGES.iter().position(|(n, _)| *n == name).unwrap();
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for (name, form, fields) in [
                ("MQTT", Form::Broker { tls: true }, 4),
                ("Away", Form::Push { service: crate::push::Service::Ntfy }, 3),
                ("Away", Form::Push { service: crate::push::Service::Gotify }, 2),
                ("Away", Form::Push { service: crate::push::Service::Discord }, 1),
                ("MQTT", Form::Broker { tls: false }, 4),
            ] {
                let drawn = render(None, &model(), page(name), None, Some(form), None, None).unwrap();
                assert!(gfx::take_cut().is_empty(), "{lang:?}, {name}: cut off");
                assert_eq!(drawn.fields.len(), fields, "{name}");
                let bottom = drawn.hits.iter().map(|h| h.y + h.h).fold(0.0, f32::max);
                let fields_end = drawn.fields.iter().map(|f| f.rect.1 + f.rect.3).fold(0.0, f32::max);
                assert!(bottom.max(fields_end) <= drawn.content_h, "{lang:?}, {name}: ends at {bottom}");
                for action in [Action::SaveForm, Action::CancelForm, Action::PasteForm] {
                    assert!(drawn.hits.iter().any(|h| h.action == action), "{name}: {action:?}");
                }
            }
            // Closed, no fields; the saved broker's parts start the form.
            assert!(render(None, &model(), page("MQTT"), None, None, None, None).unwrap().fields.is_empty());
            let drawn =
                render(None, &model(), page("MQTT"), None, Some(Form::Broker { tls: false }), None, None).unwrap();
            let text = |id| drawn.fields.iter().find(|f| f.id == id).map(|f| f.text.clone());
            assert_eq!(text(Field::MqttHost).as_deref(), Some("homeassistant.local"));
            assert_eq!(text(Field::MqttPort).as_deref(), Some(""));
            assert_eq!(text(Field::MqttUser).as_deref(), Some("ha"));
            assert_eq!(text(Field::MqttPassword).as_deref(), Some(""));
        }
    }

    /// Away after: Custom with its minutes, and its form in the card: the field, Save and Cancel.
    #[test]
    fn away_takes_any_minutes() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for minutes in [0, 45, settings::AWAY_MAX] {
                let m = Model { prefs: Prefs { away_minutes: minutes, ..model().prefs }, ..model() };
                let drawn = render(None, &m, page::AWAY, None, None, None, None).unwrap();
                assert!(drawn.hits.iter().any(|h| h.action == Action::Edit(Form::AwayMinutes)));
                assert!(gfx::take_cut().is_empty(), "{lang:?}, {minutes}: cut off");
                let drawn = render(None, &m, page::AWAY, None, Some(Form::AwayMinutes), None, None).unwrap();
                assert!(gfx::take_cut().is_empty(), "{lang:?}, {minutes}: cut off");
                let field = drawn.fields.iter().find(|f| f.id == Field::AwayMinutes).unwrap();
                assert_eq!((field.text.clone(), field.kind), (minutes.to_string(), crate::edit::Kind::Number));
                for action in [Action::SaveForm, Action::CancelForm] {
                    assert!(drawn.hits.iter().any(|h| h.action == action), "{action:?}");
                }
            }
        }
    }

    /// Limits: the daily budget's Edit, with and without days of their own, and its
    /// form: a field for each weekday, empty where the day shares the rest (showing
    /// what it gets), the cards under it that still fit.
    #[test]
    fn the_daily_budget_takes_days_of_their_own() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let own = [None, None, None, None, None, Some(5), Some(0)];
            for budgets in [None, Some(own), Some([Some(20); 7]), Some([Some(30); 7])] {
                let mut m = model();
                m.prefs.claude_limits.day_budgets = budgets;
                let drawn = render(None, &m, page::LIMITS, None, None, None, None).unwrap();
                assert!(drawn.hits.iter().any(|h| h.action == Action::Edit(Form::DayBudgets(Provider::Claude))));
                assert!(drawn.hits.iter().any(|h| h.action == Action::WeekSummary), "{lang:?}: all cards");
                assert!(gfx::take_cut().is_empty(), "{lang:?}, {budgets:?}: cut off");
                let drawn =
                    render(None, &m, page::LIMITS, None, Some(Form::DayBudgets(Provider::Claude)), None, None).unwrap();
                assert!(gfx::take_cut().is_empty(), "{lang:?}, {budgets:?}: cut off");
                let field = |d: usize| drawn.fields.iter().find(|f| f.id == Field::DayBudget(d)).unwrap();
                let typed: Vec<String> = (0..7).map(|d| field(d).text.clone()).collect();
                let expected: Vec<String> =
                    (0..7).map(|d| budgets.and_then(|b| b[d]).map(|v| v.to_string()).unwrap_or_default()).collect();
                assert_eq!(typed, expected);
                // An empty field shows what its day gets now.
                assert!((0..7).all(|d| field(d).hint.parse::<u32>().is_ok()), "{:?}", field(0).hint);
                for action in [
                    Action::SaveForm,
                    Action::CancelForm,
                    Action::DayBudgetsAuto(Provider::Claude),
                    Action::WarnPace(Provider::Claude),
                ] {
                    assert!(drawn.hits.iter().any(|h| h.action == action), "{action:?}");
                }
                // The cards under it stay: the page scrolls.
                assert!(drawn.hits.iter().all(|h| h.y + h.h <= drawn.content_h), "{lang:?}: past the end");
                assert!(drawn.hits.iter().any(|h| h.action == Action::WeekSummary));
            }
        }
    }

    /// Claude's and Codex's settings each show and change their own.
    #[test]
    fn each_agent_has_its_own_limit_settings() {
        i18n::set(Choice::English);
        let mut m = model();
        m.prefs.codex_limits.warn_weekly = 90;
        let has = |m: &Model, a: Action| {
            render(None, m, page::LIMITS, None, None, None, None).unwrap().hits.iter().any(|h| h.action == a)
        };
        for (who, other) in [(Provider::Claude, Provider::Codex), (Provider::Codex, Provider::Claude)] {
            m.limits_of = who;
            let drawn = render(None, &m, page::LIMITS, None, None, None, None).unwrap();
            let level = m.prefs.limits(who).warn_weekly;
            let on = drawn.hits.iter().find(|h| h.action == Action::WarnWeekly(who, level)).unwrap();
            assert_eq!(on.desc.state, Some(true));
            assert!(has(&m, Action::NotifyFree(who)) && !has(&m, Action::NotifyFree(other)));
            assert!(has(&m, Action::LimitsOf(other)) && has(&m, Action::WeekSummary));
        }
        // With one of them on there's nobody to pick.
        m.prefs.claude = false;
        assert!(has(&m, Action::WarnPace(Provider::Codex)) && !has(&m, Action::LimitsOf(Provider::Codex)));
    }

    /// Pointing at the daily budget's card shows this week's budgets over the cards
    /// under it; without a plan, that there's nothing yet.
    #[test]
    fn pointing_at_the_daily_budget_shows_the_week() {
        i18n::set(Choice::English);
        let m = model();
        let drawn = render(None, &m, page::LIMITS, None, None, None, None).unwrap();
        let edit = drawn.hits.iter().find(|h| h.action == Action::Edit(Form::DayBudgets(Provider::Claude))).unwrap();
        // On the card's left, on its title.
        let on = (NAV_W + PAD + 30.0, edit.y + edit.h / 2.0);
        assert!(drawn.tips.iter().any(|r| inside(*r, on)));
        let px = |m: &Model, mouse| {
            gfx::testing::offscreen(WIDTH as i32, view_h() as i32, 96.0, |c| {
                render(Some(c), m, page::LIMITS, None, None, None, mouse).unwrap();
            })
            .unwrap()
        };
        let plain = px(&m, None);
        assert_ne!(px(&m, Some(on)), plain);
        let none = Model { week_plan: None, ..m.clone() };
        assert_ne!(px(&none, Some(on)), px(&none, None));
        gfx::take_cut();
    }
}
