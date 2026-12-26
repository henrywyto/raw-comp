# Wraps the finished programs from the release build. Called by packaging/rpm.sh.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
Name: cr3pack
Version: %{ver}
Release: 1
Summary: Make Canon CR3 raw photos smaller
License: AGPL-3.0-only
URL: https://github.com/henrywyto/raw-comp
# opened while running, so rpm cannot find these by itself
Requires: libxkbcommon.so.0()(64bit)
Requires: libxkbcommon-x11.so.0()(64bit)
Requires: libX11.so.6()(64bit)
Requires: libX11-xcb.so.1()(64bit)
Requires: libXcursor.so.1()(64bit)
Requires: libXi.so.6()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libwayland-egl.so.1()(64bit)
Requires: libEGL.so.1()(64bit)
Requires: hicolor-icon-theme
Recommends: xdg-desktop-portal

%description
Converts Canon CR3 photos to small DNG files that open directly in a raw editor,
or to archives that restore the identical CR3. Has an app and a command line tool.

%install
install -Dm755 %{src}/cr3pack %{buildroot}%{_bindir}/cr3pack
install -Dm755 %{src}/cr3pack-app %{buildroot}%{_bindir}/cr3pack-app
install -Dm644 %{top}/packaging/cr3pack.desktop %{buildroot}%{_datadir}/applications/cr3pack.desktop
install -Dm644 %{top}/assets/icon.png %{buildroot}%{_datadir}/icons/hicolor/512x512/apps/cr3pack.png
install -Dm644 %{top}/README.md %{buildroot}%{_datadir}/doc/cr3pack/README.md
mkdir -p %{buildroot}%{_datadir}/licenses/cr3pack
cp %{top}/LICENSE %{top}/licenses/* %{buildroot}%{_datadir}/licenses/cr3pack/

%files
%{_bindir}/cr3pack
%{_bindir}/cr3pack-app
%{_datadir}/applications/cr3pack.desktop
%{_datadir}/icons/hicolor/512x512/apps/cr3pack.png
%doc %{_datadir}/doc/cr3pack
%license %{_datadir}/licenses/cr3pack
