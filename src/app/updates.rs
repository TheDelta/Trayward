//! Updating itself, on the app's side: when a new version is downloaded, and when it takes over.
//! How is `updater.rs`; what it checks is the core's `self_update`.

use super::{App, Event, POSTED_DOWNLOADED, STARTUP_QUIET, VERSION, dispatch};
use crate::sessions::Status;
use crate::win::{self, SendHwnd, post_boxed};
use crate::{bubble, settings_window, update, updater};
use std::time::{Duration, Instant};

/// A version whose download failed is tried again by itself after this long.
const AGAIN: Duration = Duration::from_secs(24 * 3600);

impl App {
    /// "Update": downloads the newer release (unless it's here already) and restarts as it.
    pub(super) fn update_now(&mut self) {
        if crate::demo::active() {
            self.updater.error = Some(crate::i18n::t("The demo doesn't update").into());
            self.refresh_views();
            return;
        }
        let Some(version) = self.shown_update().map(|u| u.version.clone()) else { return };
        if updater::offered() {
            self.get_update(version, true);
        }
    }

    /// Once a second: with "Install" chosen, a new release is downloaded and takes over when no
    /// window of Trayward is open.
    pub(super) fn update_by_itself(&mut self) {
        self.tidy_update();
        if !self.prefs.update_install || self.started.elapsed() < STARTUP_QUIET || !updater::offered() {
            return;
        }
        let Some(version) = self.new_update().map(|u| u.version.clone()) else { return };
        let tried = self.updater.tried.as_ref().is_some_and(|(v, at)| *v == version && at.elapsed() < AGAIN);
        let here = self.updater.ready.as_ref().is_some_and(|r| r.version == version);
        let failed = self.update_failed.as_ref() == Some(&version);
        if crate::demo::active() || failed || (tried && !here) {
            return;
        }
        self.updater.tried = Some((version.clone(), Instant::now()));
        self.get_update(version, false);
    }

    fn get_update(&mut self, version: String, asked: bool) {
        if let Some(busy) = &mut self.updater.busy {
            *busy |= asked;
            return;
        }
        if self.updater.ready.as_ref().is_some_and(|r| r.version == version) {
            if asked || self.unused() {
                self.become_new();
            }
            return;
        }
        self.updater.ready = None;
        self.updater.error = None;
        self.updater.busy = Some(asked);
        self.refresh_views();
        let ctl = SendHwnd::new(self.ctl);
        std::thread::spawn(move || {
            win::background_thread();
            post_boxed(ctl, POSTED_DOWNLOADED, updater::fetch(&version));
        });
    }

    /// The new version is here, or why not.
    pub(super) fn on_downloaded(&mut self, r: Result<updater::Ready, String>) {
        crate::log::outcome("updating", &r);
        let asked = self.updater.busy.take().unwrap_or(false);
        match r {
            Ok(ready) => {
                self.updater.ready = Some(ready);
                if asked || self.unused() {
                    self.become_new();
                }
            }
            Err(e) => self.updater.error = Some(e),
        }
        self.refresh_views();
    }

    /// Whether a restart would go unnoticed: no window of Trayward is open, and nothing is being
    /// typed into a session for a phone.
    fn unused(&self) -> bool {
        !(self.flyout.visible()
            || self.settings.visible()
            || self.stats.visible()
            || self.live.visible()
            || self.pair.visible()
            || self.bubble.visible()
            || self.jobs.any())
    }

    /// Puts the new exe in place and ends; the helper starts it.
    fn become_new(&mut self) {
        let Some(ready) = self.updater.ready.take() else { return };
        let r = ready.swap().and_then(|()| ready.hand_over());
        crate::log::outcome("updating", &r);
        match r {
            Ok(()) => dispatch(Event::Exit),
            Err(e) => self.updater.error = Some(e),
        }
    }

    /// A while after the start: what an update left behind goes, and a bubble says it worked.
    fn tidy_update(&mut self) {
        if self.updater.tidied || self.started.elapsed() < STARTUP_QUIET.max(Duration::from_secs(60)) {
            return;
        }
        self.updater.tidied = true;
        if crate::demo::active() || self.updater.ready.is_some() || self.updater.busy.is_some() || !updater::tidy() {
            return;
        }
        if self.prefs.bubbles && !self.quiet() && !self.bubble.visible() && !self.flyout.visible() {
            self.show_bubble(bubble::Model {
                dark: self.dark,
                session_id: format!("url:{}/releases/tag/v{VERSION}", update::REPO_URL),
                status: Status::Done,
                urgent: false,
                headline: crate::i18n::f("Trayward is now {0}", &[&VERSION]),
                detail: crate::i18n::t("Click for what's new").into(),
                badge: None,
            });
        }
    }

    /// What Settings → About says about updates: an installation under way or failed first.
    pub(super) fn update_status(&self) -> settings_window::Status {
        use settings_window::{Status, Tone};
        if self.updater.busy.is_some() {
            return Status::new(Tone::Busy, crate::i18n::t("Downloading the new version…"));
        }
        if let Some(e) = &self.updater.error {
            return Status::new(Tone::Warn, crate::i18n::f("Couldn't update: {0}", &[e]));
        }
        update::status(self.update_checking, self.shown_update(), self.update_error.as_deref(), self.update_checked)
    }
}
