//! The settings window's web companion (experimental): on or off, its port, how it stands,
//! pairing a phone (a window with the QR code to scan, and the question whether to allow the
//! phone that sent it), typing from phones (on, its PIN in the keyring, answering dialogs), and
//! the paired devices, each with its right to type, and what phones did and tried (the activity
//! log, kept by the tray, with Clear log). The tray runs the companion: what this shows
//! and does goes over the tray's `Web1` interface on D-Bus (`web.rs` in the tray), asked again
//! whenever the tray says it changed.

use super::format;
use super::settings::Settings;
use crate::i18n::{f, t};
use crate::prefs::PIN_SECRET;
use crate::state::{Device, Web, WebPhase};
use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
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

/// Follows how the companion stands for `widget` (`None`: the tray doesn't run), as the tray
/// says it changed.
fn follow(widget: &impl IsA<gtk::Widget>, then: impl Fn(Option<&Web>) + 'static) {
    super::follow(widget, WEB, then);
}

/// The web companion group (it shows while the companion is on: its switch is on the Extensions
/// page).
pub fn group(s: &Settings) -> adw::PreferencesGroup {
    let p = s.get();
    let group = adw::PreferencesGroup::builder()
        .title(t("Web companion (experimental)"))
        .description(t(
            "Limits, sessions and live views on your phone, over your local network, from phones you pair. On Linux it listens on the PC's local addresses on Ethernet and Wi-Fi: switch it off on networks you don't trust.",
        ))
        .build();

    let port = adw::SpinRow::with_range(1024.0, 65535.0, 1.0);
    port.set_title(t("Port"));
    port.set_subtitle(t("No other program may use it"));
    port.set_value(f64::from(p.web_port));
    let me = s.clone();
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    port.connect_value_notify(move |row| {
        let Ok(v) = format!("{:.0}", row.value()).parse::<u16>() else { return };
        if let Some(earlier) = pending.borrow_mut().take() {
            earlier.remove();
        }
        let (me, done, back) = (me.clone(), pending.clone(), row.downgrade());
        // Saved also when the window closes before that.
        let hold = super::settings::hold();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
            let _hold = hold;
            done.borrow_mut().take();
            let was = me.get().web_port;
            me.change(
                |p| p.web_port = v,
                move || {
                    if let Some(row) = back.upgrade() {
                        row.set_value(f64::from(was));
                    }
                },
            );
        });
        *pending.borrow_mut() = Some(id);
    });
    group.add(&port);

    let status = adw::ActionRow::builder().title(t("Status")).use_markup(false).build();
    let icon = gtk::Image::new();
    status.add_suffix(&icon);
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

    let (pin, send) = sending(&group, s);

    let devices = adw::ExpanderRow::builder().title(t("Paired devices")).build();
    group.add(&devices);
    let device_rows: super::Rows<(Vec<Device>, bool), adw::ActionRow> = super::Rows::default();
    let log = Log::new(&group);
    group.add(&renew_row());
    group.add(&forget_row(s));

    // How it stands, again whenever the tray says it changed.
    let (status_shown, ca_shown, pair_shown, devices_shown, pin_shown, send_shown) = (
        status.downgrade(),
        ca.downgrade(),
        pair_row.downgrade(),
        devices.downgrade(),
        pin.downgrade(),
        send.downgrade(),
    );
    follow(&status, move |web| {
        let (Some(status), Some(ca), Some(pair_row), Some(devices), Some(pin), Some(send)) = (
            status_shown.upgrade(),
            ca_shown.upgrade(),
            pair_shown.upgrade(),
            devices_shown.upgrade(),
            pin_shown.upgrade(),
            send_shown.upgrade(),
        ) else {
            return;
        };
        let none = Web::default();
        let shown = web.unwrap_or(&none);
        // The tray reads the PIN only while phones may type: whether there's one isn't known else.
        pin.set_title(match (send.is_active(), shown.pin) {
            (false, _) => t("PIN for typing"),
            (true, true) => t("PIN for typing: set"),
            (true, false) => t("PIN for typing: none yet"),
        });
        super::show_status(&status, &icon, &format::web_phase(web, demo::active()));
        let fingerprint = shown.cert.as_ref().map(|c| c.ca.clone()).unwrap_or_default();
        ca.set_subtitle(&fingerprint);
        ca.set_visible(!fingerprint.is_empty());
        pair_row.set_sensitive(shown.phase == Some(WebPhase::Listening));
        // A phone gets the right to type only from a companion that listens and has a PIN.
        let ready = shown.pin && shown.phase == Some(WebPhase::Listening);
        device_rows.renew(
            &(shown.devices.clone(), ready),
            |old| devices.remove(old),
            || device_rows_of(&devices, &shown.devices, &send, ready),
        );
        log.show(&shown.activity);
    });
    pair.connect_clicked(|button| {
        let parent = button.root().and_downcast::<gtk::Window>();
        let app = parent.as_ref().and_then(GtkWindowExt::application);
        if let Some(app) = app.and_downcast::<adw::Application>() {
            pairing_window(&app, parent.as_ref()).present();
        }
    });
    // Its password (the PIN) is kept in the keyring: said when that's locked.
    super::add_keyring_row(&group);
    group
}

/// Typing from phones: on or off, the PIN they send (kept in the keyring, salted and hashed),
/// answering dialogs; the PIN's row, whose title the state says, and the switch.
fn sending(group: &adw::PreferencesGroup, s: &Settings) -> (adw::PasswordEntryRow, adw::SwitchRow) {
    let me = s.clone();
    let send = s.switch_asking(
        t("Phones may type"),
        t(
            "Into a session that runs in tmux, GNU screen, kitty or WezTerm, after the PIN; each text shows here as a notification",
        ),
        |p| p.web_send,
        |p, v| p.web_send = v,
        move |row, on| ask_to_type(&me, row, on),
    );
    group.add(&send);
    super::add_unknown_idle_row(
        group,
        t(
            "This desktop doesn't say how long the PC has been idle, so phones can't type here: keys go only once nobody used it for a while",
        ),
    );

    let pin = adw::PasswordEntryRow::builder().title(t("PIN for typing")).show_apply_button(true).build();
    pin.set_sensitive(!demo::active());
    let me = s.clone();
    pin.connect_apply(move |entry| {
        let kept = match Pin::new(&entry.text()) {
            Ok(pin) => pin.to_text(),
            Err(BadPin::Failed) => {
                me.toast(t("No PIN could be made: the system gave no random numbers"));
                return;
            }
            Err(_) => {
                me.toast(&f("A PIN of {0} to {1} characters", &[&PIN_MIN, &PIN_MAX]));
                return;
            }
        };
        entry.set_text("");
        let (said, on) = (me.clone(), me.get().web_send);
        let failed = |e: &str| f("The keyring didn't keep it: {0}", &[&e]);
        me.keyring(
            move || os::secret::write(PIN_SECRET, "", &kept),
            failed,
            move || {
                said.toast(if on {
                    t("PIN saved: phones type with it from now on")
                } else {
                    t("PIN saved: now phones can be allowed to type")
                });
                super::tell_tray();
            },
        );
    });
    group.add(&pin);

    let answer = s.switch_asking(
        t("Phones may answer dialogs"),
        t("A permission or a question the session asks, with its one-time options only"),
        |p| p.web_answer,
        |p, v| p.web_answer = v,
        |row, on| {
            super::agree(
                row,
                t("Let phones answer dialogs?"),
                t(
                    "The phones that may type then also answer the dialog a session shows while it waits for you: they allow or refuse a command or an edit once, pick an option of its question, or write an answer of their own. An allowed command runs with your permissions on this PC.\n\nLike typing, it's early and experimental, with the same risks: use it only on a network you trust and that's secured.",
                ),
                on,
            );
        },
    );
    send.bind_property("active", &answer, "visible").sync_create().build();
    group.add(&answer);
    (pin, send)
}

/// Asks before phones may type (`row` was switched on): a PIN first, as on Windows, then whether
/// they may, with what that lets happen. The keyring is looked at on a thread; whether a locked
/// one holds a PIN isn't known, so it isn't asked for one then.
fn ask_to_type(s: &Settings, row: &adw::SwitchRow, on: Box<dyn Fn()>) {
    let (s, row) = (s.clone(), row.downgrade());
    glib::spawn_future_local(async move {
        let look = || demo::active() || os::secret::read(PIN_SECRET).is_some() || os::secret::locked();
        let pin = gtk::gio::spawn_blocking(look).await.unwrap_or(false);
        let Some(row) = row.upgrade() else { return };
        if !pin {
            s.toast(t("Set a PIN first, then switch it on"));
            return;
        }
        super::agree(
            &row,
            t("Let phones type?"),
            t(
                "The phones you allow can type a line of text into your Claude Code sessions on this PC and press Enter. It's an early, experimental feature and may have security flaws or other bugs: anyone who got around them could run commands on this PC through a session. Use it only with your own phone, on a network you trust and that's secured.\n\nWhat a session does with a text, it does with its permissions on this PC: in auto mode, or with permissions skipped, without asking you.\n\nA phone needs your OK for each device below and the PIN; five wrong PINs take its right away.",
            ),
            on,
        );
    });
}

/// Makes a new certificate, once that's what's meant.
fn renew_row() -> adw::ActionRow {
    let row = red_row(t("New certificate"), t("Every phone has to install the new one"));
    row.connect_activated(|row| {
        super::confirm(
            row,
            t("Make a new certificate?"),
            t(
                "Every phone has to trust the new one: open the page, install its certificate again and remove the old one. Paired phones stay paired.",
            ),
            t("New certificate"),
            || call("Renew", None),
        );
    });
    row
}

/// Forgets the companion, once that's what's meant: the phones, the certificates and their keys and
/// the activity log (the tray's part), its switches and the PIN, as on Windows.
fn forget_row(s: &Settings) -> adw::ActionRow {
    let row = red_row(t("Forget everything"), t("Phones, certificate and keys, PIN and activity"));
    let me = s.clone();
    row.connect_activated(move |row| {
        let me = me.clone();
        super::confirm(
            row,
            t("Forget the web companion?"),
            t(
                "Every paired phone is removed, the certificate and its keys are deleted, the PIN and the activity log are forgotten, and the web companion is switched off. Remove the certificate from phones that installed it.",
            ),
            t("Forget everything"),
            move || {
                call("Forget", None);
                me.change_all(|p| {
                    p.web = false;
                    p.web_send = false;
                    p.web_answer = false;
                });
                let failed = |e: &str| f("The keyring didn't let it go: {0}", &[&e]);
                me.keyring(|| os::secret::delete(PIN_SECRET), failed, super::tell_tray);
            },
        );
    });
    row
}

/// A red row that does something that can't be taken back; not in the demo, which has nothing.
fn red_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).activatable(true).build();
    row.add_css_class("error");
    row.set_sensitive(!demo::active());
    row
}

/// The paired devices' rows, added to `expander`: each with Remove, and its right to type while
/// typing from phones is on (`send`), to give only while the companion can take it (`ready`).
fn device_rows_of(
    expander: &adw::ExpanderRow,
    list: &[Device],
    send: &adw::SwitchRow,
    ready: bool,
) -> Vec<adw::ActionRow> {
    let mut rows = Vec::new();
    expander.set_subtitle(&format::phones(list.len()));
    for d in list {
        let row = adw::ActionRow::builder().title(d.name.as_str()).use_markup(false).build();
        let (id, name) = (d.id.clone(), d.name.clone());
        // Its right to type, shown while typing from phones is on (as on Windows).
        let may = gtk::Switch::builder()
            .active(d.may_send)
            .valign(gtk::Align::Center)
            .tooltip_text(t("May type into sessions"))
            .build();
        send.bind_property("active", &may, "visible").sync_create().build();
        may.set_sensitive(ready || d.may_send);
        let (who, called, has) = (id.clone(), name.clone(), d.may_send);
        may.connect_active_notify(move |may| {
            // As the tray has it: put back below.
            if may.is_active() == has {
                return;
            }
            let who = who.clone();
            if has {
                call("MaySend", Some(&(who.as_str(), false).to_variant()));
                return;
            }
            // Given once the user agreed: the row is made again when the tray says it has it.
            may.set_active(false);
            super::agree(
                may,
                &f("Let {0} type?", &[&called]),
                t("It types into a session that waits for a prompt, after the PIN."),
                move || call("MaySend", Some(&(who.as_str(), true).to_variant())),
            );
        });
        row.add_suffix(&may);
        let remove = super::remove_button(
            &f("Remove {0}?", &[&name]),
            t("It can't see this PC's sessions any more; to use it again, pair it again."),
            move || call("Revoke", Some(&(id.as_str(),).to_variant())),
        );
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
    rows: super::Rows<Vec<Row>, adw::ActionRow>,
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
    fn show(&self, activity: &[Row]) {
        self.rows.renew(&activity.to_vec(), |old| self.expander.remove(old), || self.rows_of(activity));
    }

    /// The rows of `entries`, added to the list: one per entry and Clear log, or that there's
    /// nothing yet.
    fn rows_of(&self, entries: &[Row]) -> Vec<adw::ActionRow> {
        let mut rows = Vec::new();
        if entries.is_empty() {
            let none = adw::ActionRow::builder()
                .title(t("Nothing yet: what phones send, answer or try shows here."))
                .use_markup(false)
                .build();
            self.expander.add_row(&none);
            return vec![none];
        }
        for entry in entries {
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
    // Refused: the code is used up, a new one pairs again.
    let refused = Rc::new(Cell::new(false));
    for (button, allows) in [(&allow, true), (&deny, false)] {
        let (shown, refused) = (shown_check.clone(), refused.clone());
        button.connect_clicked(move |_| {
            refused.set(!allows);
            call("Answer", Some(&(allows, shown.borrow().clone()).to_variant()));
        });
    }
    let again = gtk::Button::with_label(t("New code"));
    again.set_halign(gtk::Align::Center);
    let anew = refused.clone();
    again.connect_clicked(move |_| {
        anew.set(false);
        call("Pair", None);
    });
    content.append(&again);

    call("Pair", None);
    let devices_before: Rc<RefCell<Option<usize>>> = Rc::default();
    let weak = window.downgrade();
    follow(&content, move |web| {
        let Some(window) = weak.upgrade() else { return };
        let Some(web) = web else {
            address.set_label(t("Trayward isn't running"));
            return;
        };
        let count = web.devices.len();
        let first = *devices_before.borrow();
        if first.is_none() {
            *devices_before.borrow_mut() = Some(count);
        } else if first.is_some_and(|n| count > n) {
            // A phone paired: done.
            window.close();
            return;
        }
        let code = web.code.clone().unwrap_or_default();
        if *url.borrow() != code.url {
            *url.borrow_mut() = code.url.clone();
            qr.queue_draw();
        }
        let error = code.error.as_deref().unwrap_or("…");
        address.set_label(if code.address.is_empty() { error } else { &code.address });
        let ca = web.cert.as_ref().map(|c| c.ca.as_str()).unwrap_or_default();
        fingerprint.set_label(&f("Certificate: {0}", &[&ca]));
        // A code that's no good any more isn't left to scan.
        let secs = code.seconds_left;
        let ended = !code.url.is_empty() && web.asking.is_none() && (secs <= 0 || refused.get());
        qr.set_visible(!ended);
        address.set_visible(!ended);
        left.set_label(&if ended && refused.get() {
            t("Not paired. Make a new code to pair a phone.").to_string()
        } else if ended {
            t("The code ran out. Make a new one to pair a phone.").to_string()
        } else if secs > 0 {
            f("The code runs out in {0} s", &[&secs])
        } else {
            String::new()
        });
        asking.set_visible(web.asking.is_some());
        if let Some(ask) = &web.asking {
            question.set_label(&f("{0} asks to pair. Does it show {1}?", &[&ask.name, &ask.check]));
            *shown_check.borrow_mut() = ask.check.clone();
        }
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
