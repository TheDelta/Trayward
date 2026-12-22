# Trayward for Fedora (COPR, or rpmbuild by hand): the tray, the windows, and the GNOME Shell
# extension as a package of its own. Built from the release's tag with cargo, which fetches the
# crates Cargo.lock names (COPR: turn on the network for the project). Version: the last final
# release's (Prepare release raises it).
#
# By hand, from a checkout: the source tarball and a copy of this spec at the checkout's version
# (a release candidate as rpm writes it: 1.0.0~rc.1 comes before 1.0.0), as CI does
# (.github/workflows/linux-packages.yaml), then the packages:
#
#   v=$(python3 scripts/release.py current | sed 's/-/~/')
#   mkdir -p ~/rpmbuild/SOURCES ~/rpmbuild/SPECS
#   git archive --prefix=Trayward-$v/ -o ~/rpmbuild/SOURCES/Trayward-$v.tar.gz HEAD
#   sed "s/^\(Version:[[:space:]]*\).*/\1$v/" packaging/rpm/trayward.spec > ~/rpmbuild/SPECS/trayward.spec
#   rpmbuild -ba ~/rpmbuild/SPECS/trayward.spec
#
# (Or `spectool -g -R packaging/rpm/trayward.spec` for a release's tarball from GitHub.)

Name:           trayward
Version:        0.4.0
Release:        1%{?dist}
Summary:        Your AI coding agents' usage limits and sessions in the tray
License:        MIT AND Apache-2.0
URL:            https://github.com/TheDelta/Trayward
Source0:        %{url}/archive/v%{version}/Trayward-%{version}.tar.gz

# Only what CI builds and tries (docs/linux.md, "What's not there yet": ARM)
ExclusiveArch:  x86_64
# gtk4's Rust
BuildRequires:  cargo >= 1.92
BuildRequires:  rust >= 1.92
BuildRequires:  gcc
BuildRequires:  pkgconfig(openssl)
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  pkgconfig(gtk4)
BuildRequires:  pkgconfig(libadwaita-1) >= 1.4
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
# The crates' licenses (scripts/licenses.py)
BuildRequires:  python3
# The tests start a bus of their own
BuildRequires:  dbus-daemon
Requires:       hicolor-icon-theme
# Loaded when needed, so rpm doesn't see them: VS Code's archived sessions, switching on X11.
Requires:       sqlite-libs
Recommends:     libX11
# Links (merge requests, folders) open through xdg-open
Recommends:     xdg-utils
# The tray icon needs a tray: GNOME's comes with the extension below.
Recommends:     (%{name}-gnome-shell-extension if gnome-shell)

%description
Trayward shows how much of Claude Code's 5-hour and weekly limits you've used, as two bars in
the tray, and your sessions with their state: working, needing you, done. It notifies you when a
session needs you or is done, and before a limit runs out. Its settings and statistics windows
are GTK 4 and libadwaita.

%package gnome-shell-extension
Summary:        Trayward in GNOME's top bar
BuildArch:      noarch
Requires:       %{name} = %{version}-%{release}
Requires:       gnome-shell >= 46

%description gnome-shell-extension
Trayward's limits and sessions in GNOME's top bar, and switching to a session's window on GNOME
under Wayland. Turn it on in the Extensions app after logging in again.

%prep
%autosetup -n Trayward-%{version}

%build
# The crates as Cargo.lock names them; the release build as the Linux docs describe it.
cargo build --release --locked -p trayward-linux --features gtk
python3 scripts/licenses.py --linux --out THIRD-PARTY-LICENSES.txt

%install
sh packaging/linux/install.sh --destdir %{buildroot} --prefix %{_prefix}
# %%license puts it in its place
rm -r %{buildroot}%{_datadir}/licenses

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.thedelta.Trayward.desktop
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.thedelta.Trayward.Windows.desktop
appstream-util validate-relax --nonet %{buildroot}%{_metainfodir}/io.github.thedelta.Trayward.metainfo.xml
TRAYWARD_REAL_BUS=1 cargo test --release --locked -p trayward-linux --features gtk

%files
%license LICENSE THIRD-PARTY-LICENSES.txt
%doc README.md docs/linux.md
%{_bindir}/trayward
%{_bindir}/trayward-gtk
%{_datadir}/applications/io.github.thedelta.Trayward.desktop
%{_datadir}/applications/io.github.thedelta.Trayward.Windows.desktop
%{_metainfodir}/io.github.thedelta.Trayward.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.thedelta.Trayward.svg

%files gnome-shell-extension
%license LICENSE
%{_datadir}/gnome-shell/extensions/trayward@thedelta.github.io/

# What changed is in CHANGELOG.md and the release's notes.
