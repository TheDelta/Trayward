# Roadmap

What's planned for Trayward, what waits for later and what still needs a look. Nothing here is a
promise or has a date. Ideas are welcome: open a
[feature request](https://github.com/TheDelta/Trayward/issues/new?template=feature_request.yaml)
or start a discussion.

What's done is in [CHANGELOG.md](CHANGELOG.md); what Trayward can't do on purpose or for now is
under "Known limitations" in [AGENTS.md](AGENTS.md).

## Next

- **The web companion on real phones:** pairing from the QR code, installing the CA certificate
  and the page on Android (Chrome) and iOS (Safari): the certificate steps as the phones' settings
  name them today, how the page looks at their sizes, and how the event streams fare when the phone
  sleeps or changes networks.
- **Drop the katex override** in `package.json` (`katex@<0.18.2`) once markdownlint brings
  katex 0.18.2 or newer itself: it comes through `micromark-extension-math`, which still asks for
  katex `^0.16.0`, and 0.16 has no fixed release.

## Later

- **Code signing:** a signed exe, so SmartScreen doesn't warn and Smart App Control doesn't block
  it.
- **More providers:** more AI coding agents, such as Gemini CLI (see "Providers and platforms" in
  [AGENTS.md](AGENTS.md)).
- **Other operating systems:** the logic is in its own crate (`core/`), and what it needs from the
  system goes through `core/src/os/`. Linux has a preview (`linux/`, docs/linux.md): a tray icon
  (StatusNotifierItem) that KDE Plasma, Cinnamon, Xfce, Budgie, Waybar and Ubuntu's GNOME show as
  they come, and other GNOME with the AppIndicator extension. Next for Linux, each its own step:
  - hooks: the hook mode delivers over a Unix socket in `$XDG_RUNTIME_DIR` instead of
    `WM_COPYDATA`, and the Linux app installs the hooks as the Windows app does, so sessions'
    states come as they change.
  - more of the Windows app's logic without windows moves into the core (the week's summary, away
    mode, MQTT, the sounds' timing), a part at a time, so the Linux app gets them by calling it. Then one
    reader of `/proc/<pid>/stat`: `os/linux/` and `registry.rs` (WSL's sessions) each parse it, and
    they differ on a process that ended but wasn't waited for (a zombie); and the rules for paths
    (case, separators) in one `os` helper, which `vscode.rs` now branches on in four places.
  - switching to a session: by its window where the desktop lets a program bring one to the
    front (X11: Mint, Xfce; KDE's KWin over D-Bus; GNOME through the extension below), else its
    VS Code window (`code <folder>`, as today).
  - a GNOME Shell extension for GNOME without the AppIndicator extension (Fedora, Debian, Arch):
    the bars in the top bar and the menu, from the same status; it can also find and raise a
    session's window. It is JavaScript, an exception to "one native exe" that has to be written
    down; it lists the Shell versions it runs on.
  - the windows a menu can't hold (settings, statistics, the live view, pairing a phone) are a GTK4
    app in Rust with libadwaita, GNOME's own look, which the menu opens: it shares the core, runs on
    any desktop, and doesn't depend on the Shell's JavaScript, which changes with every GNOME
    release. The crates (gtk4, libadwaita) are MIT; the exception is written down with the
    extension's.
  - certificates, secrets (the Secret Service: GNOME Keyring, KWallet, KeePassXC) and the PC's
    addresses, for the web companion and the tokens for `glab` and `gh`; a phone typing into and
    answering sessions in tmux, with the web companion's tmux code (Fedora's kernel turns off
    TIOCSTI, so a terminal can't be typed into otherwise), to be extended later.
  - packages: `.deb` and `.rpm` from one recipe through the openSUSE Build Service (Ubuntu, Debian,
    Mint, Fedora, openSUSE), Fedora's COPR, the AUR, and a plain archive for the rest (immutable
    systems); built per release, since OpenSSL's major version differs between them (Fedora 45 has
    4, Ubuntu and Debian 3); x86-64 and ARM64. Not Flatpak: its sandbox would stand between
    Trayward and the agents' files and tools.
  - macOS afterwards: a menu bar item, Claude Code's login from the Keychain, a signed and notarized
    app; the drawing behind an interface the flyout, settings and statistics windows can share.
- **More languages** than English and German.
- **Limit resets:** when claude.ai offers limit resets (a weekly or a Fable reset), show how many
  ("2× resets") after Weekly in the flyout, opening the usage page. Waits for the usage endpoint
  to report them: today it doesn't. Only when resets are there, never as a button that's always
  shown.
- **Codex and Copilot sessions:** jump to them like to Claude Code's, and a live view of them.
- **Live view:** a subagent's own steps under its call (its transcript is a file of its own).
- **Sending and answering from the phone for Codex and Copilot sessions**, once they have a live
  view.
- **A passkey in place of the PIN** (the phone's fingerprint or face, WebAuthn): browsers allow one
  only on a domain name, never on an address, so it needs a host name for the PC first (a DNS name
  the user sets, and the certificate for it; Chrome refuses `.local` names).
- **An image from the phone** into a session's prompt: an upload (size and type checked, kept in
  Trayward's own folder and deleted after) whose path is typed as Claude Code takes an image's path,
  WSL's path in WSL. A new way in from the network: a switch of its own on the PC (off by default,
  as answering has), with what it allows and its limits said there (types, size, where the file
  goes and when it's deleted), and the PIN, like a text.
- **The web companion, more:** notifications on the phone while the page is closed (Web Push needs a service worker and a push
  service: against "nothing else on the network"); live views of Codex and Copilot sessions; sending
  only what changed in a live view instead of the whole feed.
- **Clippy's `indexing_slicing`:** text is no longer cut by position (`string_slice` is on) and no
  list is cut by a range. About 100 places still take a list's item by its number (the week's seven
  days, the logo's path numbers, a click's place among the clickable areas); each was read and
  can't be out of range. The lint that would keep it so also flags every nested JSON lookup by name
  (about 70; a missing name gives null, never a panic), so those would have to be rewritten first.
- **A week's own page:** a week in the statistics' Weeks list that opens the overview of that
  week (the overview knows today, the last 7 or 30 days and all time, no other range).
- **Memory:** idle use is about 15 to 22 MB private; Windows' software renderer keeps about 12 MB
  more after the flyout was open. Worth a look only if it matters to someone.
- **Accessibility, the rest** (nice to have; the windows work with the keyboard, contrast themes
  and screen readers already):
  - the settings' text fields have no name for screen readers (their drawn labels aren't linked
    to them);
  - the flyout can't be opened from the keyboard, only used once it's open;
  - tooltips and the settings' help boxes show on mouse hover only, not for the keyboard focus;
  - text that can't be clicked (numbers, card descriptions) isn't its own element for screen
    readers (descriptions reach them as the help text of their controls);
  - notification bubbles aren't announced to screen readers.

## To investigate

Parts that are tested in code but haven't been seen working for real yet.

- **Other taskbar sizes:** a taskbar that isn't the usual height (smaller taskbar buttons, tablet
  mode, tools that resize it) or width (at the left or right): whether the widget's rows, dots
  and texts still fit and sit in the middle.
- **Room on the taskbar without the Widgets button:** placed by the tray, the widget can cover app
  buttons when the taskbar is full. Only Position "Widgets" keeps room for it, and that needs
  Windows' Widgets button. Windows has no API that reserves taskbar space for another app, so a
  better way is still to be found.
- **A PC without Claude Code** (no `~/.claude`), with only Codex or Copilot.
- **The live view with a real session:** how fast entries come (Windows' folder notifications for a
  file that's appended to), a session in WSL, and the notification texts Claude Code sends.
- **Codex CLI, Copilot and other agents:** Trayward has only been used with Claude Code so far;
  Codex's and Copilot's limits, sessions and statistics are only tested in code. Among them:
  Copilot's 2-second pause that ends a turn (on an answer with several turns) and its tool names
  other than `powershell` and `ask_user` in the statistics.
- **Other Claude plans:** only tried with Pro and Ultra so far. Max, Team and Enterprise may show
  their limits differently.
- **The usage endpoint's new fields** (`limits`, `weekly_scoped_shares`, `spend`, and the
  code-named ones that are still empty): whether one of them starts carrying the limit resets.

Found by reading the code, not seen happen:

- **Switching to a session in VS Code** sends the session's address once VS Code is in front. With
  several windows of one VS Code, that can be another window than the session's, when the right one
  takes long to come up.
- **Codex thinking without writing** for more than 15 seconds shows as idle until it writes again.
- **A session whose prompt cache lasts 5 minutes** (not the hour Claude Code asks for on a
  subscription): the warning that its cache runs out comes at 10 minutes left, so right after
  "is done". Whether Claude Code still writes such caches, and what the warning should do then.
- **A WSL session whose list file can't be read for a moment** is dropped and found again two
  seconds later; a "done" that fell into that moment isn't announced.
- **Merge requests on a GitLab reached by `http://`** are listed but don't open: links are only
  opened when they are `https://`.
