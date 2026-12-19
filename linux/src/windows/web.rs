//! The settings window's web companion (experimental): on or off, its port, how it stands,
//! pairing a phone (a window with the QR code to scan, and the question whether to allow the
//! phone that sent it), typing from phones (on, its PIN in the keyring, answering dialogs), and
//! the paired devices, each with its right to type, and what phones did and tried (the activity
//! log, kept by the tray, with Clear log). The tray runs the companion: what this shows
//! and does goes over the tray's `Web1` interface on D-Bus (`web.rs` in the tray), asked again
//! once a second while the window is open.

use super::settings::{changed, switch};
use crate::i18n::{f, t};
use crate::prefs::{PIN_SECRET, Prefs};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use trayward_core::status::Status;
use trayward_core::web::activity::Row;
use trayward_core::web::send::{BadPin, PIN_MAX, PIN_MIN, Pin};
use trayward_core::{demo, os};

const WEB: &str = "io.github.thedelta.Trayward.Web1";

/// Asks the tray's web companion to do `method` (with `args`), without waiting.
fn call(method: &str, args: Option<&glib::Variant>) {
    super::tray_call(WEB, method, args);
}

/// How the companion stands (null when the tray doesn't run or has none), to `then`.
fn state(then: impl FnOnce(Value) + 'static) {
    super::tray_state(WEB, then);
}

/// What the status row says of `s`.
fn phase_text(s: &Value) -> String {
    let first = s["listening"].as_array().and_then(|a| a.first()).and_then(Value::as_str).map(str::to_string);
    match s["phase"].as_str() {
        Some("listening") => match first {
            Some(at) => f("Listening on https://{0}", &[&at]),
            None => t("Listening").to_string(),
        },
        Some("starting") => t("Starting…").to_string(),
        Some("no-network") => t("No private network: it listens once there is one").to_string(),
        Some("failed") => s["failure"].as_str().unwrap_or_default().to_string(),
        Some(_) => t("Off").to_string(),
        None if demo::active() => t("Not in the demo: it doesn't listen").to_string(),
        None => t("Trayward isn't running").to_string(),
    }
}

/// The web companion group.
pub fn group(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> adw::PreferencesGroup {
    let p = prefs.borrow().clone();
    let group = adw::PreferencesGroup::builder()
        .title(t("Web companion (experimental)"))
        .description(t(
            "Limits, sessions and live views on your phone, over your local network, from phones you pair. On Linux it listens on the PC's local addresses on Ethernet and Wi-Fi: switch it off on networks you don't trust.",
        ))
        .build();
    let on = switch(t("Web companion"), t("A page for your phone, over HTTPS with Trayward's own certificate"), p.web);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.web = row.is_active()));
    group.add(&on);

    let port = adw::SpinRow::with_range(1024.0, 65535.0, 1.0);
    port.set_title(t("Port"));
    port.set_subtitle(t("No other program may use it"));
    port.set_value(f64::from(p.web_port));
    let (pr, to) = (prefs.clone(), toasts.clone());
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    port.connect_value_notify(move |row| {
        let Ok(v) = format!("{:.0}", row.value()).parse::<u16>() else { return };
        if let Some(earlier) = pending.borrow_mut().take() {
            earlier.remove();
        }
        let (pr, to, done) = (pr.clone(), to.clone(), pending.clone());
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
            done.borrow_mut().take();
            changed(&pr, &to, |p| p.web_port = v);
        });
        *pending.borrow_mut() = Some(id);
    });
    on.bind_property("active", &port, "sensitive").sync_create().build();
    group.add(&port);

    let status = adw::ActionRow::builder().title(t("Status")).use_markup(false).build();
    group.add(&status);
    let ca = adw::ActionRow::builder().title(t("Certificate (compare it on the phone)")).use_markup(false).build();
    ca.set_subtitle_selectable(true);
    ca.set_visible(false);
    group.add(&ca);

    let pair_row = adw::ActionRow::builder()
        .title(t("Pair a phone"))
        .subtitle(t("Shows a QR code to scan with the phone's camera"))
        .build();
    let pair = gtk::Button::builder().label(t("Pair…")).valign(gtk::Align::Center).build();
    pair.add_css_class("suggested-action");
    pair_row.add_suffix(&pair);
    group.add(&pair_row);

    let (pin, send) = sending(&group, &on, prefs, toasts);

    let devices = adw::ExpanderRow::builder().title(t("Paired devices")).build();
    group.add(&devices);
    let device_rows: Rc<super::Rows<Value, adw::ActionRow>> = Rc::default();
    let log = Rc::new(Log::new(&group));

    // How it stands, again once a second while the group is shown.
    let refresh = {
        let (status, ca, pair_row, devices, rows, pin, send) = (
            status.downgrade(),
            ca.downgrade(),
            pair_row.downgrade(),
            devices.downgrade(),
            device_rows.clone(),
            pin.downgrade(),
            send.downgrade(),
        );
        move || {
            let log = log.clone();
            let (status, ca, pair_row, devices, rows, pin, send) = (
                status.clone(),
                ca.clone(),
                pair_row.clone(),
                devices.clone(),
                rows.clone(),
                pin.clone(),
                send.clone(),
            );
            state(move |s: Value| {
                let (Some(status), Some(ca), Some(pair_row), Some(devices), Some(pin), Some(send)) = (
                    status.upgrade(),
                    ca.upgrade(),
                    pair_row.upgrade(),
                    devices.upgrade(),
                    pin.upgrade(),
                    send.upgrade(),
                ) else {
                    return;
                };
                pin.set_title(if s["pin"] == true { t("PIN for typing: set") } else { t("PIN for typing: none yet") });
                status.set_subtitle(&phase_text(&s));
                let fingerprint = s["cert"]["ca"].as_str().unwrap_or_default().to_string();
                ca.set_subtitle(&fingerprint);
                ca.set_visible(!fingerprint.is_empty());
                pair_row.set_sensitive(s["phase"] == "listening");
                rows.renew(&s["devices"], |old| devices.remove(old), || device_rows_of(&devices, &s["devices"], &send));
                log.show(&s["activity"]);
            });
        }
    };
    refresh();
    let alive = status.downgrade();
    glib::timeout_add_seconds_local(1, move || {
        if alive.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        refresh();
        glib::ControlFlow::Continue
    });
    pair.connect_clicked(|button| {
        let parent = button.root().and_downcast::<gtk::Window>();
        let app = parent.as_ref().and_then(GtkWindowExt::application);
        if let Some(app) = app.and_downcast::<adw::Application>() {
            pairing_window(&app, parent.as_ref()).present();
        }
    });
    // Its password (the PIN) is kept in the keyring: said when that's locked.
    super::say_if_keyring_locked(&group);
    group
}

/// Typing from phones: on or off, the PIN they send (kept in the keyring, salted and hashed),
/// answering dialogs; the PIN's row, whose title the state says, and the switch.
fn sending(
    group: &adw::PreferencesGroup,
    on: &adw::SwitchRow,
    prefs: &Rc<RefCell<Prefs>>,
    toasts: &adw::ToastOverlay,
) -> (adw::PasswordEntryRow, adw::SwitchRow) {
    let p = prefs.borrow().clone();
    let send = switch(
        t("Phones may type"),
        t(
            "Into a session that runs in tmux, GNU screen, kitty or WezTerm, after the PIN; each text shows here as a notification",
        ),
        p.web_send,
    );
    let (pr, to) = (prefs.clone(), toasts.clone());
    send.connect_active_notify(move |row| changed(&pr, &to, |p| p.web_send = row.is_active()));
    on.bind_property("active", &send, "sensitive").sync_create().build();
    group.add(&send);

    let pin = adw::PasswordEntryRow::builder().title(t("PIN for typing")).show_apply_button(true).build();
    pin.set_sensitive(!demo::active());
    let to = toasts.clone();
    pin.connect_apply(move |entry| {
        let kept = match Pin::new(&entry.text()) {
            Ok(pin) => pin.to_text(),
            Err(BadPin::Failed) => {
                super::toast(&to, t("No PIN could be made: the system gave no random numbers"));
                return;
            }
            Err(_) => {
                super::toast(&to, &f("A PIN of {0} to {1} characters", &[&PIN_MIN, &PIN_MAX]));
                return;
            }
        };
        entry.set_text("");
        let to = to.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || os::secret::write(PIN_SECRET, "", &kept)).await {
                Ok(Ok(())) => {
                    super::toast(&to, t("PIN saved: phones type with it from now on"));
                    super::tell_tray();
                }
                Ok(Err(e)) => super::toast(&to, &f("The keyring didn't keep it: {0}", &[&e])),
                Err(_) => super::toast(&to, t("The keyring couldn't be reached")),
            }
        });
    });
    send.bind_property("active", &pin, "visible").sync_create().build();
    group.add(&pin);

    let answer = switch(
        t("Phones may answer dialogs"),
        t("A permission or a question the session asks, with its one-time options only"),
        p.web_answer,
    );
    let (pr, to) = (prefs.clone(), toasts.clone());
    answer.connect_active_notify(move |row| changed(&pr, &to, |p| p.web_answer = row.is_active()));
    send.bind_property("active", &answer, "visible").sync_create().build();
    group.add(&answer);
    (pin, send)
}

/// The paired devices' rows: each with Remove, and its right to type while typing from phones
/// is on (`send`). `rows`: those added before, taken out first.
fn device_rows_of(expander: &adw::ExpanderRow, devices: &Value, send: &adw::SwitchRow) -> Vec<adw::ActionRow> {
    let mut rows = Vec::new();
    let list = devices.as_array().cloned().unwrap_or_default();
    expander.set_subtitle(&match list.len() {
        0 => t("None yet").to_string(),
        1 => t("1 phone").to_string(),
        n => f("{0} phones", &[&n]),
    });
    for d in &list {
        let row = adw::ActionRow::builder().title(d["name"].as_str().unwrap_or("?")).use_markup(false).build();
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(t("Remove"))
            .valign(gtk::Align::Center)
            .build();
        remove.add_css_class("destructive-action");
        let id = d["id"].as_str().unwrap_or_default().to_string();
        let name = d["name"].as_str().unwrap_or("?").to_string();
        // Its right to type, shown while typing from phones is on (as on Windows).
        let may = gtk::Switch::builder()
            .active(d["may_send"] == true)
            .valign(gtk::Align::Center)
            .tooltip_text(t("May type into sessions"))
            .build();
        send.bind_property("active", &may, "visible").sync_create().build();
        let who = id.clone();
        may.connect_active_notify(move |may| call("MaySend", Some(&(who.as_str(), may.is_active()).to_variant())));
        row.add_suffix(&may);
        remove.connect_clicked(move |button| {
            let id = id.clone();
            super::confirm(
                button,
                &f("Remove {0}?", &[&name]),
                t("It can't see this PC's sessions any more; to use it again, pair it again."),
                t("Remove"),
                move || call("Revoke", Some(&(id.as_str(),).to_variant())),
            );
        });
        row.add_suffix(&remove);
        expander.add_row(&row);
        rows.push(row);
    }
    if list.len() > 1 {
        let all = adw::ActionRow::builder().title(t("Remove all")).activatable(true).build();
        all.add_css_class("error");
        all.connect_activated(|row| {
            super::confirm(
                row,
                t("Remove all paired phones?"),
                t("None of them can see this PC's sessions any more; to use one again, pair it again."),
                t("Remove all"),
                || call("RevokeAll", None),
            );
        });
        expander.add_row(&all);
        rows.push(all);
    }
    rows
}

/// The activity log: what phones did and tried, the newest first, as the tray lists it (the
/// core's rows), with Clear log; filled again only when it changed.
struct Log {
    expander: adw::ExpanderRow,
    rows: super::Rows<Value, adw::ActionRow>,
}

impl Log {
    fn new(group: &adw::PreferencesGroup) -> Log {
        let expander = adw::ExpanderRow::builder()
            .title(t("Phone activity"))
            .subtitle(t(
                "What phones sent, answered and tried here: wrong PINs, requests to pair. Only on this PC, for 30 days, a text's start only.",
            ))
            .build();
        group.add(&expander);
        Log { expander, rows: super::Rows::default() }
    }

    /// Shows `activity` (the tray's rows), unless it's what shows already.
    fn show(&self, activity: &Value) {
        self.rows.renew(activity, |old| self.expander.remove(old), || self.rows_of(activity));
    }

    /// The rows of `activity`, added to the list: one per entry and Clear log, or that there's
    /// nothing yet.
    fn rows_of(&self, activity: &Value) -> Vec<adw::ActionRow> {
        let entries: Vec<Row> = serde_json::from_value(activity.clone()).unwrap_or_default();
        let mut rows = Vec::new();
        if entries.is_empty() {
            let none = adw::ActionRow::builder()
                .title(t("Nothing yet: what phones send, answer or try shows here."))
                .use_markup(false)
                .build();
            self.expander.add_row(&none);
            return vec![none];
        }
        for entry in &entries {
            let row = adw::ActionRow::builder().title(&entry.headline).use_markup(false).build();
            let icon = gtk::Image::new();
            row.add_prefix(&icon);
            super::show_status(&row, &icon, &Status::new(entry.tone, &entry.detail));
            self.expander.add_row(&row);
            rows.push(row);
        }
        let clear = adw::ActionRow::builder().title(t("Clear log")).activatable(true).build();
        clear.add_css_class("error");
        // The demo keeps nothing to clear.
        clear.set_sensitive(!demo::active());
        clear.connect_activated(|row| {
            super::confirm(
                row,
                t("Clear the activity log?"),
                t("What phones sent, answered and tried so far is forgotten; it can't be brought back."),
                t("Clear log"),
                || call("ClearLog", None),
            );
        });
        self.expander.add_row(&clear);
        rows.push(clear);
        rows
    }
}

/// The pairing window: a code from the tray as a QR code, the address, the certificate to
/// compare, how long the code lasts, and the question when a phone that sent it asks.
pub fn pairing_window(app: &adw::Application, parent: Option<&gtk::Window>) -> adw::Window {
    // One at a time: a second would ask for a code of its own, and closing either would end the
    // other's.
    if let Some(open) = app.windows().into_iter().find(|w| w.widget_name() == super::PAIR) {
        if let Ok(open) = open.downcast::<adw::Window>() {
            return open;
        }
    }
    let window = adw::Window::builder()
        .application(app)
        .title(t("Pair a phone"))
        .default_width(420)
        .modal(parent.is_some())
        .build();
    window.set_widget_name(super::PAIR);
    if let Some(p) = parent {
        window.set_transient_for(Some(p));
    }
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(24);
    content.set_margin_bottom(24);
    content.set_margin_start(24);
    content.set_margin_end(24);
    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));
    window.set_content(Some(&view));

    let help = gtk::Label::builder()
        .label(t("Scan it with the phone's camera. Then compare the number both show, and allow the phone here."))
        .wrap(true)
        .build();
    content.append(&help);
    let url: Rc<RefCell<String>> = Rc::default();
    let qr = gtk::DrawingArea::builder().content_width(240).content_height(240).halign(gtk::Align::Center).build();
    {
        let url = url.clone();
        qr.set_draw_func(move |_, cr, w, h| draw_qr(cr, w, h, &url.borrow()));
    }
    content.append(&qr);
    let address = gtk::Label::builder().selectable(true).wrap(true).build();
    content.append(&address);
    let fingerprint = gtk::Label::builder().selectable(true).wrap(true).build();
    fingerprint.add_css_class("dim-label");
    content.append(&fingerprint);
    let left = gtk::Label::new(None);
    left.add_css_class("dim-label");
    content.append(&left);

    let asking = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let question = gtk::Label::builder().wrap(true).build();
    question.add_css_class("title-4");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::Center);
    let allow = gtk::Button::with_label(t("Allow"));
    allow.add_css_class("suggested-action");
    let deny = gtk::Button::with_label(t("Don't allow"));
    buttons.append(&deny);
    buttons.append(&allow);
    asking.append(&question);
    asking.append(&buttons);
    asking.set_visible(false);
    content.append(&asking);
    // The number shown with the question: the answer is for that phone only.
    let shown_check: Rc<RefCell<String>> = Rc::default();
    for (button, allows) in [(&allow, true), (&deny, false)] {
        let shown = shown_check.clone();
        button.connect_clicked(move |_| call("Answer", Some(&(allows, shown.borrow().clone()).to_variant())));
    }
    let again = gtk::Button::with_label(t("New code"));
    again.set_halign(gtk::Align::Center);
    again.connect_clicked(|_| call("Pair", None));
    content.append(&again);

    call("Pair", None);
    let devices_before: Rc<RefCell<Option<usize>>> = Rc::default();
    let weak = window.downgrade();
    glib::timeout_add_seconds_local(1, move || {
        let Some(window) = weak.upgrade() else { return glib::ControlFlow::Break };
        let (qr, url, address, fingerprint, left, asking, question, before, shown) = (
            qr.clone(),
            url.clone(),
            address.clone(),
            fingerprint.clone(),
            left.clone(),
            asking.clone(),
            question.clone(),
            devices_before.clone(),
            shown_check.clone(),
        );
        state(move |s| {
            let count = s["devices"].as_array().map_or(0, Vec::len);
            let first = *before.borrow();
            if first.is_none() {
                *before.borrow_mut() = Some(count);
            } else if first.is_some_and(|n| count > n) {
                // A phone paired: done.
                window.close();
                return;
            }
            let code = &s["code"];
            let now = code["url"].as_str().unwrap_or_default().to_string();
            if *url.borrow() != now {
                *url.borrow_mut() = now;
                qr.queue_draw();
            }
            address.set_label(code["address"].as_str().unwrap_or_else(|| code["error"].as_str().unwrap_or("…")));
            let ca = s["cert"]["ca"].as_str().unwrap_or_default();
            fingerprint.set_label(&f("Certificate: {0}", &[&ca]));
            let secs = code["seconds_left"].as_i64().unwrap_or(0);
            left.set_label(&if secs > 0 { f("The code runs out in {0} s", &[&secs]) } else { String::new() });
            let ask = &s["asking"];
            asking.set_visible(ask.is_object());
            if ask.is_object() {
                let (name, check) = (ask["name"].as_str().unwrap_or("?"), ask["check"].as_str().unwrap_or("?"));
                question.set_label(&f("{0} asks to pair. Does it show {1}?", &[&name, &check]));
                *shown.borrow_mut() = check.to_string();
            }
        });
        glib::ControlFlow::Continue
    });
    window.connect_close_request(|_| {
        call("CancelPair", None);
        glib::Propagation::Proceed
    });
    window
}

/// `text` as a QR code, black on white with its quiet zone, as large as fits.
fn draw_qr(cr: &gtk::cairo::Context, width: i32, height: i32, text: &str) {
    use qrcodegen::{QrCode, QrCodeEcc};
    cr.set_source_rgb(1.0, 1.0, 1.0);
    let _ = cr.paint();
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return };
    if text.is_empty() {
        return;
    }
    let modules = code.size() + 8;
    let cell = f64::from(width.min(height)) / f64::from(modules);
    let offset = |n: i32| f64::from(n + 4) * cell;
    cr.set_source_rgb(0.0, 0.0, 0.0);
    for y in 0..code.size() {
        for x in 0..code.size() {
            if code.get_module(x, y) {
                cr.rectangle(offset(x), offset(y), cell, cell);
            }
        }
    }
    let _ = cr.fill();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn says_how_the_companion_stands() {
        assert_eq!(
            phase_text(&json!({"phase": "listening", "listening": ["192.168.1.20:47832"]})),
            "Listening on https://192.168.1.20:47832"
        );
        assert_eq!(phase_text(&json!({"phase": "off"})), "Off");
        assert_eq!(phase_text(&json!({"phase": "failed", "failure": "Port 1 is taken"})), "Port 1 is taken");
    }
}
