//! The web companion's page: where it listens (and its port), pairing a phone, sending
//! text from the phone (and its PIN), the paired devices, the certificate.

use super::layout::{BUTTON_SPACE, DescStyle, FIELD_H, Layout};
use super::status::tone_color;
use super::{Action, DeviceRow, Field, Form, GAP, HEIGHT, Model, NAV_W, PAD, Tone, WIDTH};
use crate::gfx::{NORMAL, SEMIBOLD};
use crate::i18n::{f, t, tr};
use crate::web::companion::PORTS;
use crate::web_companion;
use windows::core::Result;

/// The page's cards with a control on the right.
const H: f32 = 56.0;
/// A paired device's row.
const ROW_H: f32 = 38.0;
/// Rows shown at most; the others are counted.
pub(super) const DEVICE_ROWS: usize = 3;
/// The certificate's card: its fingerprint, a note, and its buttons.
const CERT_H: f32 = 112.0;

/// Lays out (and draws) the page from `y`, with `form` open.
pub(super) fn page(l: &mut Layout, m: &Model, mut y: f32, form: Option<Form>) -> Result<()> {
    let web = &m.web;
    if form == Some(Form::WebPort) {
        y += port_form(l, y, m.prefs.web_port, web.note.as_deref())?;
    } else {
        let status = web_companion::status(&web.state);
        l.desc_style = Some(DescStyle { color: tone_color(&l.pal, status.tone), spin: None });
        y += l.buttons_card_h(y, H, "Address", &status.text, &[("Port".into(), Action::Edit(Form::WebPort), false)])?;
    }
    if web_companion::listening(&web.state) {
        let buttons = [("Pair a phone".to_string(), Action::PairPhone, true)];
        y += l.buttons_card_h(y, H, "Pair a phone", "A QR code to scan, valid 5 minutes", &buttons)?;
    } else {
        l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Warn), spin: None });
        l.card(y, H, "Pair a phone", "Pairing needs the web companion to listen", false, 0.0)?;
        y += H + GAP;
    }
    y += if form == Some(Form::WebPin) {
        pin_form(l, y, web.pin_set, web.note.as_deref())?
    } else {
        send_card(l, y, m.prefs.web_send, web.pin_set)?
    };
    y = devices(l, &web.devices, m.prefs.web_send, web_companion::listening(&web.state), y)?;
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

/// The paired devices: a heading with its help and Remove all, then a row each (its
/// name, when it was paired and last seen, Remove; while sending is on, whether it may
/// send, and Allow or Stop), or that there are none. Where it ends.
fn devices(l: &mut Layout, rows: &[DeviceRow], sending: bool, listening: bool, y: f32) -> Result<f32> {
    let pal = l.pal;
    let (x, w) = (NAV_W + PAD, WIDTH - NAV_W - 2.0 * PAD);
    let title = l.g.text(&tr("Paired devices"), 14.0, SEMIBOLD, None)?;
    let head_h = 30.0;
    let cy = y + head_h / 2.0;
    if let Some(c) = l.c {
        c.text(&title, x + 4.0, cy - title.height / 2.0, pal.text);
    }
    l.card = Some((tr("Paired devices"), String::new()));
    if let Some(tip) = crate::help::tip("Paired devices") {
        l.help_icon(crate::help::url("Paired devices"), tip, 12.0, x + 4.0 + title.width + 6.0, cy)?;
    }
    if !rows.is_empty() {
        l.button(x + w, true, cy, "Remove all", false, Action::RemoveAllDevices)?;
    }
    let mut y = y + head_h + 4.0;
    let shown = rows.len().min(DEVICE_ROWS);
    let box_h = shown.max(1) as f32 * ROW_H + 4.0;
    if let Some(c) = l.c {
        c.fill_round_rect(x, y, w, box_h, 6.0, pal.card);
    }
    if rows.is_empty() {
        let none = l.g.text(t("No phone paired yet."), 12.0, NORMAL, None)?;
        if let Some(c) = l.c {
            c.text(&none, x + 18.0, y + (box_h - none.height) / 2.0, pal.text_dim);
        }
    }
    y += 2.0;
    for row in rows.iter().take(DEVICE_ROWS) {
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
    y += 2.0;
    if rows.len() > DEVICE_ROWS {
        let more = l.g.text(&f("{0} more", &[&(rows.len() - DEVICE_ROWS)]), 11.0, NORMAL, None)?;
        if let Some(c) = l.c {
            c.text(&more, x + 18.0, y + 3.0, pal.text_dim);
        }
        y += more.height + 3.0;
    }
    Ok(y + GAP + 4.0)
}

/// The certificate's card: the CA's fingerprint and until when it's valid (all of it on
/// hover), that switching off keeps it all, New certificate and Forget everything.
fn certificate(l: &mut Layout, m: &Model, y: f32) -> Result<()> {
    let desc = match web_companion::cert_line(m.web.state.cert.as_ref()) {
        Some((fingerprint, until)) => f("CA {0} · valid until {1}", &[&fingerprint, &until]),
        None => t("Made when the web companion first listens").to_string(),
    };
    let h = CERT_H.min(HEIGHT - 8.0 - y);
    let (x, y, w) = l.card(y, h, "Certificate", &desc, false, 0.0)?;
    let note = l.g.wrapped(
        t("Switching the web companion off keeps the paired devices and the certificate."),
        11.5,
        NORMAL,
        w - 36.0,
    )?;
    if let Some(c) = l.c {
        c.text(&note, x + 18.0, y + 52.0, l.pal.text_dim);
    }
    let cy = y + h - 26.0;
    let mut bx = x + 18.0;
    bx += l.button(bx, false, cy, "New certificate", false, Action::RenewCertificate)? + BUTTON_SPACE;
    l.button(bx, false, cy, "Forget everything", false, Action::ForgetWeb)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::layout::Drawn;
    use super::super::pages::render;
    use super::super::tests::model;
    use super::super::{Web, destructive, page, page_shown};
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
        assert!(bottom <= HEIGHT, "ends at {bottom}");
        let cut = gfx::take_cut();
        assert!(cut.is_empty(), "cut off: {cut:?}");
        laid
    }

    fn has(d: &Drawn, action: &Action) -> bool {
        d.hits.iter().any(|h| h.action == *action)
    }

    /// Up to three devices, each with Remove (red, named by the device); more are
    /// counted; none: no Remove all.
    #[test]
    fn lists_the_paired_devices() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for n in [0, 1, 3, 5] {
                let m = with(Web { devices: rows(n), ..model().web });
                let d = draw(&m, None);
                let removes: Vec<_> = d.hits.iter().filter(|h| matches!(h.action, Action::RemoveDevice(_))).collect();
                assert_eq!(removes.len(), n.min(DEVICE_ROWS), "{n}");
                assert_eq!(has(&d, &Action::RemoveAllDevices), n > 0);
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

    /// Pairing only while it listens; otherwise the card says it needs to, in yellow.
    #[test]
    fn pairs_only_while_listening() {
        i18n::set(Choice::English);
        let d = draw(&model(), None);
        let pair = d.hits.iter().find(|h| h.action == Action::PairPhone).unwrap();
        assert_eq!((pair.desc.name.as_str(), pair.desc.kind), ("Pair a phone", Kind::Button));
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
        assert!(on_hit.y + on_hit.h <= HEIGHT);
        // The certificate's buttons are red, Remove-like.
        assert!(destructive(&Action::RenewCertificate) && destructive(&Action::ForgetWeb));
        assert!(!destructive(&Action::PairPhone));
    }
}
