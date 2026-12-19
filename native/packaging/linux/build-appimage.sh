#!/usr/bin/env bash
# Build the AppImage from a staged bundle. Downloads the pinned appimagetool (SHA-256 checked).
#
#   build-appimage.sh <stage-dir> <out-dir>
#
# Runtime needs FUSE 2 (libfuse2); the tool itself runs with APPIMAGE_EXTRACT_AND_RUN=1 so the
# build host does not.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
STAGE="$(cd "${1:?usage: build-appimage.sh <stage-dir> <out-dir>}" && pwd)"
OUT="${2:?usage: build-appimage.sh <stage-dir> <out-dir>}"; mkdir -p "$OUT" "$CACHE_DIR"; OUT="$(cd "$OUT" && pwd)"
VERSION="$(pc_version)"

TOOL="$CACHE_DIR/appimagetool-$APPIMAGETOOL_VERSION-x86_64.AppImage"
if [[ ! -f "$TOOL" ]]; then
  curl -fsSL -o "$TOOL.part" \
    "https://github.com/AppImage/appimagetool/releases/download/$APPIMAGETOOL_VERSION/appimagetool-x86_64.AppImage"
  mv "$TOOL.part" "$TOOL"
fi
verify_sha256 "$TOOL" "$APPIMAGETOOL_SHA256_X64"
chmod +x "$TOOL"

APPDIR="$(mktemp -d "${TMPDIR:-/tmp}/pc-appdir-XXXXXX")/PiChamber.AppDir"; mkdir -p "$APPDIR"
trap 'rm -rf "$(dirname "$APPDIR")"' EXIT
# The binary stays next to resources/ (AppRun resolves its own location).
cp -a "$STAGE/pichamber-native" "$STAGE/resources" "$STAGE/VERSION" "$STAGE/licenses" "$APPDIR/"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/pichamber-native" "$@"
RUN
chmod 0755 "$APPDIR/AppRun"
cp "$STAGE/pichamber-native.desktop" "$APPDIR/"
cp "$STAGE/resources/icons/256x256.png" "$APPDIR/pichamber-native.png"
cp "$STAGE/resources/icons/256x256.png" "$APPDIR/.DirIcon"

ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" "$OUT/PiChamber-Native-$VERSION-x86_64.AppImage"
