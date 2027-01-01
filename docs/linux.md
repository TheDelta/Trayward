# Trayward on Linux (experimental)

> [!WARNING]
> **Experimental.** Trayward on Linux is new. It's tested in code (with a D-Bus of its own and
> real tmux, GNU screen, kitty and WezTerm) and was tried on Fedora 45 in desktops run for
> testing (GNOME Shell 51, KDE's KWin, X11), but nobody uses it every day yet. Expect bugs and
> rough edges, and please report them in an
> [issue](https://github.com/TheDelta/Trayward/issues/new?template=bug_report.yaml), with your
> distribution and desktop.

Trayward on Linux shows what it shows on Windows, the desktop's way: the two limits as bars in
the tray (5-hour above, weekly below; in GNOME's top bar with Trayward's own extension), their
numbers next to them where the tray shows text, and a menu with the limits, your sessions and a
few switches; notifications and sounds; and, as a second program, the settings and statistics
windows and a session's live view (GTK 4 and libadwaita). It reads the same files as on Windows
and does most of what the Windows app does; what it doesn't yet is under
[What's not there yet](#whats-not-there-yet).

## Where it shows

The icon is a StatusNotifierItem, the tray icon most Linux desktops show:

- **KDE Plasma** (Kubuntu, Fedora KDE, openSUSE, most Arch-based setups, SteamOS),
  **Cinnamon** (Linux Mint), **Xfce**, **Budgie**, **MATE** with its tray, and **Waybar**
  (sway, Hyprland): as they come.
- **GNOME** (Fedora Workstation, Ubuntu, Debian, Arch): with Trayward's own GNOME Shell
  extension (below), the bars and their numbers sit in the top bar and open the same flyout as on
  Windows, and clicking a session brings its window to the front. Without it, Ubuntu shows the tray icon
  as it comes (it turns on its AppIndicator extension); elsewhere GNOME needs the AppIndicator
  extension (`sudo dnf install gnome-shell-extension-appindicator` on Fedora, then log out and
  in, and turn on "AppIndicator and KStatusNotifierItem Support" in the Extensions app). With
  both, only Trayward's own shows.

On GNOME the numbers show next to the bars: `42% 60%`. They're Claude's, or Codex's, or both
(`Claude 42% 60% │ Codex 18% 41%`), as you pick in the settings (Limits, **In the top bar**); the
bars are the first one's. An agent without numbers (switched off, not used here) leaves its place to
the other.

### Trayward's GNOME Shell extension

It draws what the running Trayward shows (it reads nothing else, and shows nothing while
Trayward doesn't run): the limits with the week's days and the forecast, the sessions, your merge
and pull requests, the mailbox, your own extensions and the GPG key, in Windows' dark or light
colours as your desktop's style says. Pointing at a day says what it used of its budget, at a
session shows the button for its live view, and at a row of your own extensions its details, if it
has any. Pointing at
Trayward in the top bar shows the tooltip Windows' widget has: the limits and today's budget
(Claude's and Codex's), the sessions with their subagents. At the bottom are **Snooze notifications** and **More**, with the switches (Notifications,
Claude Code hooks, Start at login), Pair a phone and Quit. It also brings a session's window to the front when you click it: GNOME on
Wayland lets no other program do that. It brings a window to the front only when the running
Trayward asks (the process that holds Trayward's name on the bus, running a program named
`trayward`, or `trayward-linux` as cargo builds it). It's for GNOME Shell 46 to 51 (tried on 51).
Until it's on GNOME's extensions website, install it from the source:

```sh
packaging/linux/install.sh --prefix ~/.local --only-extension
```

(or copy the folder `gnome-shell/trayward@thedelta.github.io` into
`~/.local/share/gnome-shell/extensions/`, making that folder first if it isn't there).

Log out and in once (GNOME on Wayland finds new extensions only at login), then turn it on, in
the Extensions app or with:

```sh
gnome-extensions enable trayward@thedelta.github.io
```

## Install a package

Each release has the packages, ready to install, on its
[releases page](https://github.com/TheDelta/Trayward/releases) (for x86-64; their checksums in
`SHA256SUMS-linux.txt`). Download both of your system's, then install them together:

- **Fedora 45:** `trayward-<version>-1.fc45.x86_64.rpm` and
  `trayward-gnome-shell-extension-<version>-1.fc45.noarch.rpm`:
  `sudo dnf install ./trayward-*.rpm`
- **Ubuntu 24.04 and newer, Debian 13, Mint 22:** `trayward_<version>_amd64.deb` and
  `gnome-shell-extension-trayward_<version>_all.deb`:
  `sudo apt install ./trayward_*.deb ./gnome-shell-extension-trayward_*.deb`

On GNOME, log out and in again and turn the extension on (above); then start Trayward from the
app menu. Leave out the extension's package on other desktops. Each pull request's CI run builds
the same packages (its artifacts `linux-rpm` and `linux-deb`, kept a week), for trying a change
before it's released. On other systems, build it yourself (below).

## Build and run

Build it from source, or build a package of your own ([below](#packages)). You need Rust 1.92 or
newer for the windows (GTK's crates ask for it; 1.85 for the tray alone): Fedora's and Arch's own
are newer, Debian 13's and Ubuntu 24.04's older, so there take [rustup](https://rustup.rs/)'s. And
the headers of OpenSSL, D-Bus, GTK 4 and libadwaita (1.4 or newer: Ubuntu 24.04, Debian 13,
Fedora 40 and later):

```sh
# Fedora
sudo dnf install gcc pkgconf-pkg-config openssl-devel dbus-devel gtk4-devel libadwaita-devel
# Debian, Ubuntu, Mint
sudo apt install build-essential pkg-config libssl-dev libdbus-1-dev libgtk-4-dev libadwaita-1-dev
# Arch
sudo pacman -S base-devel openssl dbus gtk4 libadwaita

git clone https://github.com/TheDelta/Trayward.git
cd Trayward
cargo build --release -p trayward-linux --features gtk
install -Dm755 target/release/trayward-linux ~/.local/bin/trayward
install -Dm755 target/release/trayward-gtk ~/.local/bin/trayward-gtk
trayward
```

`trayward-gtk` is the settings and statistics windows (GTK 4 and libadwaita); the tray runs
without it, and then its menu has no Settings or Statistics. Without the GTK headers, leave out
`--features gtk` and the second `install`.

`packaging/linux/install.sh` installs all of it at once (the programs, a launcher, the icon and
the GNOME Shell extension): `packaging/linux/install.sh --prefix ~/.local` for you alone, or
`sudo packaging/linux/install.sh` into `/usr/local`.

### Packages

The recipes are in `packaging/`, each building the tray, the windows and the GNOME Shell
extension (as a package of its own) for the system it runs on:

- **Fedora** (`.rpm`): `packaging/rpm/trayward.spec`, from the release's tag; cargo fetches the
  crates, so turn on the network for a COPR project. From a checkout, at its version (the spec
  names the last final release's; a release candidate's `-` is rpm's `~`), as CI builds it:

  ```sh
  v=$(python3 scripts/release.py current | sed 's/-/~/')
  mkdir -p ~/rpmbuild/SOURCES ~/rpmbuild/SPECS
  git archive --prefix=Trayward-$v/ -o ~/rpmbuild/SOURCES/Trayward-$v.tar.gz HEAD
  sed "s/^\(Version:[[:space:]]*\).*/\1$v/" packaging/rpm/trayward.spec > ~/rpmbuild/SPECS/trayward.spec
  rpmbuild -ba ~/rpmbuild/SPECS/trayward.spec
  ```

- **Arch** (the AUR): `packaging/arch/PKGBUILD`, `makepkg -si` in that folder. In a checkout it
  builds that checkout as committed (its `HEAD`); copied out on its own, as the AUR has it, the
  release's tarball.
- **Debian, Ubuntu, Mint** (`.deb`): `packaging/deb/build-deb.sh` builds both packages for the
  release it runs on into `target/deb/` (with rustup's Rust: see above), then
  `sudo apt install ./target/deb/*.deb`.

Each was tried on Fedora 45, Arch, Debian 13 and Ubuntu 24.04: built, installed, started. A
release attaches the `.rpm` and `.deb` CI builds from them (`.github/workflows/linux-packages.yaml`);
none is in a package repository yet (see the [roadmap](../ROADMAP.md)).

If nothing shows it 20 seconds after the start (no tray, or GNOME without the extension), it says so
in a notification, and the icon shows as soon as a tray comes. Starting it again from the app menu
opens its settings. `trayward --demo` shows made-up data and reads nothing of yours.
Quit it from its menu, or with Ctrl+C in the terminal: either way it saves what it keeps.

Turn on **Start at login** in its menu to keep it: that writes
`~/.config/autostart/trayward.desktop`, which every desktop starts at login.

## What it shows

- **The limits**: how much of the 5-hour and the weekly limit is used, and when each resets
  (Fable's too, on plans that have it). The usage is asked for every two minutes (a
  setting), as on Windows, and less often while the server says it's busy. Codex's weekly limit
  shows the same way: its days and their budgets, its pace and its forecast, from what Codex
  reports of it while Trayward runs (days before the first report aren't known).
- **Your sessions**: Claude Code's sessions running on this PC, with their state (working,
  needs you, done, idle), since when (`Done · 3m`) and what they're about, as on Windows: those
  that need you first, then the working ones, the done ones, the idle ones, the newest first in
  each (KDE also shows the icon while one needs you, when it's hidden). Opening the menu counts as
  having seen the ones that are done; a session seen stays among the done ones for an hour, and
  its cache is still warned about. Click a session to switch to it:
  - one in VS Code's extension opens its window (on GNOME under Wayland, VS Code may only say
    it's ready instead of coming to the front);
  - one in a terminal (or VS Code's terminal) brings that window to the front: on KDE Plasma
    (Wayland or X11, through a short KWin script), on desktops under X11 (Cinnamon, Xfce, MATE,
    GNOME on Xorg), and on GNOME on Wayland with Trayward's GNOME Shell extension (without it,
    such sessions can't be clicked there). A terminal that runs several sessions (one process
    for all its windows, as GNOME Terminal does) comes to the front with its first window,
    which may not be the session's tab.
- **Notifications** when a session needs you or is done, when a limit gets close (weekly at
  80 % and 95 %, the 5-hour one at 90 %, and when the week's pace would use it up early),
  and when a nearly used-up limit is free again, for Claude and Codex, each by its own settings; on Monday from 08:00, last week's summary
  (prompts, tokens written, API value, the time working), as on Windows. Turn them off in
  the menu, or **Snooze notifications** there for 30 minutes, 1 or 2 hours or until 08:00: no
  notifications, sounds or pushes until then. Limit warnings, a new version and a limit that got
  free again (if it still is) come afterwards.
- **Sounds** with them: when a session needs you or is done, and when a limit is free again,
  from your desktop's sound theme (`message-new-instant`, `complete`), which the desktop plays, or
  one you pick ([Notifications and sounds](#notifications-and-sounds)).
  One sound for several sessions at once, as on Windows; a switch in the settings turns them
  off.
- **Away mode** (off until you switch it on, in the settings): while nobody has used the PC for
  the chosen time, a session that needs you goes to your phone as a push too, and one that's done
  if you want, with the agent's last reply if you switch that on: to ntfy, Gotify, Discord, Slack
  or any address that takes JSON, as on Windows. Paste the push service's address in the
  settings; it's kept in your desktop's keyring (GNOME Keyring, KWallet), never in the settings
  file. How long the PC has been idle comes from GNOME (Mutter) or the screensaver interface KDE
  Plasma on X11 and Xfce answer. KDE Plasma on Wayland refuses that question (KWin 6 answers "not
  supported on this platform"), and sway, Hyprland and other Wayland compositors without either
  don't say at all: there nobody counts as away, and the away settings say so. A waiting
  session's cache that runs out goes too if you switch that on, and for ntfy and Gotify each kind
  of push can have its priority. While Trayward can't read its settings or the keyring, pushes
  wait: 50 at most, and none for longer than half an hour.
- **The cache warning**: when the prompt cache of a session that waits for you enters its last
  10 minutes, a notification with its own sound, once, as on Windows; Codex's sessions too.
- **Claude Code, Codex and Copilot**: Codex CLI's limits (as of its last use, or as they are now if you
  switch that on: Codex asks OpenAI with its own login) and sessions, and the sessions of
  GitHub Copilot's agent, read from their own files (`~/.codex`, `~/.copilot`) without signing in,
  in the menu with Claude Code's, with their notifications. Copilot's monthly limit, if you switch it
  on, is asked through `gh` with its own login and warns as the weekly limit does. Each has a switch
  in the settings, Claude Code too: switched off, Anthropic isn't asked and nothing of it is read or
  shown, and Trayward goes by Codex's limits and sessions alone.
- **The web companion** (experimental, off until you switch it on, in the settings): limits,
  sessions and live views on your phone over your local network, from phones you pair with a QR
  code (Settings → Web companion → Pair, or Pair a phone… in the menu), over HTTPS with a
  certificate authority Trayward makes and the phone installs, as on Windows. The page shows what
  Windows' flyout shows, a little more than the menu here: the plan, a session's model and what it
  waits for. Its keys are kept in
  Trayward's data folder, readable only by you. Linux doesn't tell a home network from a café's:
  it listens on the PC's local addresses on its own network adapters, Ethernet and Wi-Fi as the
  kernel describes them, also through a bridge, a VLAN or a bond over them (not on containers', VMs' or VPNs', whatever they're called, nor on IPv6
  addresses made up for privacy), so switch it off on networks you don't trust. The settings
  window shows the pairing code and allows a phone only to Trayward's own window, by the program
  the tray started; a program of yours that runs as you could get past that, as it could read
  your files: it keeps other programs from pairing by mistake, not a program that wants to.
- **Typing from your phone** (experimental, off until you switch it on, with a PIN, in the
  settings): a phone you allow may send a text to a session, answer its dialog (a permission, a
  question) and stop its turn, as on Windows, with the same checks before each key: nobody used
  the PC for 10 seconds, the input line is empty, the dialog is the one the answer is for. Linux
  lets no program type into another terminal's window, so only a session in a terminal that takes
  keys from outside can be typed into:
  - **tmux** (`tmux new -s work`, then `claude`), shown in any terminal;
  - **GNU screen** 5 or newer (`screen -S work`, then `claude`), shown in any terminal; a text
    with emoji isn't typed, since a screen window can't show such characters. Screen 4 (Ubuntu
    24.04 has 4.9) copies its window's text with each character cut to one byte, so nothing can
    be read or typed there: Trayward says so once, in a notification;
  - **kitty**, once its remote control listens on a socket: in `kitty.conf`,
    `allow_remote_control socket-only` and `listen_on unix:/tmp/kitty`, then restart kitty;
  - **WezTerm**, as it comes (`wezterm cli`).

  Trayward finds the terminal from the session's environment (`TMUX`, `STY`, `KITTY_WINDOW_ID`,
  `WEZTERM_PANE`) and types only once that terminal confirms that the session runs in it, on the
  pane's own terminal: a session started inside another program's terminal there (an editor's,
  `script`) isn't typed into, as the keys would go to that program. Which screen window it is,
  screen is asked each time (windows can be renumbered): for a moment the window's title is a
  marker, then as it was. What can't be told from outside is whether a screen window is scrolled
  back (copy mode): keys that go then end copy mode and don't reach Claude Code, and the text
  isn't sent. A text never goes on a command line, which other programs could read. How long the
  PC has been idle comes from GNOME or the screensaver interface (KDE Plasma on X11, Xfce); where
  neither says (KDE Plasma on Wayland, sway, Hyprland), phones aren't offered typing at all, and
  the web companion's settings say why. Each text, answer and stop shows as a notification on the
  PC. The PIN is kept in your keyring, salted and hashed.

- **Phone activity**, in the web companion's settings: what phones sent, answered and tried
  (wrong PINs, a right to type lost, requests to pair), as on Windows: kept only on this PC, in
  Trayward's state file, for 30 days and 200 entries at most, a text's start only; never sent to a
  phone or anywhere else. Clear log forgets it, and so does forgetting the web companion.
- **MQTT** (off until you switch it on, in the settings): the limits and sessions to your broker,
  for Home Assistant, which finds the entities by itself, and events when a session needs you or is
  done, a limit warning, a limit free again; the same topics and keys as on Windows. The broker's
  password is kept in your desktop's keyring.
- **Merge and pull requests** (off until you switch it on, in the settings: GitLab and GitHub):
  your open merge requests (GitLab) and pull requests (GitHub) in the projects your sessions work
  in, in the menu with how their pipelines or checks stand (a click opens one in your browser),
  and next to each session what its branch has (`!42 Fix the login… · Pipeline failed`), asked
  every minute through `glab` and `gh` with their own logins, or a token you paste for Trayward
  alone (kept in your keyring and given to the tool only while it runs), as on Windows. A
  notification when a pipeline of yours ends or a request is merged (the most urgent, and how many
  more; a click opens it); a switch turns those off. Install `glab` and `gh` from your
  system's packages.
- **The system monitor** (off until you switch it on, in the settings): your PC's load next to the
  limits, `42% 60% │ CPU 24%  RAM 58%  ↑820 KB/s ↓1.2 MB/s`, where the top bar or tray shows text
  (GNOME, with Trayward's extension or AppIndicator; KDE Plasma shows no text by its icon), and in
  detail in the tooltip, once a second (`~24%` is an old value, when the PC is too busy to read a
  newer one): CPU, memory, the GPU, the network and the disks, each off
  or one of two ways, as on Windows. It reads `/proc` and `/sys` (the hardware network adapters and
  whole disks only); the GPU's numbers come from AMD's driver or NVIDIA's (NVML), and Intel's
  graphics show none. Nothing is read while it's off.
- **The GPG key timer** (off until you switch it on, in the settings): when git signs your commits
  with GnuPG (`commit.gpgsign`), how long the key stays unlocked, in the menu: `GPG key unlocked ·
locks in about 23m`, or that the next commit asks for the passphrase. gpg-agent doesn't say how
  long is left, so it's worked out from when the key was unlocked and your last signed commit in
  the sessions' repositories, as on Windows; Trayward only asks the agent, never unlocks or signs.
  The setting's line says what's missing when there's nothing to watch.
- **The session mailbox** (off until you switch it on, in the settings' Extensions page), as on
  Windows ([mailbox.md](mailbox.md)): for sessions that can't message each other, the menu shows
  what's unread in a shared folder of Markdown messages, by inbox (how many, how long the oldest
  has waited, the newest's sender and topic; a click opens the inbox in your file manager), and
  `✉ 2` on the session whose inbox it is; the tooltip says what's unread and for whom. The folder
  is found above the sessions' folders (`.claude-mailbox`), or pasted in the settings. Trayward
  only reads it.
- **Your own extensions** (off until you switch them on, in the settings' Extensions page), as on
  Windows ([extensions.md](extensions.md)): programs of yours write a JSON file into
  `~/.local/share/trayward/extensions/`, and its rows show in the menu and the tooltip, each file
  once you switch it on. If it offers options, its row in the settings unfolds to them, and Trayward
  writes what you pick beside the file, as `<id>.options`, for the program to read. The files
  themselves it only reads: nothing in them is run, opened or sent anywhere, and nothing they show
  can be clicked.
- **Claude Code hooks** (instant feedback), a switch in the menu: adds hooks to Claude Code's settings
  (`~/.claude/settings.json`) that run `trayward trayward-hook`, so a session shows as working,
  needing you or done the moment it does, as on Windows. Without them the states come from
  Claude Code's session lists, a little later. Switching it off removes exactly these entries.
  Sessions already open pick the hooks up when they start again. The hooks name the program as it
  runs (`~/.local/bin/trayward`): if you move it, start it once from the new place and it updates
  them. It needs the login's runtime folder (`$XDG_RUNTIME_DIR`), which every desktop session has;
  without it the switch isn't in the menu.
- **Codex hooks**, a switch in the settings (General, under Codex): the same for Codex, in
  `~/.codex/hooks.json`; with them a Codex session also shows when it needs your approval. Codex runs
  them once you trust them there (`/hooks`).

## Settings and statistics

**Settings…** in the menu opens the settings, a page each in the sidebar, as on Windows. General
has Claude Code hooks, hiding the sessions archived in VS Code, keeping statistics, how often the
sessions are checked, the agents (Claude Code, Codex and Copilot, each on or off), how often the usage is asked for, starting at login, the
update check and the language. **Notifications** switches notifications and sounds on and off and
picks each sound (below). **Limits** has what the agents share: whose limits the top bar shows, the
countdown (in the top bar, the time until a nearly used-up limit resets instead of its percentage),
Fable's own limit and the weekly summary; and for Claude and for Codex, each apart from the other, the
warnings' levels (as on Windows: the weekly limit at 80 %, the 5-hour one at 90 %, the pace, "free
again"), the daily budget (adaptive or even, and any weekday with a percentage of its own) and
simulating a 5-hour limit on plans without one. Extensions switches each optional feature on and off: the
system monitor, merge and pull requests, the GPG key timer, away mode, MQTT, the session mailbox,
the web companion and your own extensions. While one is on, its page shows in the sidebar: GitLab and GitHub (the tools' logins,
Trayward's tokens), the system monitor's values, away mode and its push service, MQTT, the mailbox
(its folder and inboxes), the web companion, and your own extensions (each file switched on by
itself). The **?** in the header bar opens the page's help. A change applies at once; one that
couldn't be saved says so, and its switch goes back. Without Trayward running, a bar says so: what
the pages show of how things stand comes from it.

**Keep statistics** saves the numbers of each session (with the starts of your prompts and the
commands that ran) in `~/.local/share/trayward/kept`, so they still count after Claude Code deletes
an old transcript. It's on by default, as on Windows; switching it off asks first, then deletes what
was kept.

**Statistics…** opens what Claude Code did today, in the last 7 or 30 days or all time: the
totals (sessions, prompts, replies, turns, tokens written, what it would have cost at API prices, the time it
worked, tool calls and errors), with how much more or less than the period before for the ones
Windows compares too (today against yesterday until this time; point at it for what it's compared
with), how long the turns took, how much came from the prompt cache, what else Claude did
(subagents, files, lines, commits, web lookups), the weekly limit over its week against an even
pace and the weeks before (from the readings the tray keeps; Claude's and Codex's under each other), a chart of when Claude wrote and the week's busiest hours, what its
sessions started with (each one's context before the first reply, and what the latest loaded), the
projects, the models, the tools and commands used most, and the sessions that wrote the most.
They're counted from Claude Code's transcripts on this PC, as on Windows. A tool opens its own
calls in the period, and the errors the calls that failed. The list of
tool calls shows all of them, those that failed or one tool's, the newest or the oldest first; over the
failed ones stand the most common failures, to list one kind alone. A call opens its session. The list of all
sessions can show only those archived in VS Code, or only the others. A file, and a folder on the storage page, shows in your file manager (the
nearest folder that's left when it's gone; a path that isn't whole can't be found). The lists of the
period's tool calls and files, its longest turns and common failures (each opens the calls that
failed alike), and of every session and project, are searched as you type; files, sessions and
projects are sorted as on Windows, either way. The storage page shows the space Claude Code's
own folders take, and each project's transcripts. The overview and
the lists of tool calls, files, sessions, projects, weeks and the space used save as CSV (the save button, as on
Windows: what the list shows, in its order, all of it); the longest turns and common failures
don't. A
project opens its own numbers for the period, with its folder and **Combine…** (other projects counted
as part of it, as on Windows), a session its page (when it ran, its context as it
grew, its tokens by kind and by hour, what its starting context was made of, what it loaded: skills, MCP servers, agent types,
instructions and memory; the tools it used, each opening its calls, its own lists of tool calls and
files, its longest turns and common failures, its models, its subagents summed up and as a map, the space its files take, the command that resumes it in its
folder), and the calendar button the weeks: Monday to Sunday, or from one reset of the weekly limit
to the next, each with what it used day by day against the day's budget, as on Windows (the tray
keeps each week of the limit once it's over). Claude's and Codex's limits are in one list, and a
week from Monday to Sunday says what each agent wrote. The agents' signs (✻ Claude, ⬡ Codex,
◈ Copilot) say whose a session, a limit or a project's work is.

A session's **live view** shows its prompts, replies and tool calls as they come, the replies'
Markdown drawn. It opens from the menu (Live view, then the session), from the page of a session
that runs, or with `trayward-gtk live <session id>`. While the session waits for you in one of
those terminals (tmux, GNU screen, kitty, WezTerm), the dialog it shows comes under it with the
options you can pick there (one-time Yes and No, a question's own), as on
Windows: the key is pressed only if the dialog is still the one read, and the one the window
showed. Each live view open keeps its own session's dialog. While a session works, what's selected
in its live view and where it's scrolled to stay as they are.

The settings are kept in `~/.config/trayward/settings.json`, the rest (the usage's
history for the forecast, the sessions, the warnings given) in
`~/.local/share/trayward/state.json`; the secrets (away mode's push service, the MQTT broker's
password, the tokens for GitLab and GitHub) in your keyring. A locked keyring (after an automatic
login) is asked to unlock once, when Trayward starts or when you change a setting, only if something
you switched on keeps a secret there; never every time it reads. If you close its dialog, it isn't
shown again on its own: away mode's, MQTT's and the web companion's pages say the keyring is locked,
with **Unlock…** to ask for its password again. Where `XDG_CONFIG_HOME` or
`XDG_DATA_HOME` is set (to a full path), those folders are used instead of `~/.config` and
`~/.local/share`. Out of the box only Anthropic's usage API is asked (not with Claude Code switched off); what goes elsewhere
is what you switch on: away mode's pushes, MQTT, the web companion (a server on your local
network), Copilot's limit through `gh`, merge and pull requests through `glab` and `gh`; and, once a
day, GitHub for a newer Trayward:

**A newer version** shows in the flyout, the tooltip and the menu, and once in a notification, whose
click opens its page on GitHub. Nothing is downloaded or installed: that stays with your package
manager or the package on that page. **Skip this version** hides it until a newer one is out (the
menu still has it). After an update, quit
Trayward from its menu and start it again: the one that runs stays the old one until then (on GNOME, log
out and in for a new extension). **Check for updates** on the General page switches the check off and says how it
stands; **Check now** asks at once.

**Behind a proxy**, Trayward goes through the one your environment names, as curl and Claude Code
do: `https_proxy` (or `HTTPS_PROXY`) for HTTPS, `http_proxy` for a push service over plain HTTP,
`all_proxy` for both, and `no_proxy` for the hosts reached without one (names, addresses and
ranges such as `192.168.0.0/16`). Only an `http://` proxy
(HTTPS goes through it in a tunnel, so it sees only the host's name); a user and password in its
address go to it as its login and are never shown. Each exchange has a minute at most. Unlike
Windows, Trayward doesn't check whether a server's certificate was revoked: OpenSSL doesn't ask
the authorities' revocation lists by itself.

### Notifications and sounds

Each kind of notification (a session needs you, one is done, a cache runs out) has a sound of its
own: your desktop's from its sound theme (the default), none, one of Trayward's own (the same three
as on Windows, at the volume you pick) or a sound file of yours. The button next to it shows a
notification with that sound. Your desktop plays them: whether it does, and how loud, is also up to
its own sound settings. A file that's gone plays the desktop's sound instead.

On GNOME, **Where they show** says how they look: as GNOME's own notifications (the default), or
**Next to Trayward**, as a bubble under its part of the top bar, as on Windows. Trayward's GNOME
Shell extension draws it. It shows for six seconds (longer while you point at it); a click switches
to the session or opens the request, a right click closes it. Of several sessions at
once, the most urgent shows. A bubble isn't kept in GNOME's list of notifications. With Do Not Disturb on, something in full screen, the flyout open or without the
extension, GNOME's own notification comes instead.

### The Welcome window

On its first start, and once after an update that brought something new to it, Trayward opens its Welcome
window, as on Windows: what it does, which AI coding agents it found on your PC, a switch for
each of them (with its **hooks** where it's used and switched on), and the settings
worth a look on day one: **Start at login**, **Notifications**, **Sounds** and **Language**. They're the same settings as on the General page, and
nothing is switched on unless you click it. **Get started** closes the window, **All settings** goes
on to the settings. **Show** under Welcome on the General page opens it again, and so does
`trayward --welcome` on start (with `--demo` too). It needs `trayward-gtk`, as every window does.

## Uninstall

1. In the menu, turn **Claude Code hooks** off (removes them from `~/.claude/settings.json`)
   and **Start at login** off (removes `~/.config/autostart/trayward.desktop`); in the settings
   **Codex hooks** off, if you use them (removes them from `~/.codex/hooks.json`).
2. Quit Trayward from its menu and remove it (removed before step 1, Claude Code's hooks still name
   it: delete the entries with `trayward-hook` in `~/.claude/settings.json`):

   ```sh
   sudo dnf remove trayward trayward-gnome-shell-extension      # Fedora
   sudo apt remove trayward gnome-shell-extension-trayward      # Debian, Ubuntu
   sudo pacman -R trayward trayward-gnome-shell-extension       # Arch
   ```

   Installed with `install.sh`, delete what it listed under its prefix: `bin/trayward`,
   `bin/trayward-gtk`, `share/applications/io.github.thedelta.Trayward*.desktop`,
   `share/metainfo/io.github.thedelta.Trayward.metainfo.xml`, the icon
   `share/icons/hicolor/scalable/apps/io.github.thedelta.Trayward.svg`, `share/licenses/trayward`
   and the extension's folder `share/gnome-shell/extensions/trayward@thedelta.github.io`.

3. Optionally delete `~/.config/trayward` and `~/.local/share/trayward` (if you used the web
   companion, first **Forget everything** on its page, and remove its certificate from your
   phones). The secrets stay in your keyring until you remove them: the items named
   "Trayward: …" in Passwords and Keys (Seahorse) or KWallet, or all at once with
   `secret-tool clear application io.github.thedelta.Trayward`.
4. If you used MQTT: delete the Trayward device in Home Assistant. Its last state stays on the
   broker (retained, under `trayward/`) until you clear it there.

## What's not there yet

- **Package repositories** (COPR, the AUR, an apt repository), so updates come with the
  system's, and packages for ARM.
- **Typing from the phone** into a session in another terminal than tmux, GNU screen, kitty and
  WezTerm (GNOME Terminal, Konsole, Alacritty, zellij…): they take no keys from outside, or not
  into one pane Trayward can name.
- **The log file** (Settings → About → Log on Windows), and an About page.
- **In GNOME's flyout:** collapsing sections to one line, and the wide one with two columns.
- **In the list:** hiding a session, pinning one, and marking one as seen without switching to it.
- **Settings** Windows has and Linux doesn't: switching **Session details** off, the weekly bar's
  **Budgets** style, the system monitor's graphs, merge requests in bubbles only.

What comes when is in the [roadmap](../ROADMAP.md).
