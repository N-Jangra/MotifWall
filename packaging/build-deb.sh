#!/bin/sh
# Builds dist/motifwall_<version>_<arch>.deb
set -eu
umask 022
cd "$(dirname "$0")/.."
# TARGET=<rust triple> cross-compiles; the toolchain and linker must be set up.
cargo build --release -p motifd -p motifwall-cli -p motifwall-gui ${TARGET:+--target "$TARGET"}
bin="target/${TARGET:+$TARGET/}release"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
case "${TARGET:-}" in
    "") arch=$(dpkg --print-architecture) ;;
    x86_64-*) arch=amd64 ;;
    aarch64-*) arch=arm64 ;;
    *) echo "no Debian architecture known for $TARGET" >&2; exit 1 ;;
esac
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"

. packaging/layout.sh

mkdir -p "$root/DEBIAN" dist
cat > "$root/DEBIAN/control" <<EOF
Package: motifwall
Version: $version
Architecture: $arch
Maintainer: MotifWall <noreply@localhost>
Depends: libc6, libgtk-4-1, libxcb1, ffmpeg, fontconfig, fonts-dejavu-core, mpv, xdg-utils, procps, python3-gi, gir1.2-webkit2-4.1
Replaces: asciiwall
Conflicts: asciiwall
Recommends: mesa-vulkan-drivers, fonts-noto-cjk
Description: ASCII-art live wallpaper with a settings window
EOF
echo /etc/xdg/autostart/motifwall-daemon.desktop > "$root/DEBIAN/conffiles"
# Older versions kept a control page server running; nothing uses it now.
# Removes the old autostart entry, which dpkg would otherwise keep.
cat > "$root/DEBIAN/preinst" <<'PREINST'
#!/bin/sh
rm -f /etc/xdg/autostart/motifwall-web.desktop
PREINST
chmod 755 "$root/DEBIAN/preinst"
cat > "$root/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
pkill -f '^(/usr/bin/)?motifwall web' || true
POSTINST
chmod 755 "$root/DEBIAN/postinst"
dpkg-deb --root-owner-group --build "$root" "dist/motifwall_${version}_${arch}.deb"
