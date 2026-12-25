#!/bin/sh
# Builds dist/motifwall-<version>-1.<arch>.rpm. Run it on the Fedora release you
# are targeting: the programs need that release's C library or newer.
set -eu
umask 022
cd "$(dirname "$0")/.."
cargo build --release -p motifd -p motifwall-cli
bin=target/release
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
mkdir -p "$root" dist
chmod 755 "$root"

. packaging/layout.sh

cat > "$work/motifwall.spec" <<EOF
Name: motifwall
Version: $version
Release: 1
Summary: Live wallpaper with ASCII art and a local web control page
License: MIT
Requires: libxcb, vulkan-loader, mpv, fontconfig, dejavu-sans-mono-fonts, zenity, xdg-utils, procps-ng, python3-gobject, webkit2gtk4.1
# ffmpeg-free is preinstalled on Fedora; RPM Fusion's ffmpeg also satisfies this.
Requires: /usr/bin/ffmpeg
Recommends: mesa-vulkan-drivers
Obsoletes: asciiwall < $version

%description
Plays videos, GIFs and pictures behind the desktop icons, as they are or as
ASCII art, with separate settings for every screen.

%install
cp -a "$root/." "%{buildroot}/"

%files
/usr/bin/motifd
/usr/bin/motifwall
/usr/bin/motifwall-open
/usr/share/gnome-shell/extensions/motifwall@local
/usr/share/applications/motifwall.desktop
/usr/share/applications/brave-127.0.0.1__motifwall-Default.desktop
/usr/share/applications/msedge-127.0.0.1__motifwall-Default.desktop
/usr/share/icons/hicolor/scalable/apps/motifwall.svg
%config(noreplace) /etc/xdg/autostart/motifwall-daemon.desktop
%config(noreplace) /etc/xdg/autostart/motifwall-web.desktop
EOF
# Binaries are already stripped, so there is no debug package to split off.
rpmbuild -bb --define "_topdir $work/rpm" --define "_rpmdir $work/out" \
    --define "debug_package %{nil}" --define "__os_install_post %{nil}" \
    ${RPMBUILD_FLAGS:-} "$work/motifwall.spec"
cp "$work"/out/*/*.rpm dist/
ls dist/*.rpm
