#!/bin/sh
# Builds Trayward's .deb packages for Debian, Ubuntu and Mint on the system it runs on (each
# release links its own OpenSSL and GTK): `trayward` (the tray and the windows) and
# `gnome-shell-extension-trayward`. Needs Rust 1.85 or newer (rustup's, where the release's own
# is older: Ubuntu 24.04), dpkg-dev, and the headers docs/linux.md lists.
#
#   packaging/deb/build-deb.sh            # the packages in target/deb/
#   sudo apt install ./target/deb/*.deb
set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
# A release candidate as Debian writes it: 1.0.0~rc.1 comes before 1.0.0
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1 | sed 's/-/~/')
arch=$(dpkg --print-architecture)
out=target/deb
stage=target/deb/stage

cargo build --release --locked -p trayward-linux --features gtk
python3 scripts/licenses.py --linux --out THIRD-PARTY-LICENSES.txt
rm -rf "$stage" && mkdir -p "$stage"

# The tray and the windows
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
cat > "$app/DEBIAN/control" <<CONTROL
Package: trayward
Version: $version
Architecture: $arch
Maintainer: Trayward <https://github.com/TheDelta/Trayward/issues>
Installed-Size: $size
Depends: $depends, hicolor-icon-theme, libsqlite3-0
Recommends: gnome-shell-extension-trayward | gnome-shell-extension-appindicator, libx11-6
Section: utils
Priority: optional
Homepage: https://github.com/TheDelta/Trayward
Description: Your AI coding agents' usage limits and sessions in the tray
 Trayward shows how much of Claude Code's 5-hour and weekly limits you've used, as two bars in
 the tray, and your sessions with their state: working, needing you, done. It notifies you when
 a session needs you or is done, and before a limit runs out.
CONTROL

# The GNOME Shell extension
ext="$stage/debian/gnome-shell-extension-trayward"
uuid=trayward@thedelta.github.io
for f in metadata.json extension.js status.js stylesheet.css; do
  install -Dm644 "gnome-shell/$uuid/$f" "$ext/usr/share/gnome-shell/extensions/$uuid/$f"
done
install -Dm644 LICENSE "$ext/usr/share/doc/gnome-shell-extension-trayward/copyright"
mkdir -p "$ext/DEBIAN"
cat > "$ext/DEBIAN/control" <<CONTROL
Package: gnome-shell-extension-trayward
Version: $version
Architecture: all
Maintainer: Trayward <https://github.com/TheDelta/Trayward/issues>
Depends: trayward (= $version), gnome-shell (>= 46)
Section: gnome
Priority: optional
Homepage: https://github.com/TheDelta/Trayward
Description: Trayward in GNOME's top bar
 Trayward's limits and sessions in GNOME's top bar, and switching to a session's window on GNOME
 under Wayland. Turn it on in the Extensions app after logging in again.
CONTROL

mkdir -p "$out"
dpkg-deb --root-owner-group --build "$app" "$out/trayward_${version}_$arch.deb"
dpkg-deb --root-owner-group --build "$ext" "$out/gnome-shell-extension-trayward_${version}_all.deb"
rm -rf "$stage"
