//! The settings window's page of extensions: the session mailbox (its folder, found or pasted,
//! and its inboxes) and the user's own extensions (their folder, and a switch for each file
//! found), as Windows' Extensions page. What's in the folders is the tray's (it reads them):
//! asked over `App1.State` once a second while the page is shown.

use super::settings::{changed, switch};
use crate::i18n::{f, t};
use crate::prefs::Prefs;
use crate::state::{ExtensionFile, Mailbox, State};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use trayward_core::mailbox;
use trayward_core::mailbox::InboxRow;

/// The page's groups.
pub fn page(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let groups =
        [mailbox_group(prefs, toasts), inboxes_group(prefs), own_group(prefs, toasts), files_group(prefs, toasts)];
    for (group, _) in &groups {
        page.add(group);
    }
    // The tray is asked once for the whole page, and each group shows its part.
    super::follow_state(&page, move |state| groups.iter().for_each(|(_, show)| show(state)));
    page
}

/// A group of the page, and how it shows what the tray says.
type Group = (adw::PreferencesGroup, Box<dyn Fn(&State)>);

/// The mailbox's switch and its folder: how it stands, Paste, and Find it while one is set.
fn mailbox_group(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> Group {
    let p = prefs.borrow().clone();
    let group = adw::PreferencesGroup::builder()
        .title(t("Mailbox"))
        .description(t(
            "For sessions that can't message each other: they leave Markdown messages in each other's inbox folders. The menu shows what's unread and what was handled; Trayward only reads the folder.",
        ))
        .build();
    let on = switch(t("Mailbox"), t("Mail between Claude sessions in a shared folder"), p.mailbox);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.mailbox = row.is_active()));
    group.add(&on);

    let folder = adw::ActionRow::builder().title(t("Folder")).use_markup(false).build();
    let icon = gtk::Image::new();
    folder.add_suffix(&icon);
    let paste = button(t("Paste"), "edit-paste-symbolic");
    let (pr, to) = (prefs.clone(), toasts.clone());
    paste.connect_clicked(move |button| paste_folder(button, &pr, &to));
    folder.add_suffix(&paste);
    let find = gtk::Button::builder().label(t("Find it")).valign(gtk::Align::Center).build();
    let (pr, to) = (prefs.clone(), toasts.clone());
    find.connect_clicked(move |_| changed(&pr, &to, |p| p.mailbox_dir = None));
    folder.add_suffix(&find);
    on.bind_property("active", &folder, "visible").sync_create().build();
    group.add(&folder);

    let pr = prefs.clone();
    let show = move |state: &State| {
        super::show_status(&folder, &icon, &state.mailbox.line);
        // Find it: back to looking for it, while a folder is set by hand.
        find.set_visible(pr.borrow().mailbox_dir.is_some());
    };
    (group, Box::new(show))
}

/// The mailbox's inboxes: what's unread and handled in each, and whether a session works there.
fn inboxes_group(prefs: &Rc<RefCell<Prefs>>) -> Group {
    let group = adw::PreferencesGroup::builder().title(t("Inboxes")).build();
    group.set_visible(false);
    let shown: super::Rows<Vec<InboxRow>, adw::ActionRow> = super::Rows::default();
    let pr = prefs.clone();
    let rows = group.clone();
    let show = move |state: &State| {
        let Mailbox { inboxes, .. } = &state.mailbox;
        rows.set_visible(pr.borrow().mailbox && !inboxes.is_empty());
        shown.renew(inboxes, |old| rows.remove(old), || inboxes.iter().map(|inbox| inbox_row(&rows, inbox)).collect());
    };
    (group, Box::new(show))
}

/// An inbox's row, added to `group`.
fn inbox_row(group: &adw::PreferencesGroup, inbox: &InboxRow) -> adw::ActionRow {
    // An inbox's name is a folder's: never read as markup.
    let row = adw::ActionRow::builder().title(inbox.name.as_str()).use_markup(false).build();
    row.set_subtitle(&inbox_line(inbox));
    if inbox.unread > 0 {
        row.add_suffix(&gtk::Image::from_icon_name("mail-unread-symbolic"));
    }
    group.add(&row);
    row
}

/// `2 unread · 14h · 26 handled, the last 2h ago · a session works there`.
fn inbox_line(inbox: &InboxRow) -> String {
    let unread = match &inbox.waiting {
        Some(waited) => f("{0} unread · {1}", &[&inbox.unread, waited]),
        None => f("{0} unread", &[&inbox.unread]),
    };
    let done = match &inbox.last_done {
        Some(ago) => f("{0} handled, the last {1} ago", &[&inbox.done, ago]),
        None => f("{0} handled", &[&inbox.done]),
    };
    let mut parts = vec![unread, done];
    if inbox.session {
        parts.push(t("a session works there").to_string());
    }
    parts.join(" · ")
}

/// The own extensions' switch and their folder, with Open.
fn own_group(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> Group {
    let p = prefs.borrow().clone();
    let group = adw::PreferencesGroup::builder()
        .title(t("Your custom extensions"))
        .description(t(
            "Programs of your own show what they do in the menu and the tooltip: each writes a JSON file into this folder. Trayward only reads it; nothing in it is run, opened or sent anywhere. docs/extensions.md has the format, and an example.",
        ))
        .build();
    let on =
        switch(t("Your custom extensions"), t("What your own programs report, through JSON files"), p.own_extensions);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.own_extensions = row.is_active()));
    group.add(&on);
    let folder = adw::ActionRow::builder().title(t("Extensions folder")).use_markup(false).build();
    let icon = gtk::Image::new();
    folder.add_suffix(&icon);
    let open = button(t("Open"), "folder-open-symbolic");
    folder.add_suffix(&open);
    on.bind_property("active", &folder, "visible").sync_create().build();
    group.add(&folder);
    let dir: Rc<RefCell<Option<String>>> = Rc::default();
    let (known, to) = (dir.clone(), toasts.clone());
    open.connect_clicked(move |button| open_folder(button, known.borrow().clone(), &to));
    let show = move |state: &State| {
        super::show_status(&folder, &icon, &state.extensions.line);
        dir.replace(state.extensions.dir.clone());
    };
    (group, Box::new(show))
}

/// Each file found: its extension's switch (a new one is off), or what's wrong with it.
fn files_group(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> Group {
    let group = adw::PreferencesGroup::builder().title(t("Files")).build();
    group.set_visible(false);
    let empty = adw::ActionRow::builder().title(t("No extension files found yet")).build();
    group.add(&empty);
    let shown: super::Rows<Vec<ExtensionFile>, adw::PreferencesRow> = super::Rows::default();
    let (pr, toasts) = (prefs.clone(), toasts.clone());
    let rows = group.clone();
    let show = move |state: &State| {
        let files = &state.extensions.files;
        rows.set_visible(pr.borrow().own_extensions);
        empty.set_visible(files.is_empty());
        shown.renew(
            files,
            |old| rows.remove(old),
            || files.iter().map(|file| file_row(&rows, &pr, &toasts, file)).collect(),
        );
    };
    (group, Box::new(show))
}

/// A file's row, added to `group`: its extension's switch, or what's wrong with the file.
fn file_row(
    group: &adw::PreferencesGroup,
    prefs: &Rc<RefCell<Prefs>>,
    toasts: &adw::ToastOverlay,
    file: &ExtensionFile,
) -> adw::PreferencesRow {
    let row: adw::PreferencesRow = match &file.id {
        Some(id) => file_switch(prefs, toasts, file, id).upcast(),
        None => {
            let row = adw::ActionRow::builder().title(file.label.as_str()).use_markup(false).build();
            let icon = gtk::Image::new();
            row.add_suffix(&icon);
            let line = trayward_core::status::Status::bad(file.detail.clone());
            super::show_status(&row, &icon, &line);
            row.upcast()
        }
    };
    group.add(&row);
    row
}

/// An extension's switch: shown in the menu and the tooltip, or not.
fn file_switch(
    prefs: &Rc<RefCell<Prefs>>,
    toasts: &adw::ToastOverlay,
    file: &ExtensionFile,
    id: &str,
) -> adw::SwitchRow {
    // What a file says is text: never read as markup.
    let row = adw::SwitchRow::builder()
        .title(file.label.as_str())
        .subtitle(file.detail.as_str())
        .use_markup(false)
        .active(prefs.borrow().extensions_on.iter().any(|on| on == id))
        .build();
    let (pr, to, id) = (prefs.clone(), toasts.clone(), id.to_string());
    row.connect_active_notify(move |row| {
        let on = row.is_active();
        changed(&pr, &to, |p| {
            p.extensions_on.retain(|known| *known != id);
            if on {
                p.extensions_on.push(id.clone());
            }
        });
    });
    row
}

/// A button with an icon and a label, as the settings' rows have them.
fn button(label: &str, icon: &str) -> gtk::Button {
    let content = adw::ButtonContent::builder().label(label).icon_name(icon).build();
    gtk::Button::builder().child(&content).valign(gtk::Align::Center).build()
}

/// Takes the mailbox's folder from the clipboard: a path, as a file manager or a terminal copies
/// it. Looked at on a thread (a network folder can take long to answer); one that isn't a folder
/// is said, and the settings stay as they were.
fn paste_folder(button: &gtk::Button, prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) {
    let (pr, to) = (prefs.clone(), toasts.clone());
    button.clipboard().read_text_async(gio::Cancellable::NONE, move |text| {
        let path = mailbox::pasted(text.ok().flatten().as_deref().unwrap_or_default());
        glib::spawn_future_local(async move {
            let checked = path.clone();
            let folder = gio::spawn_blocking(move || {
                std::path::Path::new(&checked).is_absolute() && std::path::Path::new(&checked).is_dir()
            })
            .await
            .unwrap_or(false);
            if folder {
                changed(&pr, &to, |p| p.mailbox_dir = Some(path));
            } else {
                to.add_toast(adw::Toast::new(t("No folder's path on the clipboard")));
            }
        });
    });
}

/// Opens the extensions' folder in the file manager, made first if it isn't there yet (on a
/// thread: no folder is touched on the window's own).
fn open_folder(button: &gtk::Button, dir: Option<String>, toasts: &adw::ToastOverlay) {
    let Some(dir) = dir else { return };
    let parent = button.root().and_downcast::<gtk::Window>();
    let to = toasts.clone();
    glib::spawn_future_local(async move {
        let made = dir.clone();
        let _ = gio::spawn_blocking(move || std::fs::create_dir_all(made)).await;
        gtk::FileLauncher::new(Some(&gio::File::for_path(&dir))).launch(
            parent.as_ref(),
            gio::Cancellable::NONE,
            move |done| {
                if let Err(e) = done {
                    to.add_toast(adw::Toast::new(&f("Couldn't open it: {0}", &[&e])));
                }
            },
        );
    });
}
