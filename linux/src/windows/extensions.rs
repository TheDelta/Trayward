//! The settings window's pages of the session mailbox (its folder, found or pasted, and its
//! inboxes) and of the user's own extensions (their folder, and a switch for each file found), as
//! Windows' Mailbox and Custom extensions pages; each is switched on and off on the Extensions
//! page. What's in the folders is the tray's (it reads them): asked over `App1.State` whenever
//! the tray says it changed.

use super::settings::Settings;
use crate::i18n::{f, t};
use crate::state::{ExtensionFile, State};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use trayward_core::extensions::options::{self, Kind, Pick, Setting};
use trayward_core::mailbox;
use trayward_core::mailbox::InboxRow;

/// A page of `groups`, the tray asked once for the whole page and each group showing its part.
fn page_of(groups: Vec<Group>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    for (group, _) in &groups {
        page.add(group);
    }
    super::follow_state(&page, move |state| groups.iter().for_each(|(_, show)| show(state)));
    page
}

/// The mailbox's page: its folder, and its inboxes.
pub fn mailbox_page(s: &Settings) -> adw::PreferencesPage {
    page_of(vec![mailbox_group(s), inboxes_group()])
}

/// The user's own extensions' page: their folder, and each file found.
pub fn custom_page(s: &Settings) -> adw::PreferencesPage {
    page_of(vec![own_group(s), files_group(s)])
}

/// A group of a page, and how it shows what the tray says.
type Group = (adw::PreferencesGroup, Box<dyn Fn(&State)>);

/// The mailbox's folder: how it stands, Paste, and Find it while one is set.
fn mailbox_group(s: &Settings) -> Group {
    let group = adw::PreferencesGroup::builder()
        .title(t("Mailbox"))
        .description(t(
            "For sessions that can't message each other: they leave Markdown messages in each other's inbox folders. The menu shows what's unread and what was handled; Trayward only reads the folder.",
        ))
        .build();
    let folder = adw::ActionRow::builder().title(t("Folder")).use_markup(false).build();
    let icon = gtk::Image::new();
    folder.add_suffix(&icon);
    let paste = button(t("Paste"), "edit-paste-symbolic");
    let me = s.clone();
    paste.connect_clicked(move |button| paste_folder(button, &me));
    folder.add_suffix(&paste);
    let find = gtk::Button::builder().label(t("Find it")).valign(gtk::Align::Center).build();
    let me = s.clone();
    find.connect_clicked(move |_| me.change(|p| p.mailbox_dir = None, || {}));
    folder.add_suffix(&find);
    group.add(&folder);

    let me = s.clone();
    let show = move |state: &State| {
        super::show_status(&folder, &icon, &state.mailbox.line);
        // Find it: back to looking for it, while a folder is set by hand.
        find.set_visible(me.get().mailbox_dir.is_some());
    };
    (group, Box::new(show))
}

/// The mailbox's inboxes: what's unread and handled in each, and whether a session works there.
fn inboxes_group() -> Group {
    let group = adw::PreferencesGroup::builder().title(t("Inboxes")).build();
    group.set_visible(false);
    let shown: super::Rows<Vec<InboxRow>, adw::ActionRow> = super::Rows::default();
    let rows = group.clone();
    let show = move |state: &State| {
        let inboxes = &state.mailbox.inboxes;
        rows.set_visible(!inboxes.is_empty());
        shown.renew(inboxes, |old| rows.remove(old), || inboxes.iter().map(|inbox| inbox_row(&rows, inbox)).collect());
    };
    (group, Box::new(show))
}

/// An inbox's row, added to `group`.
fn inbox_row(group: &adw::PreferencesGroup, inbox: &InboxRow) -> adw::ActionRow {
    // An inbox's name is a folder's: never read as markup.
    let row = adw::ActionRow::builder().title(inbox.name.as_str()).use_markup(false).build();
    row.set_subtitle(&super::format::inbox_line(inbox));
    if inbox.unread > 0 {
        row.add_suffix(&gtk::Image::from_icon_name("mail-unread-symbolic"));
    }
    group.add(&row);
    row
}

/// The own extensions' folder, with Open.
fn own_group(s: &Settings) -> Group {
    let group = adw::PreferencesGroup::builder()
        .title(t("Your custom extensions"))
        .description(t(
            "Programs of your own show what they do in the menu and the tooltip: each writes a JSON file into this folder. Trayward only reads it; nothing in it is run, opened or sent anywhere. docs/extensions.md has the format, and an example.",
        ))
        .build();
    let folder = adw::ActionRow::builder().title(t("Extensions folder")).use_markup(false).build();
    let icon = gtk::Image::new();
    folder.add_suffix(&icon);
    let open = button(t("Open"), "folder-open-symbolic");
    folder.add_suffix(&open);
    group.add(&folder);
    let dir: Rc<RefCell<Option<String>>> = Rc::default();
    let (known, me) = (dir.clone(), s.clone());
    open.connect_clicked(move |button| open_folder(button, known.borrow().clone(), &me));
    let show = move |state: &State| {
        super::show_status(&folder, &icon, &state.extensions.line);
        dir.replace(state.extensions.dir.clone());
    };
    (group, Box::new(show))
}

/// Each file found: its extension's switch (a new one is off), or what's wrong with it.
fn files_group(s: &Settings) -> Group {
    let group = adw::PreferencesGroup::builder().title(t("Files")).build();
    let empty = adw::ActionRow::builder().title(t("No extension files found yet")).build();
    group.add(&empty);
    let shown: super::Rows<Vec<ExtensionFile>, adw::PreferencesRow> = super::Rows::default();
    let me = s.clone();
    let rows = group.clone();
    let open: Open = Rc::default();
    let show = move |state: &State| {
        let files = &state.extensions.files;
        empty.set_visible(files.is_empty());
        let dir = state.extensions.dir.as_deref();
        let make = || files.iter().map(|file| file_row(&rows, &me, file, dir, &open)).collect();
        shown.renew(files, |old| rows.remove(old), make);
    };
    (group, Box::new(show))
}

/// The extensions whose options are open, by id: they stay so when the rows are made anew.
type Open = Rc<RefCell<HashSet<String>>>;

/// A file's row, added to `group`: its extension's switch (and its options, unfolding under it),
/// or what's wrong with the file. `dir`: the extensions' folder.
fn file_row(
    group: &adw::PreferencesGroup,
    s: &Settings,
    file: &ExtensionFile,
    dir: Option<&str>,
    open: &Open,
) -> adw::PreferencesRow {
    let row: adw::PreferencesRow = match &file.id {
        Some(id) if !file.options.is_empty() => file_options(s, file, id, dir, open).upcast(),
        Some(id) => file_switch(s, file, id).upcast(),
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

/// An extension's switch: shown in the menu and the tooltip, or not; put back when its change
/// couldn't be saved.
fn file_switch(s: &Settings, file: &ExtensionFile, id: &str) -> adw::SwitchRow {
    // What a file says is text: never read as markup.
    let row = adw::SwitchRow::builder()
        .title(file.label.as_str())
        .subtitle(file.detail.as_str())
        .use_markup(false)
        .active(s.get().extensions_on.iter().any(|on| on == id))
        .build();
    let (me, id) = (s.clone(), id.to_string());
    row.connect_active_notify(move |row| {
        let (on, back) = (row.is_active(), row.downgrade());
        turn(&me, id.clone(), on, move || {
            if let Some(row) = back.upgrade() {
                row.set_active(!on);
            }
        });
    });
    row
}

/// An extension's row with its options under it, and its switch at the end.
fn file_options(s: &Settings, file: &ExtensionFile, id: &str, dir: Option<&str>, open: &Open) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .title(file.label.as_str())
        .subtitle(file.detail.as_str())
        .use_markup(false)
        .expanded(open.borrow().contains(id))
        .build();
    let (known, name) = (open.clone(), id.to_string());
    row.connect_expanded_notify(move |row| {
        if row.is_expanded() {
            known.borrow_mut().insert(name.clone());
        } else {
            known.borrow_mut().remove(&name);
        }
    });
    let shown = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(s.get().extensions_on.iter().any(|on| on == id))
        .build();
    shown.update_property(&[gtk::accessible::Property::Label(file.label.as_str())]);
    let (me, name) = (s.clone(), id.to_string());
    shown.connect_active_notify(move |switch| {
        let (on, back) = (switch.is_active(), switch.downgrade());
        turn(&me, name.clone(), on, move || {
            if let Some(switch) = back.upgrade() {
                switch.set_active(!on);
            }
        });
    });
    row.add_suffix(&shown);
    // As they stand, shared by the option's rows: each pick writes them all.
    let picks = Rc::new(RefCell::new(file.options.clone()));
    for (at, option) in file.options.iter().enumerate() {
        let (me, id, dir, picks) = (s.clone(), id.to_string(), dir.map(String::from), picks.clone());
        let save = move |pick: Pick| {
            let changed = picks.borrow_mut().get_mut(at).is_some_and(|o| o.pick(&pick));
            if let Some(dir) = dir.clone().filter(|_| changed) {
                save_options(&me, dir, id.clone(), picks.borrow().clone());
            }
        };
        row.add_row(&option_row(option, save));
    }
    row
}

/// An option's row: a switch, or a list of its values. `save` takes what's picked.
fn option_row(option: &Setting, save: impl Fn(Pick) + 'static) -> adw::PreferencesRow {
    match &option.kind {
        Kind::Switch(on) => {
            let row = adw::SwitchRow::builder()
                .title(option.label.as_str())
                .subtitle(option.description.as_str())
                .use_markup(false)
                .active(*on)
                .build();
            row.connect_active_notify(move |row| save(Pick::On(row.is_active())));
            row.upcast()
        }
        Kind::Choice { choices, value } => {
            let names: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
            let at = choices.iter().position(|c| c.value == *value).and_then(|i| u32::try_from(i).ok());
            let row = adw::ComboRow::builder()
                .title(option.label.as_str())
                .subtitle(option.description.as_str())
                .use_markup(false)
                .model(&gtk::StringList::new(&names))
                .selected(at.unwrap_or(0))
                .build();
            let values: Vec<String> = choices.iter().map(|c| c.value.clone()).collect();
            row.connect_selected_notify(move |row| {
                let value = usize::try_from(row.selected()).ok().and_then(|i| values.get(i));
                if let Some(value) = value {
                    save(Pick::Value(value.clone()));
                }
            });
            row.upcast()
        }
    }
}

/// Writes an extension's picks for its program, on a thread; the tray sees the file change and
/// says how it stands. Nothing in the demo.
fn save_options(s: &Settings, dir: String, id: String, picks: Vec<Setting>) {
    if trayward_core::demo::active() {
        return;
    }
    let on = s.get().extensions_on.contains(&id);
    let me = s.clone();
    glib::spawn_future_local(async move {
        let saved = gio::spawn_blocking(move || options::save(std::path::Path::new(&dir), &id, &picks, on)).await;
        if let Err(e) = saved.unwrap_or_else(|_| Err(t("Failed").to_string())) {
            me.toast(&f("The settings couldn't be saved: {0}", &[&e]));
        }
    });
}

/// Switches the extension `id` on or off; `back` when that couldn't be saved.
fn turn(s: &Settings, id: String, on: bool, back: impl FnOnce() + 'static) {
    s.change(
        move |p| {
            p.extensions_on.retain(|known| *known != id);
            if on {
                p.extensions_on.push(id);
            }
        },
        back,
    );
}

/// A button with an icon and a label, as the settings' rows have them.
fn button(label: &str, icon: &str) -> gtk::Button {
    let content = adw::ButtonContent::builder().label(label).icon_name(icon).build();
    gtk::Button::builder().child(&content).valign(gtk::Align::Center).build()
}

/// Takes the mailbox's folder from the clipboard: a path, as a file manager or a terminal copies
/// it. Looked at on a thread (a network folder can take long to answer); one that isn't a folder
/// is said, and the settings stay as they were.
fn paste_folder(button: &gtk::Button, s: &Settings) {
    let me = s.clone();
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
                me.change(|p| p.mailbox_dir = Some(path), || {});
            } else {
                me.toast(t("No folder's path on the clipboard"));
            }
        });
    });
}

/// Opens the extensions' folder in the file manager, made first if it isn't there yet (on a
/// thread: no folder is touched on the window's own).
fn open_folder(button: &gtk::Button, dir: Option<String>, s: &Settings) {
    let Some(dir) = dir else { return };
    let parent = button.root().and_downcast::<gtk::Window>();
    let me = s.clone();
    glib::spawn_future_local(async move {
        let made = dir.clone();
        let _ = gio::spawn_blocking(move || std::fs::create_dir_all(made)).await;
        gtk::FileLauncher::new(Some(&gio::File::for_path(&dir))).launch(
            parent.as_ref(),
            gio::Cancellable::NONE,
            move |done| {
                if let Err(e) = done {
                    me.toast(&f("Couldn't open it: {0}", &[&e]));
                }
            },
        );
    });
}
