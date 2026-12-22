#!/usr/bin/env bash
# Package the release build as a Debian package (.deb) for amd64.
#
#   scripts/build-deb.sh [TAG]     e.g. v0.2.0; "dev" or none for a 0.0.0~dev package
#
# Needs a release build (cargo build --release -p strake; BIN_DIR names another folder of
# the three binaries) and dpkg-deb. On Debian or
# Ubuntu, dpkg-shlibdeps works out the C library versions the binaries need; elsewhere
# (a test build) a floor matching the release builder, Ubuntu 22.04, stands in.
#
# Writes strake_VERSION_amd64.deb in the current directory and prints its name.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
tag=${1:-dev}
case $tag in
    v[0-9]*) version=${tag#v} ;;
    *) version=0.0.0~dev ;;
esac
# Debian sorts "~" before anything, so a pre-release (v0.2.0-rc1) comes before its release.
version=${version//-/\~}
bin_dir=${BIN_DIR:-$repo/target/release}
bins=(strake strake-convert strake-dump)
deb=strake_${version}_amd64.deb

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root=$stage/root
install -d "$root/DEBIAN" "$root/usr/bin" "$root/usr/share/applications" "$root/usr/share/doc/strake" \
    "$root/usr/share/icons/hicolor/256x256/apps" "$root/usr/share/icons/hicolor/512x512/apps" \
    "$root/usr/share/icons/hicolor/scalable/apps"

for b in "${bins[@]}"; do
    install -m 0755 "$bin_dir/$b" "$root/usr/bin/$b"
done
assets=$repo/crates/strake/assets
install -m 0644 "$assets/strake-icon-256.png" "$root/usr/share/icons/hicolor/256x256/apps/strake.png"
install -m 0644 "$assets/strake-icon-512.png" "$root/usr/share/icons/hicolor/512x512/apps/strake.png"
install -m 0644 "$assets/strake-icon.svg" "$root/usr/share/icons/hicolor/scalable/apps/strake.svg"

cat >"$root/usr/share/applications/strake.desktop" <<'EOF'
[Desktop Entry]
Name=Strake
Comment=ArduPilot log viewer
Exec=strake %F
Icon=strake
Type=Application
Categories=Utility;Science;
Terminal=false
StartupWMClass=strake
MimeType=text/csv;text/tab-separated-values;
EOF
chmod 0644 "$root/usr/share/applications/strake.desktop"

install -m 0644 "$repo/README.md" "$root/usr/share/doc/strake/README.md"
install -m 0644 "$repo/LICENSE-MIT" "$root/usr/share/doc/strake/LICENSE-MIT"
install -m 0644 "$repo/LICENSE-APACHE" "$root/usr/share/doc/strake/LICENSE-APACHE"
install -m 0644 "$repo/crates/tlog/mavlink/COPYING" "$root/usr/share/doc/strake/MAVLINK-COPYING"
cat >"$root/usr/share/doc/strake/copyright" <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: strake
Source: https://github.com/yuri-rage/strake

Files: *
License: GPL-3.0-or-later
 On Debian systems, the full text of the GNU General Public License version 3
 can be found in /usr/share/common-licenses/GPL-3.

Files: crates/logcore/* crates/dataflash/* crates/tlog/* crates/csvlog/* crates/expr/*
License: MIT or Apache-2.0
 The log-reading libraries built into strake. The license texts are in
 /usr/share/doc/strake/LICENSE-MIT and /usr/share/doc/strake/LICENSE-APACHE.

Files: crates/tlog/mavlink/*.xml
Copyright: the MAVLink project
License: LGPL-3
 MAVLink message definitions, bundled. Their notice is in
 /usr/share/doc/strake/MAVLINK-COPYING; on Debian systems the full text of the GNU
 Lesser General Public License version 3 can be found in
 /usr/share/common-licenses/LGPL-3.
EOF

# The C library and the GCC runtime are the binaries' only linked libraries. Graphics,
# windowing and input libraries are loaded at run time, so they are listed by hand.
shlibs=
if command -v dpkg-shlibdeps >/dev/null; then
    shlibs=$(cd "$stage" && mkdir -p debian && touch debian/control &&
        dpkg-shlibdeps -O "${bins[@]/#/root/usr/bin/}" 2>/dev/null | sed -n 's/^shlibs:Depends=//p') || true
fi
shlibs=${shlibs:-"libc6 (>= 2.35), libgcc-s1 (>= 4.2)"}

cat >"$root/DEBIAN/control" <<EOF
Package: strake
Version: $version
Section: science
Priority: optional
Architecture: amd64
Maintainer: Yuri Rage <yuri-rage@users.noreply.github.com>
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $shlibs, libxkbcommon0, libxkbcommon-x11-0, libegl1, libgl1
Recommends: libvulkan1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, xdg-desktop-portal, zenity
Homepage: https://github.com/yuri-rage/strake
Description: ArduPilot log viewer
 Strake opens ArduPilot DataFlash logs (.bin, .log), MAVLink telemetry
 logs (.tlog) and CSV tables for plotting, map and 3D review, and tuning
 tools. It also plots live MAVLink telemetry over UDP, TCP or serial.
 .
 Also installs strake-convert and strake-dump, command-line tools that convert
 logs and print their contents.
EOF

dpkg-deb --root-owner-group -Zxz --build "$root" "$deb" >/dev/null
echo "$deb"
