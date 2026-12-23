//! Showing a file a statistics list names in the file manager, as Windows' lists do in Explorer:
//! the file marked in its folder, or, when it's gone, the nearest folder that's still there. The
//! file itself is never opened: its path comes from a transcript.

use crate::i18n::{f, t};
use adw::prelude::*;
use gtk::{gio, glib};
use std::path::{Path, PathBuf};
use trayward_core::lists::nearest_folder;

/// `row`, showing the file or folder at `path` when it's activated. One whose path isn't whole (a
/// bare name, a path of a session on Windows) can't be found from here: its row stays as it is.
pub fn shows(row: adw::ActionRow, path: &Path) -> adw::ActionRow {
    if !path.is_absolute() {
        return row;
    }
    row.set_activatable(true);
    let icon = gtk::Image::from_icon_name("folder-open-symbolic");
    icon.set_tooltip_text(Some(t("Show in its folder")));
    row.add_suffix(&icon);
    let path = path.to_path_buf();
    row.connect_activated(move |row| show(row.root().and_downcast::<gtk::Window>(), path.clone()));
    row
}

/// Shows `path` in the file manager; the disk is looked at on a thread.
fn show(window: Option<gtk::Window>, path: PathBuf) {
    glib::spawn_future_local(async move {
        // What to show, and whether it's the path itself, to mark in its folder.
        let look = move || {
            let there = path.exists();
            let at = if there { Some(path) } else { nearest_folder(&path).map(Path::to_path_buf) };
            at.map(|at| (at, there))
        };
        let Ok(Some((at, there))) = gio::spawn_blocking(look).await else { return };
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&at)));
        let over = window.clone();
        let done = move |done: Result<(), glib::Error>| {
            if let Err(e) = done {
                super::export::tell(window.as_ref(), &f("Couldn't open it: {0}", &[&e]));
            }
        };
        if there {
            launcher.open_containing_folder(over.as_ref(), gio::Cancellable::NONE, done);
        } else {
            launcher.launch(over.as_ref(), gio::Cancellable::NONE, done);
        }
    });
}
