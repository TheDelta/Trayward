# Roadmap

What's planned for Trayward, what waits for later and what still needs a look. Nothing here is a
promise or has a date. Ideas are welcome: open a
[feature request](https://github.com/TheDelta/Trayward/issues/new?template=feature_request.yaml)
or start a discussion.

What's done is in [CHANGELOG.md](CHANGELOG.md); what Trayward can't do on purpose or for now is
under "Known limitations" in [AGENTS.md](AGENTS.md).

## Next

- **Codex's newest parts with real sessions:** the hooks (trusted with `/hooks`; an approval you're
  asked for shows as needing you, one that Codex's own reviewer answers doesn't), the prompt cache's
  half hour, and the live view.
- **The web companion on real phones:** pairing from the QR code, installing the CA certificate
  and the page on Android (Chrome) and iOS (Safari): the certificate steps as the phones' settings
  name them today, how the page looks at their sizes, and how the event streams fare when the phone
  sleeps or changes networks. Also whether what was picked on the page (filter, order, alerts) is
  still there the next time, in the installed app too.

## Later

- **CI runners and pipelines on Linux:** the Linux app starts the add-on `trayward-ci` as on Windows
  (`core/src/addon.rs` has the logic), and the packages bring it along.
- **The log on Linux:** the core's (`log.rs`) is there; the Linux app would start it and get the
  setting on its General page.
- **Code signing:** a signed exe, so SmartScreen doesn't warn and Smart App Control doesn't block
  it.
- **Published packages**, so Trayward installs and updates with the system's own tools (each
  needs an account of the maintainer's):
  - **Windows:** winget (a manifest in Microsoft's winget repository for each release, the exe as a
    portable package), a Scoop manifest, perhaps the Microsoft Store. Easier with a signed exe
    (above): unsigned, package managers' scanners and SmartScreen warn.
  - **Linux:** a COPR project (Fedora) and the AUR's package (Arch) from the recipes in
    `packaging/` (tried by hand; each release attaches the `.rpm` for Fedora 45 and the `.deb` for
    Ubuntu 24.04 and newer and Debian 13 that CI builds, `linux-packages.yaml`), with the release
    tarball's checksum in the PKGBUILD; `.deb`s through the openSUSE Build Service or an apt
    repository (its builds have no network: the crates vendored, without the Windows ones);
    Trayward's GNOME Shell extension on extensions.gnome.org; ARM64 builds and a plain archive for
    immutable systems. Built per release, since OpenSSL's major version differs between them
    (Fedora 45 has 4, Ubuntu and Debian 3). Not Flatpak: its sandbox would stand between Trayward
    and the agents' files and tools.
- **More providers:** more AI coding agents, such as Gemini CLI (see "Providers and platforms" in
  [AGENTS.md](AGENTS.md)).
- **Other operating systems:** the logic is in its own crate (`core/`), and what it needs from the
  system goes through `core/src/os/`. Linux is experimental (`linux/`, docs/linux.md): a tray icon
  (StatusNotifierItem) that KDE Plasma, Cinnamon, Xfce, Budgie, Waybar and Ubuntu's GNOME show as
  they come, Trayward's own GNOME Shell extension, and the settings and statistics windows and
  the live view in GTK 4 and libadwaita. Next for Linux, each its own step:
  - out of experimental, once it has been used every day on real desktops (GNOME, KDE Plasma)
    for a while (what still needs a look is under To investigate).
  - the GNOME Shell extension tried on the Shell versions it lists besides 51.
  - a phone typing into sessions in other terminals than tmux, GNU screen, kitty and WezTerm
    (which work): the others take no keys from outside (Fedora's kernel turns off TIOCSTI);
    zellij's actions reach only the pane in focus, so it waits for a way to name one. To evaluate: a
    start command (`trayward run claude`) that runs the agent in a terminal of its own inside any
    other and passes keys on. It would stand between the user and every session started so, so it
    needs a look at its risks first (a crash that takes the session along, what else could type).
  - published packages (see Published packages, above).
  - macOS afterwards: a menu bar item, Claude Code's login from the Keychain, a signed and notarized
    app; the drawing behind an interface the flyout, settings and statistics windows can share.
- **More languages** than English and German.
- **Drop the katex override** in `package.json`: katex before 0.18.2 has a known vulnerability, and
  `micromark-extension-math` (through markdownlint, only used for checking the docs) still asks for
  `^0.16.0`. Waits for a release of it that takes a newer one (January 2027: none; npm audit
  reports it again without the override).
- **Limit resets:** when claude.ai offers limit resets (a weekly or a Fable reset), show how many
  ("2× resets") after Weekly in the flyout, opening the usage page. Waits for the usage endpoint
  to report them: today it doesn't. Only when resets are there, never as a button that's always
  shown.
- **Copilot sessions:** a live view of them, and jumping to them like to Claude Code's.
- **Live view:** a subagent's own steps under its call (its transcript is a file of its own).
- **Sending and answering from the phone for Codex and Copilot sessions** (Copilot's need a live
  view first).
- **A passkey in place of the PIN** (the phone's fingerprint or face, WebAuthn): browsers allow one
  only on a domain name, never on an address, so it needs a host name for the PC first (a DNS name
  the user sets, and the certificate for it; Chrome refuses `.local` names).
- **An image from the phone** into a session's prompt: an upload (size and type checked, kept in
  Trayward's own folder and deleted after) whose path is typed as Claude Code takes an image's path,
  WSL's path in WSL. A new way in from the network: a switch of its own on the PC (off by default,
  as answering has), with what it allows and its limits said there (types, size, where the file
  goes and when it's deleted), and the PIN, like a text.
- **The web companion, more:** notifications on the phone while the page is closed (Web Push needs a service worker and a push
  service: against "nothing else on the network"); live views of Copilot's sessions; sending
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
- **Linux on a real desktop:** so far it was tried in code and on desktops run for testing (GNOME
  Shell 51 without a screen, KWin on Wayland, X11 in Xvfb), not on a PC in daily use. To look at
  there: the GNOME extension's menu and switching to sessions, two live views open at once and
  scrolling in them, the settings' help opening the browser, a locked keyring (after an
  automatic login), a proxy, a notification whose text has `<` or `&`, Claude Code in GNU screen,
  kitty and WezTerm typed into from a phone, a package update while Trayward runs (the hooks and
  Start at login stay on), and KDE Plasma on Wayland, whose idle time Trayward can't read.
- **The live view with a real session:** how fast entries come (Windows' folder notifications for a
  file that's appended to), a session in WSL, and the notification texts Claude Code sends.
- **Copilot and other agents:** Trayward has only been used with Claude Code and Codex CLI so far;
  Copilot's limit, sessions and statistics are only tested in code. Among them:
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
- **A session whose prompt cache lasts 5 minutes** (not the hour Claude Code asks for on a
  subscription): the warning that its cache runs out comes at 10 minutes left, so right after
  "is done". Whether Claude Code still writes such caches, and what the warning should do then.
- **A WSL session whose list file can't be read for a moment** is dropped and found again two
  seconds later; a "done" that fell into that moment isn't announced.
- **Merge requests on a GitLab reached by `http://`** are listed but don't open: links are only
  opened when they are `https://`.
