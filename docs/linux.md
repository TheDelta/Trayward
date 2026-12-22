# Trayward on Linux (preview)

Trayward on Linux is a tray icon: the two limits as bars (5-hour above, weekly below), their
numbers next to it where the tray shows text, and a menu with the limits, your sessions and
a few settings. It's a preview. It reads the same files as on Windows, but many of the
Windows app's features aren't there yet (see [What's not there yet](#whats-not-there-yet)).

## Where it shows

The icon is a StatusNotifierItem, the tray icon most Linux desktops show:

- **KDE Plasma** (Kubuntu, Fedora KDE, openSUSE, most Arch-based setups, SteamOS),
  **Cinnamon** (Linux Mint), **Xfce**, **Budgie**, **MATE** with its tray, and **Waybar**
  (sway, Hyprland): as they come.
- **Ubuntu's GNOME**: as it comes (Ubuntu turns on its AppIndicator extension).
- **GNOME as it comes elsewhere** (Fedora Workstation, Debian, Arch): needs the AppIndicator
  extension, which shows tray icons in the top bar. On Fedora:

  ```sh
  sudo dnf install gnome-shell-extension-appindicator
  ```

  Then log out and in once, and turn on "AppIndicator and KStatusNotifierItem Support" in the
  Extensions app. A GNOME Shell extension of Trayward's own is on the
  [roadmap](../ROADMAP.md).

On GNOME (with the extension) the numbers show next to the icon too: `42% 60%`.

## Build and run

There are no packages yet: build it from source. You need Rust 1.85 or newer
([rustup](https://rustup.rs/)) and the headers of OpenSSL and D-Bus:

```sh
# Fedora
sudo dnf install gcc pkgconf-pkg-config openssl-devel dbus-devel
# Debian, Ubuntu, Mint
sudo apt install build-essential pkg-config libssl-dev libdbus-1-dev
# Arch
sudo pacman -S base-devel openssl dbus

git clone https://github.com/TheDelta/Trayward.git
cd Trayward
cargo build --release -p trayward-linux
install -Dm755 target/release/trayward-linux ~/.local/bin/trayward
trayward
```

Run it from a terminal the first time: if no tray is there yet, it says so (and shows the
icon as soon as one comes). `trayward --demo` shows made-up data and reads nothing of yours.
Quit it from its menu, or with Ctrl+C in the terminal: either way it saves what it keeps.

Turn on **Start at login** in its menu to keep it: that writes
`~/.config/autostart/trayward.desktop`, which every desktop starts at login.

## What it shows

- **The limits**: how much of the 5-hour and the weekly limit is used, and when each resets
  (Fable's too, on plans that have it). The usage is asked for every two minutes, as on
  Windows, and less often while the server says it's busy.
- **Your sessions**: Claude Code's sessions running on this PC, with their state (working,
  needs you, done, idle) and what they're about. Those that need you come first (KDE also
  shows the icon while one does, when it's hidden). Opening the menu counts as having seen
  the ones that are done. A session in VS Code opens its window when you click it (on GNOME
  under Wayland, VS Code may only say it's ready instead of coming to the front).
- **Notifications** when a session needs you or is done, when a limit gets close (weekly at
  80 % and 95 %, the 5-hour one at 90 %, and when the week's pace would use it up early),
  and when a nearly used-up limit is free again. Turn them off in the menu.
- **Claude Code hooks** (instant feedback), a switch in the menu: adds hooks to Claude Code's settings
  (`~/.claude/settings.json`) that run `trayward trayward-hook`, so a session shows as working,
  needing you or done the moment it does, as on Windows. Without them the states come from
  Claude Code's session lists, a little later. Switching it off removes exactly these entries.
  Sessions already open pick the hooks up when they start again. The hooks name the program as it
  runs (`~/.local/bin/trayward`): if you move it, start it once from the new place and it updates
  them. It needs the login's runtime folder (`$XDG_RUNTIME_DIR`), which every desktop session has;
  without it the switch isn't in the menu.

The menu's settings are kept in `~/.config/trayward/settings.json`, the rest (the usage's
history for the forecast, the sessions, the warnings given) in
`~/.local/share/trayward/state.json`. Nothing goes anywhere but to Anthropic's usage API, as on
Windows.

## What's not there yet

- **Switching to a session in a terminal**, and the windows of the Windows app: settings,
  statistics, the live view, the web companion's pairing (a GTK4 app is planned).
- **Codex and Copilot**, MQTT, away mode, merge requests, the GPG timer, the system monitor.
- **Packages** (`.deb`, `.rpm`, the AUR) and builds for ARM.

What comes when is in the [roadmap](../ROADMAP.md).
