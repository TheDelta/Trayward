#!/bin/sh
# Installs Trayward on Linux from a release build: the tray (`trayward`), the windows
# (`trayward-gtk`, when built), its launcher, AppStream metadata and icon, and the GNOME Shell
# extension. The packages (packaging/rpm, packaging/arch) run it; by hand:
#
#   cargo build --release --locked -p trayward-linux --features gtk
#   sudo packaging/linux/install.sh                   # into /usr/local
#   packaging/linux/install.sh --prefix ~/.local      # for you alone
#
# Options: --prefix DIR (default /usr/local), --destdir DIR (a package's staging folder),
# --target DIR (cargo's output, default target/release), --no-extension.
set -eu

prefix=/usr/local
destdir=
target=target/release
extension=yes
while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) prefix=$2; shift 2 ;;
    --destdir) destdir=$2; shift 2 ;;
    --target) target=$2; shift 2 ;;
    --no-extension) extension=no; shift ;;
    *) echo "install.sh: unknown option $1" >&2; exit 2 ;;
  esac
done

# The repository's root, wherever this is started from.
root=$(cd "$(dirname "$0")/../.." && pwd)
id=io.github.thedelta.Trayward
uuid=trayward@thedelta.github.io
to="$destdir$prefix"

# cargo's folder, given as it is or under the root
case "$target" in /*) built=$target ;; *) built="$root/$target" ;; esac
if [ ! -x "$built/trayward-linux" ]; then
  echo "install.sh: no build in $built: cargo build --release --locked -p trayward-linux --features gtk" >&2
  exit 1
fi

install -Dm755 "$built/trayward-linux" "$to/bin/trayward"
if [ -x "$built/trayward-gtk" ]; then
  install -Dm755 "$built/trayward-gtk" "$to/bin/trayward-gtk"
  # The windows' own entry, not in the app menu: their icon and name in the dash and Alt+Tab
  install -Dm644 "$root/packaging/linux/$id.Windows.desktop" "$to/share/applications/$id.Windows.desktop"
fi
install -Dm644 "$root/packaging/linux/$id.desktop" "$to/share/applications/$id.desktop"
install -Dm644 "$root/packaging/linux/$id.metainfo.xml" "$to/share/metainfo/$id.metainfo.xml"
install -Dm644 "$root/assets/web/icon.svg" "$to/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 "$root/LICENSE" "$to/share/licenses/trayward/LICENSE"
# The crates' licenses, when the recipe wrote them (scripts/licenses.py --linux)
if [ -f "$root/THIRD-PARTY-LICENSES.txt" ]; then
  install -Dm644 "$root/THIRD-PARTY-LICENSES.txt" "$to/share/licenses/trayward/THIRD-PARTY-LICENSES.txt"
fi
if [ "$extension" = yes ]; then
  for f in metadata.json extension.js status.js stylesheet.css; do
    install -Dm644 "$root/gnome-shell/$uuid/$f" "$to/share/gnome-shell/extensions/$uuid/$f"
  done
fi
echo "Installed Trayward into $to"
