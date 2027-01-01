# AGENTS.md: Trayward

Guidance for AI coding agents and contributors: how Trayward works, the decisions
behind it, and how to change it safely.

## What Trayward is

A small native taskbar app (Rust) that shows AI coding agents' usage limits and
sessions: a widget next to the clock, a flyout with limits and sessions, notification
bubbles and sounds, a statistics window and a settings window. It was made first for
Claude Code on Windows 11 (Win32, Direct2D), and those stay the most complete. It's
built to take more: Codex CLI and GitHub Copilot's agent are further providers, more
can follow, and so can other operating systems (see "Providers and platforms" below). The name: it sits in the taskbar, next to the tray, and keeps watch.
"Claude" stays out of the name (Anthropic's trademark). Trayward is not affiliated
with Anthropic or anyone else whose products it works with (OpenAI, GitHub, Microsoft,
GitLab); the README and the About page say so, and whose trademarks the names are.

## Hard constraints

- **One native exe.** On Windows 11, the main platform: the `windows` crate,
  its companions `windows-core` and `windows-numerics`, serde and serde_json, `schannel` (TLS for MQTT and the web companion) and `pulldown-cmark` (Markdown in the live view) and `qrcodegen` (the web companion's pairing QR code); no runtime, no installer, no other process running alongside (the exe starts itself for a
  moment where a second process is the only safe way: the hook mode, looking at a terminal,
  `terminal.rs`, and swapping itself for an update, `updater.rs`).
  Asked to, it ends and starts the copy of Trayward that starts with Windows in its place (the Run
  entry's file, if it's named `trayward….exe`: `settings::installed_copy`, `app/procs.rs`). The one other program it
  starts and keeps running is its own add-on `trayward-ci`, once the user switches that on
  (`ci_addon.rs`): only the file of that name next to the exe, only as its own version's release signed
  it, and it ends with Trayward. On Linux the core uses the system's own TLS the same way: `openssl` (the
  system's OpenSSL), and `libc` for the calls `std` doesn't have (`core/src/os/linux/`); the
  core takes `dbus` (the system's libdbus) for the Secret Service, and the Linux app (`linux/`) for
  its tray icon, its menu and notifications; its windows are a second program, `trayward-gtk`, with
  `gtk4`, `libadwaita` (the system's GTK 4 and libadwaita) and `qrcodegen` (pairing a phone), so the
  tray runs where GTK isn't installed. A new
  crate needs a good reason and an MIT or Apache-2.0 license. The one exception that isn't
  Rust: the GNOME Shell extension (`gnome-shell/`, JavaScript), because the GNOME Shell takes
  nothing else in its top bar and lets no other program bring a window to the front on Wayland.
  It stays small and only shows: it draws the app's status (`Panel1` in `linux/src/tray.rs`),
  hands clicks back, and raises the window the app names; its logic is in `status.js`, tested
  with Node. It loads nothing from elsewhere, and lists the Shell versions it runs on.
- **Read-only towards the agents.** Their files and logins (such as Claude Code's
  `~/.claude/.credentials.json`) are read, never written, logged or shown. The only write to Claude Code's files is
  Trayward's own hook entries in `~/.claude/settings.json`, added and removed exactly
  (`core/src/tracking.rs`), keeping the file's key order (serde_json `preserve_order`); the only one to
  Codex's is the same in `~/.codex/hooks.json` (`tracking/codex.rs`). Codex runs a hook only once its
  user trusted it: never write that trust (its `config.toml`).
- **The network connections** are `api.anthropic.com` (usage and profile; only when
  Claude Code is switched on and used on the PC, `~/.claude` exists) and, once a
  day, `api.github.com` for the newest release (the update check, `update.rs`; it can
  be switched off and only tells). No telemetry, nothing else. The
  exceptions the user switches on:
  updating itself (Windows, `self_update.rs`, `src/updater.rs`: "Update" or "Install", off by
  default), which downloads the release from GitHub and installs it only with a signature by a key
  built in, for exactly that version and exe;
  merge and pull requests and Copilot's monthly limit, which run `glab` and `gh` (they
  talk to GitLab and GitHub: merge and pull requests with the token the user pasted for
  Trayward or else the tool's own login, Copilot's limit always with gh's own login),
  Codex's current limits, which run `codex app-server` (it asks OpenAI with its own login, which
  Trayward never reads; `codex_ask.rs`), and
  away mode, which posts a
  session's name and state (and, if switched on, its last reply) to the push service the user set up (`push.rs`), and MQTT,
  which publishes limits, session names and states to the user's broker (`mqtt.rs`), and
  the web companion (`core/src/web/`, experimental), the one server Trayward runs: a
  read-only page with limits, sessions and the live view for the user's own phone on the
  local network. It listens only on the addresses the app gives it (the PC's private
  ones, never all of them), on a port no other program can bind while it runs, speaks
  HTTPS only (a server certificate signed by a local CA Trayward makes itself, which the
  phone installs; their keys never leave the PC), and answers only devices paired with a
  one-time code from a QR code (each with a key of its own, revocable on its own, removed
  after 90 days unseen); nothing on the page changes anything on the PC, but for one thing the
  user switches on (off by default, `web/send.rs`): a phone they allow, after a PIN, may type a
  line of text into a session that runs in a terminal and waits for a prompt, stop the turn such a
  session works on (Esc, only while the terminal shows a turn running), and, with a switch of its
  own, answer the dialog such a session shows while it waits for the user (one-time options only,
  `web/screen.rs`); every text and answer shows on the PC.
- **The UI thread never blocks.** Window procedures turn messages into `Event`s that
  `App::handle` processes one at a time (`app/mod.rs`). Network, transcripts, disk sizes,
  WSL, VS Code's state and UI Automation run on background threads and post results
  back (`win::post_boxed`; the core's readers take a callback, `win::poster`).
- **Claude Code's files are internal and change between versions.** Parse
  defensively: skip what isn't understood, never fail or panic on it, and add a test
  with a small sample line for every format.
- **No personal data in the repository**: no tokens, project names, paths, window
  titles or screenshots of real sessions. Screenshots come from `--demo` only (the web companion's
  page from `npm run web-preview`, whose data is made up too).
- **Tokens the user gives Trayward** (for `glab` and `gh`) live only in the system's secret store
  (`os::secret`: Windows Credential Manager; on Linux the Secret Service, GNOME Keyring or
  KWallet), go to the tool only as an environment variable of its process (never
  as an argument), and are never written elsewhere, logged or shown; errors pass through
  `forge::redact`. Trayward never reads another program's stored logins.

## Providers and platforms

Trayward started with Claude Code on Windows; neither is meant to be the only one.

- **A provider** (an AI coding agent) is its own module that reads the agent's own
  files or API (`codex.rs`, `copilot.rs`; Claude Code's is spread over `usage.rs`,
  `registry.rs`, `transcripts.rs`, `hook.rs`) and maps them to the shared types: limits
  (`usage::Limit`), sessions and their states (`sessions::Status`). It gets a setting
  (on by default when the agent is found on the PC; each can be switched off, Claude Code too), its rows in the flyout and the
  tooltip, and MQTT keys that start with its name. Its parsing follows the rules for
  Claude Code's files below: defensive, with a sample line in a test.
- **A platform** (an operating system): Windows is the main one; Linux is experimental
  (`linux/`, docs/linux.md: a tray icon, its windows in GTK, most features). The logic lives in
  the core crate (`core/`): providers, parsing, sessions, forecasts, alerts,
  statistics, MQTT, push, the update check. It calls no system API itself: what it
  needs from the system (processes, running programs, local time, the display
  language, HTTPS, TLS) goes through `core/src/os/`, with Windows in `os/windows/`, Linux in
  `os/linux/` (the Linux app's: docs/linux.md) and fallbacks in `os/other.rs` (the few parts
  Linux takes from there, and every part on any other system), so the core builds and its tests run there too (CI's "Core on Linux"
  tests Linux and checks the fallbacks alone for FreeBSD). The Windows app (`src/`) has the rest: windows and
  drawing (`win.rs`, `gfx.rs`, the windows' procedures in `app/procs.rs`), the taskbar
  (`taskbars.rs`, `uia.rs`, `widget.rs`'s placing), settings in the registry
  (`settings.rs`), DPAPI, switching to VS Code and terminals. New logic goes into the core; another
  system gets its own `os/` module and its own app (Linux's: `linux/`, which only shows what the
  core works out). Wording in the docs and the UI
  says "the taskbar", "your PC", not "Windows" where it isn't Windows-specific.

## Layout

Three crates in one Cargo workspace: the Windows app (the root package, `src/`), the
core (`core/`, the crate `trayward-core`), the logic without the UI, and the Linux app
(`linux/`, the crate `trayward-linux`, experimental; not a default member). The app uses the
core's modules under their own names (`crate::sessions`, `crate::usage`: see `main.rs`).

```text
src/                 the Windows app
  main.rs            entry: the app, the hook mode (trayward-hook), the terminal helper (trayward-terminal), --demo
  app/mod.rs         App state, events and their handling, timers, saving the state
  app/procs.rs       start-up, the message loop, the window procedures
  app/actions.rs     what the settings and statistics windows' actions do; message boxes, links, Claude Code hooks
  app/notify.rs      notifications: bubbles, sounds, limit warnings, the week summary, away mode, MQTT
  app/updates.rs     updating itself: when a new version is downloaded, and when it takes over
  app/views.rs       the models the windows draw: widget, tooltip, flyout, statistics, settings
  app/web.rs         the web companion's thread, its reports, the pairing window's code; its page's
                     status (throttled) and the live views phones follow
  widget.rs          the widget, one per taskbar, and where it sits
  taskbars.rs        the taskbars, their displays, which ones show the widget
  uia.rs             UI Automation: where buttons end, where other taskbars' clocks start
  flyout.rs          limits and sessions
  tip.rs             the widget's tooltip
  plan.rs            how each plan's name looks (Max, Ultra)
  bubble.rs, sound.rs  notifications (the built-in sounds are the core's, chimes.rs)
  stats_window/      the statistics window:
    mod.rs           the window: navigation, pages, scrolling, Back, CSV
    ui.rs            what its pages are drawn with: cards, tiles, charts, rows; numbers and times as text
    overview.rs      the overview of a period or a project
    session.rs       one session's page: charts, agents, setup, the command that resumes it
    lists.rs         the lists of tool calls, files, sessions and projects; the storage page
    combine.rs       combining a project with others, and unlinking them
    weeks.rs         the weeks, Monday to Sunday or from reset to reset
  live_window.rs     the live view (an extension): one session's prompts, replies, tool calls, what it waits for
  rich_view.rs       draws Markdown as the core reads it (rich.rs): styled text, lists, code, quotes, tables
  sysmon.rs          the optional system monitor's readings on Windows: CPU, memory, GPU, network, disk (off by default)
  settings.rs        preferences in HKCU\Software\Trayward, "Start with Windows"
  settings_window/   the settings window:
    mod.rs           the window, what it shows (Model) and what a click does (Action), its scrolling
    layout.rs        its cards and controls (Layout): switches, choices, buttons, lists, text fields
    pages.rs         the sidebar and each page's cards
    forms.rs         the settings edited in fields (broker, push service, budgets), the inbox list
    status.rs        the cards' status lines and their tones (Status, Tone)
    web.rs           the web companion's page: address and port, pairing, devices, certificate
    welcome.rs       the Welcome page on the first start (no sidebar): what Trayward does, the
                     agents found, the first settings (the same cards as on their own pages)
  edit.rs            its text fields: Windows' own edit controls over the drawn boxes
  help.rs            the settings' "?": short help on hover, docs/settings.md on click
  i18n.rs, i18n/de.rs  the app's translations: all its German in de.rs, on top of the core's
  ci_addon.rs        runs the add-on trayward-ci (off by default): only the signed file next to the exe, ended with Trayward
  updater.rs         updating itself: the exe swapped, and the helper that starts the new one or puts
                     the old one back
  vscode_switch.rs   switching to a session's VS Code window (which window, and its name: the core's)
  web_companion.rs   the web companion on the app's side: what the settings and the pairing window
                     show, the demo's made-up companion
  web_page.rs        the web companion's page on the app's side: its status made from the flyout's limits
                     and rows, what it says of Windows' terminals (its files and texts: the core's web/site.rs)
  pair_window.rs, qr.rs  the pairing window (a QR code, the fingerprints), QR codes as rectangles
  terminal.rs        switching to a session in a terminal (console window, Windows Terminal tab), and the
                     helper process that attaches to its console to read it and press keys there (the core's
                     checks, `trayward_core::terminal`); WSL as a shell for tmux; the Windows console of a WSL
                     session's terminal (found by a title marker)
  logo.rs            the GitLab and GitHub logos as vector paths (a small SVG path reader)
  gfx.rs, theme.rs   Direct2D / DirectWrite drawing, light and dark colours
  frame.rs           what the drawn windows share: their scale, the dark title bar, round corners, where
                     a window opens, WM_PAINT, the keyboard focus's ring
  hits.rs            clickable areas of the flyout, settings and statistics windows, and the keyboard's focus
  a11y.rs            screen readers: the drawn windows' UI Automation provider, their areas as its children
  win.rs, menu.rs    Win32 helpers (window messages, clipboard, the hook's delivery), the menu
core/src/            the core (trayward-core): no UI, nothing Windows-only outside os/
  lib.rs             what's in it
  os/                what it asks of the system: mod.rs (the clock, running and finding programs,
                     the user's folders), sqlite.rs (a value from a database, with the system's SQLite),
                     proc_stat.rs (Linux's /proc/<pid>/stat, read on Linux and for WSL's sessions),
                     paths.rs (how a system compares paths: case, separators),
                     tls_server.rs (a TLS connection as the server: its limits and end, for both systems),
                     windows/ (processes and their windows' titles, local time, language, folder
                     changes, HTTPS over WinHTTP,
                     TLS over SChannel as client and server, secrets in Credential Manager,
                     certificates, keys and signatures over CNG, an exclusive listening port,
                     randomness and SHA-256),
                     linux/ (processes from /proc, local time, language, folder changes over
                     inotify, HTTPS and TLS as client and server over OpenSSL, through the proxy the
                     environment names (proxy.rs), certificates and ECDSA keys kept in Trayward's
                     data folder (0600), secrets in the Secret Service over D-Bus (never unlocked
                     by a read), the PC's addresses on its real interfaces; the rest from other.rs),
                     other.rs (fallbacks elsewhere, so the core builds there; checked for FreeBSD)
  i18n.rs, i18n/de.rs  English and German: the language; all the core's German in de.rs
  docs.rs            where the repository's docs and their headings are on GitHub (the settings' help)
  stats.rs           statistics from transcripts (cached per file), prices, disk usage
  projects.rs        which folders the statistics count as one project: what the user combined (projects.json)
  setup.rs           what a session loads (skills, MCP, instructions, memory) and its starting context
  keep.rs            kept statistics: sessions' numbers after their transcripts are deleted, and where
                     reading a transcript goes on the next time
  sessions.rs        session states; how session lists and hook events change them
  registry.rs        Claude Code's session lists, on Windows and in WSL
  resume.rs          the command that continues a session in its folder, quoted for its shell
  collector.rs       background reading: session lists, transcripts, window names, archived sessions, the
                     GPG key's cache; the app asks for a pass and gets a Snapshot
  vscode.rs, vscode_state.rs  VS Code windows (which one holds a session, its name), archived sessions
  transcripts.rs     incremental transcript reading (title, model, tokens, agents, watchers)
  jsonl.rs           append-only JSON-lines files, read as they grow (transcripts, Copilot's events)
  live.rs            the live view's feed of one transcript, and the thread that reads it while it's open;
                     live/codex.rs: the same feed from a Codex session's file
  log.rs             the log file (trayward.log): levels, each run's start and end, panics, nothing private in it
  rich.rs            Markdown for the live view: pulldown-cmark's events into blocks and styled spans; images
                     as alt text, HTML as text, links shown and never opened
  usage.rs           the login and the usage endpoint
  flyout_text.rs     what both apps' flyouts say: the week's forecast, a day of it, how many sessions stand how
  provider.rs        the agents (Claude Code, Codex, Copilot): whose a session is, its name, where its file is
  forecast.rs        weekly budget per day, pace, simulated 5-hour limit
  refresh.rs         when to ask for the usage (back-off, Retry-After, the plan's checks, the rest after
                     a refresh by hand), for both apps
  hook.rs, tracking.rs  the hook mode (the app delivers its message) and installing the hooks;
                     tracking/codex.rs: Codex's, in its own file, and whether its user trusted them
  codex.rs           Codex CLI: limits and sessions from ~/.codex/sessions (second provider)
  codex_ask.rs       Codex's current limits, asked through `codex app-server` (off by default)
  codex_stats.rs     Codex's sessions in the statistics: its files, whose helpers wrote which, what a line counts
  codex_heard.rs     what Codex's hooks told, for the thread that reads its files (off by default)
  copilot.rs         Copilot's agent: sessions from ~/.copilot/session-state, the monthly limit via gh
  mailbox.rs         the session mailbox (opt-in, off by default): unread and handled messages
  addon.rs           the add-on trayward-ci as the app runs it: when it's started and again, its status line
  extensions.rs      the user's own extensions (off by default): JSON files read, never run (docs/extensions.md);
                     extensions/options.rs: the options they offer, and the file with the user's picks
  forge.rs           merge/pull requests and pipelines via glab and gh (off by default)
  push.rs            away mode: pushes to ntfy, Gotify, Discord, Slack or a JSON address (off by default)
  away.rs            away mode's rules: who counts as away, what goes to the phone, waiting for a reply
  markdown.rs        Gotify's pushes as Markdown that loads nothing: images as links, HTML as text, code kept whole
  update.rs          the update check: GitHub's latest release, once a day
  self_update.rs     updating itself: a release's signature, version and sum, checked before it's
                     installed; which copies of Trayward may (not a package manager's)
  mqtt.rs            MQTT 3.1.1 client, Home Assistant discovery (off by default)
  welcome.rs         the Welcome page as both apps have it: when it shows, the agents found
  web/               the web companion's server (off by default): mod.rs (what it is), activity.rs (what
                     phones did and tried, for the settings' log: kept short and for 30 days), cert.rs (its
                     local CA and server certificate, as DER), http.rs (strict HTTP/1.1), checks.rs (Host, Origin, Sec-Fetch-Site),
                     pairing.rs (codes, device keys, lockouts), send.rs (sending text from a phone: the
                     PIN, each device's right, the text's rules), screen.rs (Claude Code's input line
                     and dialogs as a terminal shows them: typed only when empty, answered only as shown), router.rs (routes; the app's `Site`),
                     rows.rs (the page's limits and sessions from what the app read, by the list's rules),
                     ranges.rs (the local networks' address ranges, the only ones it listens on and answers),
                     events.rs (server-sent events), server.rs (listening, threads, limits, stop),
                     companion.rs (where and when it runs: private networks only, its lifecycle on a
                     thread of its own, the paired devices the app keeps), data.rs (the status and
                     live views as JSON), page.rs (the page as served: a shared snapshot, publishing,
                     transcripts read only while a phone follows them), site.rs (the page's files,
                     built in, and its texts in the app's language)
  terminal/          keys in a session's terminal for a phone or the live view, for both apps: mod.rs (the
                     checks before and after each key, over any terminal, `Term`, and the PC's idle time, `Pc`),
                     pane.rs (a pane a program reads and types into from outside: one script for all, through
                     a `Shell`: WSL from Windows, `sh` on Linux), tmux.rs (a tmux pane, finding a process's
                     terminal), gnu_screen.rs, kitty.rs, wezterm.rs (Linux: their panes, how each reads and
                     types), reach.rs (Linux: which of those a process's environment names, confirmed by
                     that terminal as the session's own; reach_real.rs: its tests in the real
                     terminals), jobs.rs (whether a phone's job is done, before any key,
                     and what the phone and the PC hear), live.rs (the live view's dialog: what it offers,
                     when it's read again, what a pick presses)
  limits.rs          an agent's own limit settings (Claude's, Codex's: daily budget, warnings) and what's kept of
                     its weekly limit: readings, weeks that are over
  alerts.rs          when limit warnings, "free again" and the countdown come (tested)
  status.rs          the settings' status lines both apps show: GnuPG, glab and gh, a host's login
  lists.rs           how the statistics' lists are searched and sorted (the weeks too), what Claude Code's folders
                     are for, what a limit's week says of itself and its days
  stats_text.rs      what both apps' statistics say: the change against the period before, what a session loads
                     and its starting context's parts, its tokens and subagents, which tool calls a list shows
  week_chart.rs      the weekly limit drawn over its week, for both apps: its readings, the weeks before, its words
  export.rs          the statistics' lists as CSV, the same in both apps: the file's name, text kept from
                     running as a formula
  sysmon.rs          the system monitor's shared part: its sample, the loop that samples what's on, its words
  snooze.rs          notifications held back for a while: the menus' choices, until when
  chimes.rs          the built-in sounds, synthesised (no audio files), as WAV
  sounds.rs          which notifications play a sound, one for several of a moment
  percent.rs         percent-encoded addresses (%20) undone
  gpg.rs             the GPG signing key's cache, and the timer that estimates how long it stays unlocked
  store.rs           saved state in %LOCALAPPDATA%\Trayward\state.json
  demo.rs            demo mode: made-up sessions, transcripts, usage and history
  fuzzing.rs         the fuzzer's entry points (fuzz/): every parser of outside input
  timefmt.rs         time formats
linux/src/           the Linux app (experimental: docs/linux.md), a library and two programs, empty on other systems:
  lib.rs             what the two share
  main.rs, app/      `trayward-linux` (installed as `trayward`), the tray (tested in app/tests.rs):
                     app/mod.rs, its state and what each event does; app/show.rs, what it shows made from
                     that state; app/news.rs, what it tells the user (notifications, limit warnings, away
                     mode); app/act.rs, what clicks do and the settings file; app/network.rs, the web
                     companion and MQTT; app/files.rs, the session mailbox and the user's own extensions;
                     app/run.rs, its wiring (the bus, the readers, the loop)
  prefs.rs           its settings (~/.config/trayward/settings.json), read and written by both programs
  program.rs         the tray's program, which the hooks and the autostart entry run (also from the windows)
  idle.rs            how long nobody used the PC (GNOME's idle monitor, the screensaver interface), on a thread
  web.rs             the web companion as the tray runs it; its state for the settings window (`Web1`)
  send.rs            typing from a phone into a session in tmux, GNU screen, kitty or WezTerm: the core's
                     decision and checks, whether a session's terminal takes keys (found out on the side); a
                     dialog read or answered
  live.rs            the live views' dialogs on the tray's side, each open one its own: read while its window
                     asks, answered from it
  state.rs           what the tray tells its windows (`App1.State`, `Web1.State`): the settings' status lines,
                     the mailbox's inboxes, the extensions' files, the live views' dialogs, the web companion;
                     typed the same on both ends
  sysmon.rs          the system monitor's readings: /proc, the network adapters, the disks, AMD's and NVIDIA's GPUs
  bin/gtk.rs, windows/  `trayward-gtk` (feature `gtk`): the settings and statistics windows and pairing a
                     phone, GTK4 and libadwaita (mod.rs: one instance, following the tray by its signals, the
                     tray told to reload; pages.rs, the settings' pages, which show and their help; settings.rs,
                     the window, General and Extensions; notifications.rs, limits.rs, their pages; forge.rs, monitor.rs, away.rs, mqtt.rs, web.rs,
                     extensions.rs, the features' pages and the pairing window; statistics.rs, a period, a
                     project; session.rs, a session's page; weeks.rs, the weeks; lists.rs, its lists;
                     combine.rs, combining a project with others;
                     welcome.rs, Welcome on the first start; charts.rs, its charts, plot.rs their sums; export.rs, saving a list as CSV;
                     reveal.rs, a list's file in the file manager; agents.rs, a
                     session's subagents as a map; live.rs, a
                     session's live view and its dialog, feed.rs what changes in it; format.rs, its texts)
  flyout.rs          the GNOME extension's flyout as JSON: what Windows' flyout shows, worded here; its clicks
                     are the menu's entries
  view.rs            what the tray shows: the bars, the label, the tooltip, the menu (a plain value, tested)
  tray.rs            the tray icon over the session's D-Bus: a StatusNotifierItem and its dbusmenu
  icon.rs            the icon's pixels: the two limits as bars
  notify.rs, autostart.rs  notifications (org.freedesktop.Notifications); "Start at login" (XDG autostart)
  sounds.rs          each kind's sound as chosen: the sound theme's, a file, one of the core's own written to one
  test_bus.rs        the tests' own D-Bus (a private dbus-daemon) with stand-ins for the desktop's services
  hooks.rs           Claude Code hooks (instant feedback): the hook mode's message over a Unix socket in $XDG_RUNTIME_DIR
  switch.rs, x11.rs  switching to a session's window: a KWin script on KDE, EWMH on X11 (libX11 loaded at run time),
                     the GNOME Shell extension on GNOME
  signals.rs         SIGTERM, SIGINT, SIGHUP: ending as Quit does, so it saves first
  i18n.rs, i18n/de.rs  its German, on top of the core's
gnome-shell/trayward@thedelta.github.io/   the GNOME Shell extension (JavaScript): the app's status in
                     the top bar (extension.js, stylesheet.css) and the flyout under it (flyout.js: Windows' look),
                     notifications as a bubble (bubble.js), what it makes of what's sent (status.js, tested in
                     scripts/tests/gnome-shell/), raising a session's window (only when Trayward asks)
build.rs, app.rc, app.manifest, assets/   icon, manifest, version info from Cargo.toml (rc.exe from the Windows SDK)
assets/web/          the web companion's page (built into the exe): index.html, app.css, app.js (its start),
                     page.js (everything else, testable in Node), icon.svg; installable as an app:
                     manifest.webmanifest, sw.js (a service worker that keeps nothing: notifications only),
                     its icons as PNG (drawn from icon.svg); no third-party code
assets/update-keys/  the public keys a release's update is signed for (docs/maintenance.md)
.cargo/config.toml   the C runtime linked into the exe (no Visual C++ runtime to install)
scripts/             release.py, changelog.py, pr_title.py, licenses.py, update_signature.py (Python, stdlib), check.mjs, tools.mjs, run.mjs
                     (npm start, stop, demo), extension-example.mjs (a sample extension file),
                     web-preview.mjs (npm run web-preview: the page with made-up data, 127.0.0.1 only)
scripts/tests/       tests of the release scripts; web/: the page's tests (node --test, a fake document)
addons/trayward-ci/  an add-on, a program of its own (its own workspace and README, released with the app under
                     its version): CI runners and pipelines of GitLab and GitHub, written as extension files;
                     on Windows Trayward can run it (src/ci_addon.rs)
fuzz/                the fuzzer's targets (cargo-fuzz, its own workspace) and their seeds
packaging/           the Linux packages' recipes: linux/ (install.sh, the launcher, AppStream), rpm/ (the
                     spec), arch/ (PKGBUILD), deb/ (build-deb.sh); release.py keeps their versions
docs/                settings.md (the users' help), how-it-works.md, maintenance.md, mailbox.md, extensions.md,
                     linux.md (the Linux app: install, what it shows, what's not there yet),
                     images/ (from the demo)
.github/             workflows (see its README), issue forms, Dependabot
```

## Running

```powershell
npm start                               # closes the running one, builds the release, starts it
npm run demo                            # builds and starts the demo next to it
cargo build --release
.\target\release\trayward.exe          # the real one: only one runs (a mutex)
.\target\release\trayward.exe --demo   # made-up data in %TEMP%\trayward-demo; its own mutex
npm run demo -- --welcome               # the demo, opening on the Welcome page (--welcome works alone too)
```

In WSL (the repository on a Windows drive) `scripts/run.mjs` does the same with Windows' cargo and
PowerShell; elsewhere it says the Windows app runs on Windows only, and how to build the Linux app.

On Linux (experimental, docs/linux.md; OpenSSL's and D-Bus's headers to build, GTK 4's and
libadwaita's for the windows):

```sh
cargo build --release -p trayward-linux                  # the tray alone
cargo build --release -p trayward-linux --features gtk   # and its windows, trayward-gtk
./target/release/trayward-linux          # one per login (its D-Bus name); installed as `trayward`
./target/release/trayward-linux --demo   # made-up data, a name of its own, saves nothing
```

Exit the running Trayward (right-click → Exit, or `npm run stop`) before replacing its exe.
Posting `WM_CLOSE` to its hidden control window (class `Trayward.Control`; what `npm run stop`
does) is the same as Exit; `taskkill` without `/F` doesn't reach that window. The demo
reads nothing of the user's: no login, no transcripts, no WSL, no GPG, no hooks, no
update check, and it doesn't save state. It starts with the user's settings and keeps
its changes in memory (`settings.rs`), so trying a setting in the demo changes nothing. Use it for screenshots and for trying visible changes.

## Claude Code quirks (important)

- **Session lists** (`~/.claude/sessions/*.json`, per process) say which sessions
  run; transcripts (`~/.claude/projects/<dir>/<id>.jsonl`) say what happened. A
  session's pid can be reused: compare the process start time.
- **Transcripts are append-only JSON lines**; read only what was added, through
  `jsonl::Tail` (the session tracker, the statistics and Copilot's events all use it).
  Lines can be cut off while written.
- **Background work** (watchers): started by "Command running in background with
  ID", "Monitor started", "Async agent launched", ScheduleWakeup; ended by a
  `<task-notification>` with that id or by TaskStop / KillShell. Watchers from before
  the process started don't count.
- **Turns** run from a prompt to its last activity, cut at a 30-minute pause; compact
  summaries and transcript-only prompts don't count as prompts.
- **The usage endpoint** is undocumented and rate-limited: back off on 429 (and wait
  at least its `Retry-After`), never refresh more often than the setting.
- **Transcripts repeat lines:** Claude Code sometimes writes earlier lines again later
  in the file. Count replies, tool calls and prompts once, by their ids
  (`transcripts::once_key`).
- **Moved projects** leave a copy of a transcript in two project folders: the newest
  one wins.
- **A fork's transcript** (a subagent of the type `fork`) starts with a
  `fork-context-ref` line and the reply of the session that started it, under the same
  id: that reply is the session's, not the fork's (`stats.rs`).
- **Counting transcripts differently** (a fix in `Stats::line`, or something new read into
  `Stats`) needs `stats::PARSER` raised: kept statistics say which number counted them, and
  the ones from another number are made again from their transcripts.

## The app's code

- **Light or dark:** the widget, the flyout, the tooltip and the bubbles follow the taskbar's
  theme (Windows' "system" mode, `theme::system_dark`); the settings and statistics windows are
  windows like any app's and follow the apps' theme (`theme::apps_dark`). With Windows' "Custom"
  mode the two differ. With a contrast theme on, every window draws with its system colours
  instead (`theme::contrast_palette`, which documents the mapping; no gradients, brand colours or
  see-through overlays), and both say whether its background is dark. `theme::refresh` reads it
  at the start and on `WM_SETTINGCHANGE`, `WM_THEMECHANGED` and `WM_SYSCOLORCHANGE`; a change
  draws every window again.
- **Drawing:** the widget is a layered window (per-pixel alpha, drawn into a DIB);
  the flyout, bubble, settings and statistics windows draw with Direct2D on an
  `ID2D1HwndRenderTarget` per window (`gfx::paint_window`), kept while the window is
  visible. **In software, not on the GPU:** a GPU target loads the graphics driver into the
  process (~70 MB, ~35 threads on NVIDIA); keep it that way. Text layouts are cached.
  Layout and drawing share one function per window (`render(canvas: Option<…>)`):
  without a canvas it only measures and returns the hit areas. It runs for every
  frame (hover, scrolling): what the statistics window works out from its data
  (tallies, filtered and sorted lists) goes through `stats_window::memo`, which keeps
  it until the data is replaced.
- **Taskbars:** the widget is a child window of each taskbar it's shown on
  (`Shell_TrayWnd`, `Shell_SecondaryTrayWnd`), moved every second to stay left of the
  tray (main) or the clock (others, via UI Automation), or, with Position "Widgets",
  onto Windows' Widgets button (UI Automation id `WidgetsButton`; Windows keeps the app
  buttons away from it, the one way to have reserved room: Windows has no API for it),
  and recreated after Explorer restarts (`TaskbarCreated`).
- **Keyboard focus:** each drawn window (flyout, settings, statistics) keeps `focus`, an index
  into its hits like `hover`. Tab and Shift+Tab move it in layout order, wrapping around, and a new
  layout keeps it on the same action (`hits::step`, `hits::keep`); Enter and Space go through the
  same path as a click. The ring (`frame::focus_ring`, the one helper all three draw with, after the
  content) shows only after a key moved the focus and hides on a click, as Windows does. The
  settings' text fields are stops at their place in that order: `edit.rs` posts Tab to the window
  (`edit::TAB`), which moves on to a field or a drawn area.
- **Screen readers** (`a11y.rs`): the flyout, settings and statistics windows answer `WM_GETOBJECT`
  with a UI Automation provider whose children are their hits. Each hit carries what a reader says
  (`hits::Desc`: name, help, kind, state), set where the layout pushes it from the text it draws, so
  it's translated and new areas need one too (tests check every area has a name). UI Automation
  calls the provider on its own threads: it only reads a snapshot (`a11y::Node`s in client pixels,
  the focus) the window publishes after each paint, once a client has asked; Invoke, Toggle, Select
  and SetFocus post `a11y::WM_INVOKE` / `WM_FOCUS` with the area's index and the snapshot's
  generation, and the window does what a click or Tab does if that area is still there. Other areas
  (another page, a new list) make a new generation, and the old children answer
  `UIA_E_ELEMENTNOTAVAILABLE`. Publishing raises the events readers follow: the focus moved (on the
  focused child, while the window has the keyboard focus), the children changed, a switch or choice
  changed.
- **Settings** live in the registry (`settings.rs`), state in a JSON file
  (`store.rs`). Every settings card has help: a `### <card title>` section in
  `docs/settings.md` and its short text in `help.rs` (its German in `i18n/de.rs`); a test
  checks that both match. New settings get a default that keeps today's behaviour. `SettingsVersion` says what the settings on a PC went through
  (`welcome::SETTINGS_VERSION` in the core, none before it was kept; on Linux `settings_version` in its settings file): raise it for a step every user should go
  through once more, also who updates, as the Welcome page does (`welcome::SINCE`). The state
  file is written by its own thread (`store::Writer`), half a minute after a change (and at once
  on exit and shutdown): `App::save` only hands it over.
- **Other programs** (`gh`, `glab`, `git`, `gpg`, `wsl`) are started through `os::run`: no
  console window, a time limit (that also stops what they started, in a job object), their output read while they run (and kept when the time
  runs out, see `Output::complete`). Always by full path (`os::find_program` searches PATH,
  on Windows without the exe's own folder, `os::system_program` the Windows folder): Windows
  would otherwise run a file of that name next to `trayward.exe` first. On Linux the exe's
  folder stays in the search: a package installs Trayward in `/usr/bin`, next to the tools.
- **The demo shows nothing of the user's**, not even in the settings it starts with:
  addresses (MQTT broker, push service) read through `settings::private_string`, and its
  control window has its own class, so hooks of real sessions never reach it.
- **The log** (`log.rs`, docs/how-it-works.md "Log"): what can fail says so through `log::state`
  or `log::outcome` (once until it changes) or `log::error`. It's on (Errors) by default, unlike
  other new settings: a crash is only worth something in the log the first time it happens. Never a session's
  name, a project, a path in one or a text: errors that could hold one are logged by their kind.
- **The state file must stay readable by newer versions:** every stored struct takes a
  missing field as its default (`#[serde(default)]`), and `store::load` keeps what it can
  read of a damaged file, setting the file aside as `state.bad.json`.
- **HTTP** (`os::http`) doesn't follow redirects, so a request and its login header only
  reach the host they were meant for.
- **The live view** reads its one transcript on a thread of its own (`live::watch`) only while its
  window is open, from the last 8 MB, and posts the whole feed (300 entries and 1 MB of text at
  most; replies and prompts kept whole up to 20,000 characters, a call's command up to 4,000, its
  result up to 20 lines) when it changed: the window replaces what it shows, and dropping the `Watch`
  ends the thread. Its window is the one that can be resized: its layout follows the client area.
- **The animation tick** (30 a second) only draws the widget and the open flyout again
  (`App::animate`); everything else follows events and the once-a-second tick.
- **The web companion's page** (`assets/web/`): no third-party code and nothing from elsewhere
  (fonts, scripts, images), nothing inline (the CSP allows no inline script or style, nor `style`
  attributes: a bar's width is set through the CSSOM). Every node is built with `createElement` and
  `textContent`, never HTML from data (`innerHTML` and the like fail a test); links in what the
  agents write are text with their address, images their words. One Trusted Types policy only, in
  `app.js`, for the service worker's address (a test holds it to that); the service worker keeps
  nothing and answers no request. The page stores one thing, what was picked on it (the list's states
  and order, alerts on or off: `readPicks`, in `localStorage` through `app.js` only), never anything the
  PC sent; a test holds it to that. Its texts are the app's language (`t(…)` in the core's
  `web/site.rs`, German in the core's `de.rs`), sent with the status. What it shows is only what the flyout and
  the live view show; a session's transcript is read for it only while a phone follows its live view
  (`page::Watches`), and the status goes out at most once a second (`page::Throttle`). The data's
  shape is a contract between `web/data.rs` and `page.js`: the preview's fixture is made by the same
  builders, and a test says when it's out of date.

## Releases and CI

How to use them: [CONTRIBUTING.md](CONTRIBUTING.md),
[.github/workflows/README.md](.github/workflows/README.md). The decisions behind
them: [docs/maintenance.md](docs/maintenance.md). The ones a change must not undo:

- **SemVer:** settings, command-line flags (`--demo`, `--welcome`, `trayward-hook`), the hook
  entries, where Trayward keeps its data and the names of its tokens in the credential store
  (`forge::token_target`, which `trayward-ci` reads) are contracts, and so are the options and settings
  file of `trayward-ci`, which has the app's version (`trayward-terminal` and `trayward-update` are not: only
  Trayward starts itself with them). The version in
  `Cargo.toml` is the only one; nobody tags by hand (Prepare release, then the merge
  publishes).
- **`CHANGELOG.md` is generated** from pull request titles (Conventional Commits), so
  the title is what counts; hand-written lines under `[Unreleased]` win.
- **Supply chain:** everything pinned exactly (`Cargo.lock`, npm without ranges,
  Python tools by hash, actions by commit SHA); `--locked` and
  `npm ci --ignore-scripts` in CI; minimal `permissions` per job;
  `pull_request_target` and `workflow_run` workflows never run a pull request's code.
  The key that signs updates is only in the environment `release-signing`, for one job that
  waits for an approval; its public half is in `assets/update-keys/`, and the signed text's
  format is a contract (`scripts/update_signature.py`). zizmor checks the workflows. New releases of dependencies wait 3 days (Dependabot
  cooldown, `.npmrc`).
- **`npm run check`** runs every check CI runs; `npm run format` runs only what
  fixes files (formatting, simple lint).
- **Renaming a CI job** renames a required check: the `main` ruleset on GitHub must
  change with it.

## Conventions

- **LF everywhere** (`.gitattributes` `* text=auto eol=lf`; only `*.cmd` / `*.bat`
  CRLF), whatever `core.autocrlf` says. `.editorconfig`: UTF-8, LF, final newline, no
  trailing spaces.
- **Formatting is enforced:** rustfmt (`rustfmt.toml`, 120 columns) for Rust,
  Prettier (`.prettierrc.yaml`, 100 columns) for Markdown, YAML, JSON and JavaScript,
  Ruff for Python. Run `npm run format` after editing (the pre-commit hook does it for
  staged files). Re-read a file before patching it: editors format on save.
- **Clippy warnings are errors** in CI, with a few lints beyond its default set
  (`[workspace.lints]` in `Cargo.toml`): `unsafe` blocks carry a `// SAFETY:` comment; no
  `unwrap`, `expect`, `panic`, `dbg!`, `todo!` or printing outside tests (`clippy.toml`
  lets tests); no text cut by position (`&text[a..b]`, tests included: `get`, `split_once`,
  `strip_prefix` instead), and lists read from outside aren't cut or indexed that way
  either, because the release build ends the app on any panic; every `#[allow(…)]` gives a
  `reason`. Doc comments have no broken links
  (`cargo doc` fails on them). cargo-deny (`deny.toml`) checks the crates of the whole workspace
  with every feature (the Linux app's GTK windows too): RustSec advisories, MIT or Apache-2.0
  (three crates other crates bring in are allowed by name), crates.io only.
- **YAML files end in `.yaml`**, all of them.
- **Commits and pull request titles:** Conventional Commits (`feat:`,
  `fix(flyout):`, `docs:`, `chore(deps):`, `feat!:` for breaking changes);
  `commitlint.config.mjs`. Squash merges: the title is the commit on `main`.
- **Windows pitfall:** Python's `open(path, "w")` writes CRLF; scripts that edit repo
  files must pass `newline="\n"`. PowerShell's `Set-Content` adds a BOM in Windows
  PowerShell 5; use `[IO.File]::WriteAllText` or pwsh.
- **Translations:** the code holds the English (`t("…")`, `f("…", …)`); the German of all of
  it is in one file per crate (`src/i18n/de.rs`, `linux/src/i18n/de.rs`, `core/src/i18n/de.rs`, which
  also has the texts both apps use), grouped by the file
  the texts are from. A test fails on a text in the code without its German. Another language
  would get its own file next to them.
- **Wording in the UI:** plain, short, sentence case; say what happens ("Opens it in
  VS Code"), not how it's implemented.
- **Controls in the settings:** joined segments pick one of a few options; actions (Edit,
  Paste, Test, Open, Remove) are separate buttons with space between them, the card's main
  one primary (accent colour), the rest secondary, Edit with a pencil and Paste with a
  clipboard. A card with Edit has no Paste of its own: pasting is in the form Edit opens
  ("Paste address"). Remove, which forgets something saved, is red with a waste bin and asks
  first (`settings_window::destructive`). A choice of names (the language) is a drop-down
  list. Every page but About has a "?" after its title, to its `## <page> page` section of
  `docs/settings.md` (`help::PAGES`).
- **The settings' pages scroll:** every card has its full height and every note shows, whatever the
  page holds (`Layout::content_h`); don't shrink or drop cards to fit the window.
- **Extensions:** an optional feature is an extension: its switch is on the Extensions page,
  and only while it's on does its page show in the sidebar (`settings_window::page_shown`) or
  its part of the flyout. A new optional feature becomes one too. The user's own extensions
  (`extensions.rs`) are files Trayward only reads (beside them it writes the user's picks, only values
  the file offers: `extensions/options.rs`): never let one run, open or send anything (no
  links, commands, notifications, MQTT or push), and keep the format (`docs/extensions.md`,
  version 1) readable by every later version: new fields and row types are optional, and a row
  type a version doesn't know is skipped. What needs a login or the network for such rows is an
  add-on's (`addons/`), a program of its own: it may use the core (`trayward-ci` does), and the app
  works without it. Trayward starts no such program but `trayward-ci`, which the user switches on and
  whose file is checked against the release's signature before every start (`core/src/addon.rs`,
  `src/ci_addon.rs`); never a program, path or argument that an extension's file or a setting names.
- **Status in the settings:** a card's description that says how something stands is a
  `settings_window::Status` with its tone: green works, blue under way (or worth knowing,
  nothing wrong: what a choice leaves out), yellow needs a look, red failed. A description too
  long for its card shows in full on hover.
- Short comments that explain _why_; small helpers. When a change is a design
  decision, record it where its topic lives (here or in `docs/`).
- **Plans and open items** go in `ROADMAP.md` (Next, Later, To investigate); take an item out
  when it's done (the changelog has it then).

## Testing

All tests run without the network (a server on 127.0.0.1 stands in where one is needed) and
without Claude Code.

- **Rust** (`cargo test`): parsing (session lists, transcripts, hooks, VS Code state),
  statistics, forecasts, time formatting, settings logic, the demo's transcripts. New
  logic that doesn't need a window gets a test, with a small sample line for every
  file format. The windows' layout and drawing are tested too, without a window:
  `render(None, …)` lays out, and `gfx::testing::offscreen` draws into memory. Coverage
  is measured in CI (cargo-llvm-cov, coverage.py) and aims at 80 % (SonarQube Cloud;
  what it leaves out, and why, is in `sonar-project.properties`).
- **Fuzzing** (`fuzz/`, cargo-fuzz): random bytes into the core's parsers (the agents'
  files, the usage endpoint's answer, the state file, addresses, git's, `gh`'s and GnuPG's
  output, the web companion's requests) through `trayward_core::fuzzing`; no input may panic.
  `cargo test` runs a few hundred damaged copies of each seed, and checks that each seed is
  what its parser reads. The workflow "Fuzzing" runs every target
  on pull requests that touch the core and longer every Sunday. A new parser of outside
  input gets an entry point there (and its target and seeds in `fuzz/`).
- **Keys in a terminal** (the core's `terminal/`, what a phone and the live view press): the checks
  before and after each key (an empty input line, no turn running, the dialog an answer is for, none
  come up meanwhile, the line showing the text whole) run case by case against a fake Claude Code
  (`Claude` in its tests); the same against a real console with a Node program in Claude Code's
  place (`terminal.rs`, `--ignored`, named `…a_console`: CI runs them apart, one at a time), and in
  a real tmux pane on a tmux server of its own (`works_in_a_tmux_pane`: on Linux where tmux and
  Python are installed; on Windows by hand, `--ignored`, in WSL's Ubuntu with them; the Linux
  tray's whole path in `linux/src/send.rs`, `types_a_phones_text_into_tmux` and its neighbours,
  with a stand-in for the PC's idle time). GNU screen, kitty and WezTerm the same, for real
  (`terminal/reach_real.rs`, a file of its own, out of the coverage): each where its program is
  installed (kitty with Xvfb), with a window renumbered and a session on a terminal of its own
  inside the pane. Where a program is missing its test checks nothing and says `SKIPPED`, unless
  `TRAYWARD_REAL_TERMINALS` names the terminal (`terminal::real_terminal`): then it fails. CI
  names `tmux,screen,kitty` (its screen is 4, so there the test is that it's refused); WezTerm and
  screen 5 run on a developer's Linux, which names all of them. How a pane is found and confirmed
  is tested with a fake shell that answers as each terminal does (`terminal/reach.rs`), and fuzzed
  (the `terminal` target). A new check gets a case in the fake. What an app
  decides on a phone's job before any key (`terminal/jobs.rs`, `admit`, kept by `Jobs` in both
  apps) is a plain function with its tests.
- **Release scripts** (`scripts/tests/`, stdlib `unittest`): version bumps, the
  changelog generator, the release notes, the pull request title help.
- **The web companion's page** (`scripts/tests/web/`, Node's own `node --test`, no packages;
  `npm run test:web`): its logic as pure functions, its views built into a tiny fake document,
  the whole page with fake fetch, EventSource and timers, its security rules (no API that makes
  HTML of text, a malicious reply stays text), the preview. At least 90 % of `assets/web/*.js`
  covered, or the check fails. Look at it with `npm run web-preview` in a desktop browser's phone
  emulator.
- **Visible changes:** run `--demo` and look, in light and dark mode, at 100 % and
  150 % scaling if layout changed. Smart App Control may block a fresh test binary
  (os error 4551): build again with a different optimisation level
  (`$env:CARGO_PROFILE_DEV_OPT_LEVEL = 1`).
- **Screenshots for the docs** (`docs/images/`) come from `--demo` only; the web companion's page
  from `npm run web-preview` (made-up data too), at a phone's size (412 px, twice the pixels).

## Known limitations

- Windows 11, and Linux as an experiment: tested in code and on desktops run for testing, not
  yet used every day (docs/linux.md says what's not there yet). There's no supported API for
  taskbar widgets: the widget is a child window of Explorer's taskbar. The taskbar can be at any edge (Windows 11 has
  allowed top, left and right since its 2026 updates); on the left or right the widget
  sits above the tray, two lines high on a wide taskbar when it fits, else stacked
  (`widget::column`), and popups open from the taskbar's edge
  (`taskbars::popup`).
- The agents' files and Claude's usage endpoint are undocumented; an update of an
  agent can break parts until Trayward catches up.
- The exe isn't code-signed yet: SmartScreen warns, Smart App Control may block it.
- Switching to a session in VS Code needs Claude Code's extension there (a session in a
  terminal is switched to by its window or tab).

## More detail

| File                                                       | What's in it                                                                                                                        |
| ---------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| [docs/extensions.md](docs/extensions.md)                   | The format of the user's own extensions (a contract, version 1)                                                                     |
| [docs/linux.md](docs/linux.md)                             | The Linux app (experimental): installing it, what it shows, what's not there yet                                                    |
| [docs/how-it-works.md](docs/how-it-works.md)               | Where every number comes from: limits, sessions, hooks, VS Code, statistics, forecast, GPG, sounds, taskbars; the source map        |
| [docs/maintenance.md](docs/maintenance.md)                 | Versions, the changelog generator, the release flow and why it's built so, CI, Dependabot, SonarQube Cloud, rulesets, tool settings |
| [ROADMAP.md](ROADMAP.md)                                   | What's next, what waits for later, what still needs a look on a real PC                                                             |
| [.github/workflows/README.md](.github/workflows/README.md) | Each workflow, and what to do when it fails                                                                                         |

Read the parts that touch your change first: a change to what Trayward reads starts
with `docs/how-it-works.md`, one to the release flow with `docs/maintenance.md`.
