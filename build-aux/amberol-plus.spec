%global debug_package %{nil}

Name:           amberol-plus
Version:        2026.2
Release:        1%{?dist}
Summary:        Small and simple sound and music player (Amberol Plus)

License:        GPL-3.0-or-later
URL:            https://github.com/Lymeeee/Amberol_Plus
Source0:        %{name}-%{version}.tar.gz

Provides:       amberol = %{version}-%{release}
Conflicts:      amberol

BuildRequires:  blueprint-compiler
BuildRequires:  cargo
BuildRequires:  desktop-file-utils
BuildRequires:  gcc
BuildRequires:  gettext
BuildRequires:  meson >= 0.59.0
BuildRequires:  ninja-build
BuildRequires:  rust
BuildRequires:  pkgconfig(gdk-pixbuf-2.0)
BuildRequires:  pkgconfig(gstreamer-1.0) >= 1.20
BuildRequires:  pkgconfig(gstreamer-audio-1.0) >= 1.20
BuildRequires:  pkgconfig(gstreamer-bad-audio-1.0) >= 1.20
BuildRequires:  pkgconfig(gstreamer-play-1.0) >= 1.20
BuildRequires:  pkgconfig(gstreamer-plugins-bad-1.0) >= 1.20
BuildRequires:  pkgconfig(gstreamer-plugins-base-1.0) >= 1.20
BuildRequires:  pkgconfig(gtk4) >= 4.19.5
BuildRequires:  pkgconfig(libadwaita-1) >= 1.8

Requires:       gstreamer1-plugins-bad-free
Requires:       gstreamer1-plugins-base
Requires:       gstreamer1-plugins-good
Requires:       hicolor-icon-theme

%description
Amberol Plus is a fork of GNOME Amberol with fast playlist persistence,
direct main player view, folder library selector, incremental refresh,
and parallel multi-threaded metadata scanning.

%prep
%autosetup

%build
%meson -Dprofile=default
%meson_build

%install
%meson_install
%find_lang amberol

%files -f amberol.lang
%license LICENSES/GPL-3.0-or-later.txt
%doc README.md
%{_bindir}/amberol
%{_datadir}/amberol/amberol.gresource
%{_datadir}/applications/io.bassi.Amberol.desktop
%{_datadir}/dbus-1/services/io.bassi.Amberol.service
%{_datadir}/glib-2.0/schemas/io.bassi.Amberol.gschema.xml
%{_datadir}/icons/hicolor/*/apps/io.bassi.Amberol*.svg
%{_datadir}/metainfo/io.bassi.Amberol.metainfo.xml

%changelog
* Tue Dec 08 2026 Lymeeee <123140165+Lymeeee@users.noreply.github.com> - 2026.2-1
- Initial Amberol Plus Fedora RPM build
