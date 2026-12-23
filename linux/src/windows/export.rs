//! Saving what a statistics page lists as CSV, as on Windows: the core's CSV text and file name
//! (`trayward_core::export`), saved where the user picks (GTK's file dialog, starting in
//! Downloads), written off the UI thread, then shown in its folder.

use crate::i18n::{f, t};
use adw::prelude::*;
use gtk::{gio, glib};
use trayward_core::{export, os};

/// A button that saves the CSV `csv` makes (when it's clicked: the list as it then is) as a file
/// named for `kind`.
pub fn button(kind: String, csv: impl Fn() -> String + 'static) -> gtk::Button {
    let button = gtk::Button::builder().icon_name("document-save-symbolic").tooltip_text(t("Save as CSV")).build();
    button.connect_clicked(move |b| save(b, &kind, csv()));
    button
}

/// [`button`] at the right of a row of its own.
pub fn bar(kind: String, csv: impl Fn() -> String + 'static) -> gtk::Widget {
    let button = button(kind, csv);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.set_halign(gtk::Align::End);
    row.append(&button);
    row.upcast()
}

/// Asks where to save `text` (as `trayward-<kind>-<time>.csv`), then writes it on a thread.
fn save(from: &gtk::Button, kind: &str, text: String) {
    let dialog = gtk::FileDialog::builder()
        .title(t("Save as CSV"))
        .initial_name(export::file_name(kind, os::now_ms() / 1000))
        .modal(true)
        .build();
    if let Some(dir) = glib::user_special_dir(glib::UserDirectory::Downloads) {
        dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
    }
    let window = from.root().and_downcast::<gtk::Window>();
    let over = window.clone();
    dialog.save(over.as_ref(), gio::Cancellable::NONE, move |picked| {
        // Cancelled: nothing to do.
        let Ok(file) = picked else { return };
        let Some(path) = file.path() else { return };
        glib::spawn_future_local(async move {
            let to = path.clone();
            let written = gio::spawn_blocking(move || std::fs::write(&to, text)).await;
            match written {
                Ok(Ok(())) => gtk::FileLauncher::new(Some(&file)).open_containing_folder(
                    window.as_ref(),
                    gio::Cancellable::NONE,
                    |_| {},
                ),
                Ok(Err(e)) => tell(window.as_ref(), &f("Couldn't save {0}:\n{1}", &[&path.display(), &e])),
                Err(_) => tell(window.as_ref(), &f("Couldn't save {0}:\n{1}", &[&path.display(), &t("Failed")])),
            }
        });
    });
}

/// Says `text` in a dialog over `window`.
pub(super) fn tell(window: Option<&gtk::Window>, text: &str) {
    gtk::AlertDialog::builder().message(text).modal(true).build().show(window);
}
