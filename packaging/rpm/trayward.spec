# Trayward for Fedora and openSUSE (COPR, or rpmbuild by hand): the tray, the windows, and the
# GNOME Shell extension as a package of its own. Built from the release's tag with cargo, which
# fetches the crates Cargo.lock names (COPR: turn on the network for the project). Version: the
# root Cargo.toml's.
#
#   rpmbuild -ba packaging/rpm/trayward.spec --define "_sourcedir $PWD/packaging/rpm"

Name:           trayward
Version:        0.4.0
Release:        1%{?dist}
Summary:        Your AI coding agents' usage limits and sessions in the tray
License:        MIT AND Apache-2.0
URL:            https://github.com/TheDelta/Trayward
Source0:        %{url}/archive/v%{version}/Trayward-%{version}.tar.gz

ExclusiveArch:  x86_64 aarch64
BuildRequires:  cargo >= 1.85
BuildRequires:  rust >= 1.85
BuildRequires:  gcc
BuildRequires:  pkgconfig(openssl)
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  pkgconfig(gtk4)
BuildRequires:  pkgconfig(libadwaita-1) >= 1.4
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
Requires:       hicolor-icon-theme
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

%install
sh packaging/linux/install.sh --destdir %{buildroot} --prefix %{_prefix}
# %%license puts it in its place
rm -r %{buildroot}%{_datadir}/licenses

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.thedelta.Trayward.desktop
appstream-util validate-relax --nonet %{buildroot}%{_metainfodir}/io.github.thedelta.Trayward.metainfo.xml
cargo test --release --locked -p trayward-linux --features gtk

%files
%license LICENSE
%doc README.md docs/linux.md
%{_bindir}/trayward
%{_bindir}/trayward-gtk
%{_datadir}/applications/io.github.thedelta.Trayward.desktop
%{_metainfodir}/io.github.thedelta.Trayward.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.thedelta.Trayward.svg

%files gnome-shell-extension
%license LICENSE
%{_datadir}/gnome-shell/extensions/trayward@thedelta.github.io/

%changelog
* Thu Dec 17 2026 Trayward - 0.3.0-1
- Linux preview: the tray, Claude Code hooks, switching to a session, the GNOME Shell extension,
  the settings and statistics windows
