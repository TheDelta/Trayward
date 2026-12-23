#!/bin/sh
# Installs Trayward on Linux from a release build: the tray (`trayward`), the windows
# (`trayward-gtk`, when built), its launcher, AppStream metadata and icon, and the GNOME Shell
# extension. The packages (packaging/rpm, packaging/arch, packaging/deb) run it; by hand:
#
#   cargo build --release --locked -p trayward-linux --features gtk
#   sudo packaging/linux/install.sh                   # into /usr/local
#   packaging/linux/install.sh --prefix ~/.local      # for you alone
#
# Options: --prefix DIR (default /usr/local), --destdir DIR (a package's staging folder),
# --target DIR (cargo's output, default target/release), --no-extension, --only-extension (the
# GNOME Shell extension's files alone, for its own package: the one list of them is here).
set -eu

prefix=/usr/local
destdir=
target=target/release
extension=yes
app=yes
while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) prefix=$2; shift 2 ;;
    --destdir) destdir=$2; shift 2 ;;
    --target) target=$2; shift 2 ;;
    --no-extension) extension=no; shift ;;
    --only-extension) app=no; shift ;;
    *) echo "install.sh: unknown option $1" >&2; exit 2 ;;
  esac
done

# Colour only on a terminal, and not with NO_COLOR (https://no-color.org).
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  green=$(printf '\033[32m') dim=$(printf '\033[2m') bold=$(printf '\033[1m') off=$(printf '\033[0m')
else
  green='' dim='' bold='' off=''
fi
if [ -t 2 ] && [ -z "${NO_COLOR:-}" ]; then red=$(printf '\033[31m') red_off=$(printf '\033[0m'); else red='' red_off=''; fi
fail() {
  printf '%s✗ install.sh: %s%s\n' "$red" "$1" "$red_off" >&2
  exit 1
}

# The repository's root, wherever this is started from.
root=$(cd "$(dirname "$0")/../.." && pwd)
id=io.github.thedelta.Trayward
uuid=trayward@thedelta.github.io
to="$destdir$prefix"
count=0

# install -Dm<mode> <from> <to>, with a line saying where it went (without the staging folder)
put() {
  mode=$1 from=$2 into=$3
  install -Dm"$mode" "$from" "$into"
  count=$((count + 1))
  printf '  %s✓%s %s\n' "$green" "$off" "${into#"$destdir"}"
}

printf '📦 Trayward → %s%s%s\n' "$bold" "$to" "$off"

if [ "$app" = yes ]; then
  # cargo's folder, given as it is or under the root
  case "$target" in /*) built=$target ;; *) built="$root/$target" ;; esac
  [ -x "$built/trayward-linux" ] ||
    fail "no build in $built: run cargo build --release --locked -p trayward-linux --features gtk first"

  put 755 "$built/trayward-linux" "$to/bin/trayward"
  if [ -x "$built/trayward-gtk" ]; then
    put 755 "$built/trayward-gtk" "$to/bin/trayward-gtk"
    # The windows' own entry, not in the app menu: their icon and name in the dash and Alt+Tab
    put 644 "$root/packaging/linux/$id.Windows.desktop" "$to/share/applications/$id.Windows.desktop"
  else
    printf '  %s⏭️  trayward-gtk not built (no --features gtk): no settings or statistics windows%s\n' "$dim" "$off"
  fi
  put 644 "$root/packaging/linux/$id.desktop" "$to/share/applications/$id.desktop"
  put 644 "$root/packaging/linux/$id.metainfo.xml" "$to/share/metainfo/$id.metainfo.xml"
  put 644 "$root/assets/web/icon.svg" "$to/share/icons/hicolor/scalable/apps/$id.svg"
  put 644 "$root/LICENSE" "$to/share/licenses/trayward/LICENSE"
  # The crates' licenses, when the recipe wrote them (scripts/licenses.py --linux)
  if [ -f "$root/THIRD-PARTY-LICENSES.txt" ]; then
    put 644 "$root/THIRD-PARTY-LICENSES.txt" "$to/share/licenses/trayward/THIRD-PARTY-LICENSES.txt"
  fi
fi
if [ "$extension" = yes ]; then
  for f in metadata.json extension.js bubble.js flyout.js status.js stylesheet.css \
    icons/trayward-statistics-symbolic.svg; do
    put 644 "$root/gnome-shell/$uuid/$f" "$to/share/gnome-shell/extensions/$uuid/$f"
  done
fi

printf '%s✅ %s files installed into %s%s\n' "$green" "$count" "$to" "$off"
# What's left to do, when this was an install for real (not a package's staging folder)
if [ -z "$destdir" ] && [ "$extension" = yes ]; then
  printf '%sOn GNOME: log out and in, then run  gnome-extensions enable %s%s\n' "$bold" "$uuid" "$off"
fi
