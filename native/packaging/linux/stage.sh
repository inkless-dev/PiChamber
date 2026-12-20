#!/usr/bin/env bash
# Stage the Linux bundle: the release binary, a pinned Node runtime and the production PiChamber
# server, in the layout `pc-app/src/local_server.rs` looks for (resources/ next to the binary).
#
#   stage.sh <path-to-pichamber-native> <out-dir>
#
# Needs: bun (BUN_VERSION), curl, tar, xz, sha256sum.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

BIN="${1:?usage: stage.sh <pichamber-native binary> <out-dir>}"
OUT="${2:?usage: stage.sh <pichamber-native binary> <out-dir>}"
[[ -x "$BIN" ]] || { echo "not an executable: $BIN" >&2; exit 1; }

rm -rf "$OUT"; mkdir -p "$OUT/resources/node/bin" "$OUT/resources/web" "$OUT/resources/icons" "$OUT/licenses" "$CACHE_DIR"
install -m 0755 "$BIN" "$OUT/pichamber-native"

# --- Node runtime -------------------------------------------------------------------------
NODE_TAR="node-v$NODE_VERSION-linux-x64.tar.xz"
if [[ ! -f "$CACHE_DIR/$NODE_TAR" ]]; then
  curl -fsSL -o "$CACHE_DIR/$NODE_TAR.part" "https://nodejs.org/dist/v$NODE_VERSION/$NODE_TAR"
  mv "$CACHE_DIR/$NODE_TAR.part" "$CACHE_DIR/$NODE_TAR"
fi
verify_sha256 "$CACHE_DIR/$NODE_TAR" "$NODE_SHA256_LINUX_X64"
curl -fsSL -o "$CACHE_DIR/SHASUMS256-$NODE_VERSION.txt" "https://nodejs.org/dist/v$NODE_VERSION/SHASUMS256.txt"
grep -qx "$NODE_SHA256_LINUX_X64  $NODE_TAR" "$CACHE_DIR/SHASUMS256-$NODE_VERSION.txt" \
  || { echo "pinned hash is not in the official SHASUMS256.txt" >&2; exit 1; }
tar -xJf "$CACHE_DIR/$NODE_TAR" -C "$OUT/resources/node" --strip-components=1 \
  "node-v$NODE_VERSION-linux-x64/bin/node" "node-v$NODE_VERSION-linux-x64/LICENSE"
mv "$OUT/resources/node/LICENSE" "$OUT/licenses/node-LICENSE"

# --- Server: production dependencies only -------------------------------------------------
# A trimmed workspace (root manifest, frozen bun.lock, patches, each package.json) lets
# `bun install --frozen-lockfile --production --filter` resolve exactly what the repo locks,
# without the UI/dev dependencies. Hoisted layout: one flat node_modules, no symlinks.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/pc-server-XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
cp "$REPO_ROOT/package.json" "$REPO_ROOT/bun.lock" "$WORK/"
cp -r "$REPO_ROOT/bun-patches" "$WORK/"
for pkg in "$REPO_ROOT"/packages/*/; do
  [[ -f "$pkg/package.json" ]] || continue
  mkdir -p "$WORK/packages/$(basename "$pkg")"
  cp "$pkg/package.json" "$WORK/packages/$(basename "$pkg")/"
done
(cd "$WORK" && bun install --frozen-lockfile --production --linker hoisted --ignore-scripts --filter '@pi-chamber/web')

WEB="$REPO_ROOT/packages/web"
for item in bin server plugins public package.json LICENSE; do cp -r "$WEB/$item" "$OUT/resources/web/"; done
find "$OUT/resources/web" -name '*.test.js' -delete
mv "$WORK/node_modules" "$OUT/resources/web/node_modules"
rm -rf "$OUT/resources/web/node_modules/.bin" "$OUT/resources/web/node_modules/.cache"
# Prebuilt PTY binaries for the other platforms are dead weight.
for d in "$OUT"/resources/web/node_modules/node-pty/prebuilds/*; do
  [[ "$(basename "$d")" == linux-x64 ]] || rm -rf "$d"
done
rm -rf "$OUT/resources/web/node_modules/@earendil-works/pi-tui/native/darwin"
# Type declarations and source maps are never loaded at runtime; they are about half of the
# server's files, and every file costs install time. Markdown stays (pi reads its own docs).
find "$OUT/resources/web/node_modules" -type f \( -name '*.d.ts' -o -name '*.d.mts' -o -name '*.d.cts' -o -name '*.map' \) -delete

# --- Icons, desktop entry, licenses -------------------------------------------------------
cp -r "$REPO_ROOT/packages/electron/resources/icons/linux/." "$OUT/resources/icons/"
cp "$PKG_DIR/linux/pichamber-native.desktop" "$OUT/"
cp "$REPO_ROOT/LICENSE" "$OUT/licenses/PiChamber-LICENSE"
cp "$REPO_ROOT/native/THIRD_PARTY_NOTICES.md" "$OUT/licenses/"
echo "$(pc_version)" > "$OUT/VERSION"
echo "staged $OUT ($(du -sh "$OUT" | cut -f1))"
