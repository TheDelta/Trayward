//! The session mailbox and the user's own extensions: their readers (the core's, each on a thread
//! of its own, reading only while switched on) and what the app keeps of what they read. Both
//! only read their folders; an extension's file is text to show, never anything to open, run or
//! send (`docs/extensions.md`).

use super::{App, Arc, AtomicBool, Mutex, Ordering, Path, Prefs, launch, now, state, xdg_open};
use trayward_core::extensions::{self, Extension};
use trayward_core::mailbox;

/// The session mailbox's reader, and what it read.
pub(super) struct Mail {
    pub(super) on: Arc<AtomicBool>,
    /// Asks the reader to look now (switched on, another folder): it answers even if nothing changed.
    pub(super) poke: Arc<AtomicBool>,
    /// The folder set in the settings, for the reader.
    pub(super) dir: Arc<Mutex<Option<String>>>,
    pub(super) last: mailbox::Snapshot,
    /// Being looked for: switched on or set anew, and the reader hasn't answered yet.
    pub(super) searching: bool,
}

impl Mail {
    /// The reader's switches as `prefs` say, before it runs.
    pub(super) fn new(prefs: &Prefs) -> Mail {
        Mail {
            on: Arc::new(AtomicBool::new(prefs.mailbox)),
            poke: Arc::new(AtomicBool::new(false)),
            dir: Arc::new(Mutex::new(prefs.mailbox_dir.clone())),
            last: mailbox::Snapshot::default(),
            searching: prefs.mailbox,
        }
    }

    /// The settings went from `before` to `prefs`: switched on or another folder is looked at now.
    pub(super) fn set(&mut self, before: &Prefs, prefs: &Prefs) {
        self.on.store(prefs.mailbox, Ordering::Relaxed);
        if let Ok(mut dir) = self.dir.lock() {
            dir.clone_from(&prefs.mailbox_dir);
        }
        if prefs.mailbox != before.mailbox || prefs.mailbox_dir != before.mailbox_dir {
            self.last = mailbox::Snapshot::default();
            self.searching = prefs.mailbox;
            self.poke.store(true, Ordering::Relaxed);
        }
    }
}

/// The reader of the user's own extensions, and what it read.
pub(super) struct Own {
    pub(super) on: Arc<AtomicBool>,
    /// Asks the reader to look now.
    pub(super) poke: Arc<AtomicBool>,
    pub(super) last: extensions::Snapshot,
}

impl Own {
    pub(super) fn new(prefs: &Prefs) -> Own {
        Own {
            on: Arc::new(AtomicBool::new(prefs.own_extensions)),
            poke: Arc::new(AtomicBool::new(false)),
            last: extensions::Snapshot::default(),
        }
    }

    /// The settings went from `before` to `prefs`: switched on, the folder is read now; off,
    /// nothing of it is kept.
    pub(super) fn set(&mut self, before: &Prefs, prefs: &Prefs) {
        self.on.store(prefs.own_extensions, Ordering::Relaxed);
        self.tell(prefs);
        if prefs.own_extensions != before.own_extensions {
            self.last = extensions::Snapshot::default();
            self.poke.store(true, Ordering::Relaxed);
        }
    }
}

impl Own {
    /// The programs of those with options are told which are switched on.
    fn tell(&mut self, prefs: &Prefs) {
        self.last.tell(prefs.own_extensions, &prefs.extensions_on);
    }
}

/// Opens a folder of the mailbox in the file manager (`xdg-open`): only a whole path to a folder
/// that's there (an inbox the reader found), never anything a file says.
pub(super) fn open_folder(path: &Path) {
    // On a thread: the mailbox can be on a network drive that takes long to answer (or doesn't),
    // and the tray's loop waits for no folder.
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let Some(text) = path.to_str().filter(|_| path.is_absolute() && path.is_dir()) else { return };
        if let Some(opener) = xdg_open() {
            launch(opener, &[text]);
        }
    });
}

impl App {
    /// The mailbox as its reader found it. A folder found (not one set in the settings) is kept for
    /// the next start, as on Windows: no session may run there then.
    pub(super) fn on_mailbox(&mut self, snap: mailbox::Snapshot) {
        let found = snap.root.as_ref().map(|r| r.display().to_string());
        if found.is_some() && found != self.saved.mailbox_found && self.prefs.mailbox_dir.is_none() {
            self.saved.mailbox_found = found;
            self.save();
        }
        self.mail.searching = false;
        // One read just before it was switched off is left out.
        self.mail.last = if self.prefs.mailbox { snap } else { mailbox::Snapshot::default() };
    }

    pub(super) fn on_extensions(&mut self, snap: extensions::Snapshot) {
        self.own.last = if self.prefs.own_extensions { snap } else { extensions::Snapshot::default() };
        self.own.tell(&self.prefs);
    }

    /// The mailbox for the menu: while it's on and its folder is known.
    pub(super) fn mailbox_shown(&self) -> Option<&mailbox::Snapshot> {
        Some(&self.mail.last).filter(|m| self.prefs.mailbox && m.root.is_some())
    }

    /// Unread messages for the session working in `cwd`, while the mailbox is on.
    pub(super) fn mail_for(&self, cwd: &str) -> usize {
        self.mailbox_shown().map_or(0, |m| m.unread_in(cwd))
    }

    /// The user's own extensions that are switched on.
    pub(super) fn extensions_shown(&self) -> Vec<&Extension> {
        self.own.last.shown(self.prefs.own_extensions, &self.prefs.extensions_on).collect()
    }

    /// How the mailbox stands, for the settings window: its folder, and its inboxes with whether a
    /// session runs in the project folder of each one's name.
    pub(super) fn mailbox_state(&self) -> state::Mailbox {
        if !self.prefs.mailbox {
            return state::Mailbox::default();
        }
        let folder = mailbox::Folder::of(&self.mail.last, self.prefs.mailbox_dir.as_deref(), self.mail.searching);
        let folders = self.forge_folders();
        state::Mailbox {
            line: folder.status(),
            inboxes: mailbox::inbox_rows(&self.mail.last, folders.iter().map(String::as_str), now()),
        }
    }

    /// The extensions' folder and its files, for the settings window.
    pub(super) fn extensions_state(&self) -> state::Extensions {
        let snap = &self.own.last;
        let files = snap
            .files
            .iter()
            .map(|file| match &file.read {
                Ok(e) => state::ExtensionFile {
                    id: Some(e.id.clone()),
                    label: e.label.clone(),
                    detail: file.detail(),
                    options: e.options.clone(),
                },
                Err(_) => state::ExtensionFile {
                    id: None,
                    label: file.name.clone(),
                    detail: file.detail(),
                    options: Vec::new(),
                },
            })
            .collect();
        state::Extensions { line: snap.folder_status(), dir: extensions::dir().map(|d| d.display().to_string()), files }
    }
}
