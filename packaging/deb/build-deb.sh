#!/bin/sh
# Builds Trayward's .deb packages for Debian, Ubuntu and Mint on the system it runs on (each
# release links its own OpenSSL and GTK): `trayward` (the tray and the windows) and
# `gnome-shell-extension-trayward`. Needs Rust 1.92 or newer (gtk4's): rustup's on Ubuntu 24.04
# and Debian 13, whose own is older; dpkg-dev, and the headers docs/linux.md lists.
#
#   packaging/deb/build-deb.sh            # the packages in target/deb/
#   sudo apt install ./target/deb/*.deb
set -eu

# Colour only on a terminal, and not with NO_COLOR (https://no-color.org).
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  green=$(printf '\033[32m') dim=$(printf '\033[2m') bold=$(printf '\033[1m') off=$(printf '\033[0m')
else
  green='' dim='' bold='' off=''
fi
# A finished step, and how long it took
started=$(date +%s)
done_step() {
  now=$(date +%s)
  printf '%s✓%s %s %s%ss%s\n' "$green" "$off" "$1" "$dim" "$((now - started))" "$off"
  started=$now
}

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
# A release candidate as Debian writes it: 1.0.0~rc.1 comes before 1.0.0
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1 | sed 's/-/~/')
arch=$(dpkg --print-architecture)
out=target/deb
stage=target/deb/stage
printf '📦 Trayward %s%s%s for %s, into %s\n' "$bold" "$version" "$off" "$arch" "$out"

cargo build --release --locked -p trayward-linux --features gtk
done_step "built the tray and the windows"
python3 scripts/licenses.py --linux --out THIRD-PARTY-LICENSES.txt
done_step "the crates' licenses"
rm -rf "$stage" && mkdir -p "$stage"

# The tray and the windows (no pipe after install.sh: sh has no pipefail, a failure would pass)
app="$stage/debian/trayward"
sh packaging/linux/install.sh --destdir "$app" --prefix /usr --no-extension
mv "$app/usr/share/licenses" "$app/usr/share/doc"
mv "$app/usr/share/doc/trayward/LICENSE" "$app/usr/share/doc/trayward/copyright"
# The libraries the programs link, as this release's packages
touch "$stage/debian/control"
depends=$(cd "$stage" && dpkg-shlibdeps -O debian/trayward/usr/bin/trayward debian/trayward/usr/bin/trayward-gtk |
  sed -n 's/^shlibs:Depends=//p')
size=$(du -sk "$app/usr" | cut -f1)
mkdir -p "$app/DEBIAN"
# Recommends: what Trayward loads when it's there (libX11 for switching windows on X11) and opens
# links with (xdg-open); apt installs these by default. The GNOME Shell extension is only a
# suggestion: as a recommendation apt would take GNOME's AppIndicator extension instead where
# Trayward's isn't in a repository, and with it GNOME Shell onto every other desktop.
cat > "$app/DEBIAN/control" <<CONTROL
Package: trayward
Version: $version
Architecture: $arch
Maintainer: Trayward <https://github.com/TheDelta/Trayward/issues>
Installed-Size: $size
Depends: $depends, hicolor-icon-theme, libsqlite3-0
Recommends: libx11-6, xdg-utils
Suggests: gnome-shell-extension-trayward
Section: utils
Priority: optional
Homepage: https://github.com/TheDelta/Trayward
Description: Your AI coding agents' usage limits and sessions in the tray
 Trayward shows how much of Claude Code's 5-hour and weekly limits you've used, as two bars in
 the tray, and your sessions with their state: working, needing you, done. It notifies you when
 a session needs you or is done, and before a limit runs out.
CONTROL
done_step "trayward's files"

# The GNOME Shell extension
ext="$stage/debian/gnome-shell-extension-trayward"
sh packaging/linux/install.sh --destdir "$ext" --prefix /usr --only-extension
install -Dm644 LICENSE "$ext/usr/share/doc/gnome-shell-extension-trayward/copyright"
mkdir -p "$ext/DEBIAN"
cat > "$ext/DEBIAN/control" <<CONTROL
Package: gnome-shell-extension-trayward
Version: $version
Architecture: all
Maintainer: Trayward <https://github.com/TheDelta/Trayward/issues>
Depends: trayward (= $version), gnome-shell (>= 46)
Enhances: trayward
Section: gnome
Priority: optional
Homepage: https://github.com/TheDelta/Trayward
Description: Trayward in GNOME's top bar
 Trayward's limits and sessions in GNOME's top bar, and switching to a session's window on GNOME
 under Wayland. Turn it on in the Extensions app after logging in again.
CONTROL
done_step "the extension's files"

mkdir -p "$out"
debs="$out/trayward_${version}_$arch.deb $out/gnome-shell-extension-trayward_${version}_all.deb"
dpkg-deb --root-owner-group --build "$app" "$out/trayward_${version}_$arch.deb" >/dev/null
dpkg-deb --root-owner-group --build "$ext" "$out/gnome-shell-extension-trayward_${version}_all.deb" >/dev/null
rm -rf "$stage"
done_step "packed"

printf '%s✅ 2 packages in %s:%s\n' "$green" "$out" "$off"
for p in $debs; do
  printf '  %s  %s%s%s\n' "$(basename "$p")" "$dim" "$(du -h "$p" | cut -f1)" "$off"
done
printf '%sInstall both (on GNOME; elsewhere the first alone):  sudo apt install ./%s ./%s%s\n' \
  "$bold" "$out/trayward_${version}_$arch.deb" "$out/gnome-shell-extension-trayward_${version}_all.deb" "$off"
