//! What the app shows, made from its state: the view (label, tooltip, menu), the GNOME
//! extension's flyout, and how things stand for the settings window.

use super::{
    App, Flyout, HashMap, Provider, Row, Status, Usage, View, alerts, codex, copilot, flyout, forecast, forge, limits,
    now, os, sessions, state, status, t, timefmt, tracking, update, usage, view,
};
use trayward_core::tracking::codex::Hint;

impl App {
    /// What the tray shows now.
    pub(super) fn view(&self) -> View {
        let at = os::now_ms();
        // As on Windows: needs you, working, done (also one seen, for a while), idle; the newest
        // first in each. Opening the menu doesn't move what just finished among the idle ones.
        let mut placed: Vec<((u8, i64), Row)> = self
            .shown()
            .map(|s| {
                let row = Row {
                    id: s.id.clone(),
                    name: s.display_name(),
                    status: s.shown_status(at),
                    about: s.description().map(str::to_string),
                    can_open: self.can_open(s),
                    change: self.branch_line(&s.cwd, &s.display_name()),
                    live: true,
                    mail: self.mail_for(&s.cwd),
                    since: Some(s.shown_since(at) / 1000),
                };
                (s.list_place(at), row)
            })
            .collect();
        placed.extend(self.other_sessions().map(|(s, provider)| {
            let row = Row {
                id: s.id.clone(),
                name: format!("{} · {}", provider.name(), s.project()),
                status: s.status,
                about: Some(s.title.clone()).filter(|t| !t.is_empty()),
                can_open: false,
                change: self.branch_line(&s.cwd, &s.title),
                live: provider.has_live_view(),
                mail: self.mail_for(&s.cwd),
                since: Some(s.since),
            };
            (s.list_place(), row)
        }));
        let rows = sessions::in_list_order(placed);
        let mine: Vec<view::Change> =
            if self.prefs.forge { self.forges.last.mine.iter().map(view::Change::of).collect() } else { Vec::new() };
        let others = self.other_limits();
        let extensions = self.extensions_shown();
        let (usage, simulated) = self.shown_usage(Provider::Claude);
        let top = self.top_bar();
        let mut view = view::build(&view::State {
            usage: self.saved.usage.is_some().then_some(&usage),
            problem: self.problem.as_ref().map(ToString::to_string),
            rows: &rows,
            now: now(),
            notifications: self.prefs.notifications,
            autostart: self.autostart,
            hooks: self.tracking.filter(|_| self.prefs.claude).map(|s| s == tracking::State::On),
            windows: self.windows.is_some(),
            others: &others,
            pairing: self.web.as_ref().is_some_and(crate::web::Web::listening),
            gpg: if self.prefs.gpg_timer { self.gpg.view(now()) } else { None },
            mine: &mine,
            monitor: self.monitor.map(|s| (self.prefs.monitor, s)),
            mailbox: self.mailbox_shown(),
            extensions: &extensions,
            update: self.shown_update().map(|u| (u, self.new_update().is_none())),
            snoozed_until: self.snoozed(),
            simulated,
            top: &top,
            off: !limits::AGENTS.iter().any(|who| self.prefs.reads(*who)),
        });
        view.flyout = self.flyout(at);
        view
    }

    /// What the flyout of Trayward's GNOME Shell extension shows at `at` (unix ms): the menu's
    /// limits, sessions and lists, as Windows' flyout shows them.
    pub(super) fn flyout(&self, at: i64) -> Flyout {
        let status = self.web_status();
        let live = self.windows.is_some();
        // The same sessions in the same order, each with what only the flyout shows.
        let mut found: HashMap<&str, &sessions::Session> = self.shown().map(|s| (s.id.as_str(), s)).collect();
        let others: HashMap<&str, &trayward_core::codex::Session> =
            self.other_sessions().map(|(s, _)| (s.id.as_str(), s)).collect();
        let rows: Vec<flyout::Session> = status
            .sessions
            .into_iter()
            .map(|row| {
                let own = found.remove(row.id.as_str());
                let other = others.get(row.id.as_str());
                let folder = own.map(|s| s.cwd.as_str()).or_else(|| other.map(|s| s.cwd.as_str()));
                let folder = folder.unwrap_or_default();
                let branch = self.forges.last.sessions.get(folder).filter(|_| self.prefs.forge);
                flyout::Session {
                    seen: own.is_some_and(|s| s.status == Status::Idle && row.state == Status::Done),
                    cache_left: own
                        .and_then(|s| s.stats.cache_expires_at)
                        .map(|e| e - at / 1000)
                        .or_else(|| other.and_then(|s| s.cache_left(at / 1000))),
                    context: own.and_then(|s| {
                        trayward_core::transcripts::context_fill(s.stats.model.as_deref()?, s.stats.context_tokens)
                    }),
                    vscode: own.is_some_and(sessions::Session::in_vscode),
                    archived: own.is_some_and(|s| s.archived),
                    change: branch.and_then(|b| flyout::Pill::of(b, &row.title)),
                    can_open: own.is_some_and(|s| self.can_open(s)),
                    live: live && (own.is_some() || row.provider.has_live_view()),
                    mail: self.mail_for(folder),
                    row,
                }
            })
            .collect();
        let extensions = self.extensions_shown();
        let monitor = self.monitor.map(|s| trayward_core::sysmon::rows(self.prefs.monitor.values(), &s));
        flyout::build(&flyout::State {
            now: at / 1000,
            updated_at: status.updated_at,
            busy: self.fetching,
            error: status.error,
            limits: &status.limits,
            weeks: limits::AGENTS.iter().filter_map(|&w| Some((w, self.week_plan(w, at / 1000)?))).collect(),
            sessions: &rows,
            mine: if self.prefs.forge { &self.forges.last.mine } else { &[] },
            mailbox: self.mailbox_shown(),
            extensions: &extensions,
            monitor: monitor.unwrap_or_default(),
            gpg: if self.prefs.gpg_timer { self.gpg.view(at / 1000) } else { None },
            snoozed_until: self.snoozed(),
            codex_hint: Hint::of(&self.codex, self.prefs.codex_hint).filter(|_| self.prefs.codex),
            update: self.new_update(),
            windows: live,
        })
    }

    /// `who`'s limits as last read, while it's switched on: Claude's as Anthropic said, Codex's as it
    /// reported them.
    pub(super) fn limits_read(&self, who: Provider) -> Option<Usage> {
        match who {
            Provider::Claude => self.saved.usage,
            Provider::Codex => self.codex.limits.map(|l| l.usage()),
            Provider::Copilot => None,
        }
        .filter(|_| self.prefs.reads(who))
    }

    /// The readings kept of `who`'s weekly limit.
    pub(super) fn readings(&self, who: Provider) -> &[forecast::Sample] {
        match who {
            Provider::Claude => &self.saved.history,
            Provider::Codex => &self.saved.codex_limits.history,
            Provider::Copilot => &[],
        }
    }

    /// `who`'s usage as it's shown: Fable's limit as set, a simulated 5-hour limit where that's
    /// switched on. Also says whether it's simulated.
    pub(super) fn shown_usage(&self, who: Provider) -> (Usage, bool) {
        let simulate = self.prefs.limits(who).simulate_five_hour;
        forecast::shown_usage(self.limits_read(who), self.readings(who), self.prefs.fable, simulate, now())
    }

    /// `who`'s weekly limit split into its days as its settings say, when its reset is known.
    pub(super) fn week_plan(&self, who: Provider, now: i64) -> Option<forecast::Plan> {
        let weekly = self.limits_read(who)?.weekly;
        limits::week_plan(self.readings(who), weekly, &self.prefs.limits(who), now, &timefmt::utc_offset)
    }

    /// Whose limits the icon and the label next to it show, the icon's first: as the settings say,
    /// or the first agent's that has any.
    pub(super) fn top_bar(&self) -> Vec<view::Top> {
        let mut there: Vec<Provider> = limits::AGENTS.to_vec();
        there.retain(|who| self.limits_read(*who).is_some());
        let mut shown = there.clone();
        shown.retain(|who| self.prefs.top_bar.wants(*who));
        if shown.is_empty() {
            there.truncate(1);
            shown = there;
        }
        let top = |who: Provider| {
            let (usage, _) = self.shown_usage(who);
            let countdowns = alerts::countdowns([usage.five_hour, usage.weekly], self.prefs.countdown_at, now());
            view::Top { name: who.short_name(), usage, countdowns }
        };
        shown.into_iter().map(top).collect()
    }

    /// Whether a click on a session switches to it.
    pub(super) fn can_open(&self, s: &sessions::Session) -> bool {
        self.opens_in_vscode(s) || (self.way().is_some() && s.claude_pid.is_some())
    }

    /// What a session's branch has, for its line in the menu (`title`: the session's own, which
    /// the request's title doesn't repeat), as on Windows ([`forge::branch_line`]).
    pub(super) fn branch_line(&self, folder: &str, title: &str) -> Option<String> {
        if !self.prefs.forge {
            return None;
        }
        forge::branch_line(self.forges.last.sessions.get(folder)?, title)
    }

    /// How what the settings window and the live view show stands (`App1.State`): the GPG key
    /// timer's setup, how `glab` and `gh` stand with their hosts, as status lines, and the live
    /// view's dialog.
    pub(super) fn window_state(&self) -> state::State {
        let tools = &self.forges.last.tools;
        let programs = [(forge::Forge::GitLab, &tools.glab), (forge::Forge::GitHub, &tools.gh)]
            .into_iter()
            .map(|(f, tool)| state::Tool { name: forge::program(f).to_string(), line: status::tool_status(f, tool) })
            .collect();
        // The page scrolls: every host, so each can get a token.
        let hosts = status::host_rows(tools, usize::MAX)
            .into_iter()
            .map(|(f, host)| {
                let line = status::host_status(f, &host, tools, now());
                state::Host { forge: f, name: host.name, token: host.token, line }
            })
            .collect();
        let waits = |id: &str| self.saved.sessions.get(id).is_some_and(|s| s.status == Status::NeedsInput);
        state::State {
            dialogs: self.live.dialogs(waits),
            gpg: status::gpg_status(self.prefs.gpg_timer, self.gpg_check),
            forge: state::Forges { line: status::forge_status(self.prefs.forge, tools), tools: programs, hosts },
            mailbox: self.mailbox_state(),
            extensions: self.extensions_state(),
            idle: self.idle.known(),
            keyring_locked: self.keyring_locked,
            update: update::status(
                self.update_checking,
                self.shown_update(),
                self.update_error.as_deref(),
                self.saved.update_checked,
            ),
            menu: state::Menu {
                notifications: Some(self.prefs.notifications),
                autostart: Some(self.autostart),
                hooks: self.tracking.map(|s| s == tracking::State::On),
            },
        }
    }

    /// The folders the sessions shown are in, for the reader of merge and pull requests.
    pub(super) fn forge_folders(&self) -> Vec<String> {
        let claude = self.shown().map(|s| s.cwd.clone());
        claude.chain(self.other_sessions().map(|(s, _)| s.cwd.clone())).collect()
    }

    /// Codex's and Copilot's sessions while they're shown, with whose they are.
    pub(super) fn other_sessions(&self) -> impl Iterator<Item = (&codex::Session, Provider)> {
        let codex = self.codex.sessions.iter().filter(|_| self.prefs.codex).map(|s| (s, Provider::Codex));
        codex.chain(self.copilot.iter().filter(|_| self.prefs.copilot).map(|s| (s, Provider::Copilot)))
    }

    /// Claude Code's sessions the menu shows (archived ones in VS Code left out if so set).
    pub(super) fn shown(&self) -> impl Iterator<Item = &sessions::Session> {
        let sessions = &self.saved.sessions;
        sessions.iter().filter(|s| self.prefs.claude && sessions.shows(s, self.prefs.hide_archived))
    }

    /// Codex's limits while they're shown, and whether the 5-hour one is simulated.
    pub(super) fn codex_limits(&self) -> Option<(codex::Limits, bool)> {
        let l = self.codex.limits.filter(|_| self.prefs.codex)?;
        let (u, simulated) = self.shown_usage(Provider::Codex);
        Some((codex::Limits { five_hour: u.five_hour, ..l }, simulated))
    }

    /// Copilot's monthly limit while it's shown.
    pub(super) fn copilot_shown(&self) -> Option<&copilot::Quota> {
        self.copilot_quota.as_ref().filter(|_| self.prefs.copilot && self.prefs.copilot_limit)
    }

    /// The other agents' limits as the menu lists them.
    pub(super) fn other_limits(&self) -> Vec<(String, usage::Limit)> {
        let mut out = Vec::new();
        if let Some((l, simulated)) = self.codex_limits() {
            let five = if simulated { t("Codex 5-hour (simulated)") } else { t("Codex 5-hour") };
            out.extend(l.five_hour.map(|f| (five.to_string(), f)));
            out.extend(l.weekly.map(|w| (t("Codex weekly").to_string(), w)));
        }
        out.extend(self.copilot_shown().map(|q| (t("Copilot monthly").to_string(), q.limit)));
        out
    }
}
