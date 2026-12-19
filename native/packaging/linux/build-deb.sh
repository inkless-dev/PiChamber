#!/usr/bin/env bash
# Build the .deb from a staged bundle: stage dir -> /opt/pichamber-native, launcher on PATH.
#
#   build-deb.sh <stage-dir> <out-dir>      (needs dpkg-deb)
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
STAGE="$(cd "${1:?usage: build-deb.sh <stage-dir> <out-dir>}" && pwd)"
OUT="${2:?usage: build-deb.sh <stage-dir> <out-dir>}"; mkdir -p "$OUT"; OUT="$(cd "$OUT" && pwd)"
VERSION="$(pc_version)"
ROOT="$(mktemp -d "${TMPDIR:-/tmp}/pc-deb-XXXXXX")"; trap 'rm -rf "$ROOT"' EXIT

APP="$ROOT/opt/pichamber-native"
mkdir -p "$APP" "$ROOT/usr/bin" "$ROOT/usr/share/applications" "$ROOT/usr/share/doc/pichamber-native" "$ROOT/DEBIAN"
cp -a "$STAGE/pichamber-native" "$STAGE/resources" "$STAGE/VERSION" "$APP/"
# current_exe() resolves the symlink, so resources/ is found next to the real binary.
ln -s /opt/pichamber-native/pichamber-native "$ROOT/usr/bin/pichamber-native"
cp "$STAGE/pichamber-native.desktop" "$ROOT/usr/share/applications/"
for png in "$STAGE"/resources/icons/*x*.png; do
  size="$(basename "$png" .png)"
  install -Dm0644 "$png" "$ROOT/usr/share/icons/hicolor/$size/apps/pichamber-native.png"
done
cp "$STAGE"/licenses/* "$ROOT/usr/share/doc/pichamber-native/"
cp "$STAGE/licenses/PiChamber-LICENSE" "$ROOT/usr/share/doc/pichamber-native/copyright"

INSTALLED_KB="$(du -sk "$ROOT" | cut -f1)"
cat > "$ROOT/DEBIAN/control" <<CTRL
Package: pichamber-native
Version: $VERSION
Section: devel
Priority: optional
Architecture: amd64
Maintainer: PiChamber <RyderAsKing@users.noreply.github.com>
Installed-Size: $INSTALLED_KB
Depends: libc6 (>= 2.35), libstdc++6, libgcc-s1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1, libx11-xcb1, libxcb1, libfontconfig1, libfreetype6, libssl3t64 | libssl3
Recommends: git
Description: PiChamber Native, a native desktop client for Pi Coding Agent
 GPUI-based client for PiChamber. Bundles the Node runtime and the PiChamber
 server, which it starts locally; no separate Node install is needed.
CTRL
find "$ROOT" -type d -exec chmod 0755 {} +
dpkg-deb --root-owner-group -Zxz --build "$ROOT" "$OUT/pichamber-native_${VERSION}_amd64.deb"
