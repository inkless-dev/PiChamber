#!/usr/bin/env bash
# Smoke check of a package, without opening a window (only `--version` runs the binary).
#   smoke.sh <file.deb | staged-dir | file.AppImage>
# Checks: layout matches what local_server.rs looks for, the binary's shared libraries resolve,
# the bundled Node runs the bundled server's CLI, and the server starts and answers /health.
set -euo pipefail
SRC="${1:?usage: smoke.sh <deb|stage-dir|AppImage>}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/pc-smoke-XXXXXX")"
SERVER_PID=""
# The server runs in its own session: stop the whole group (it starts helpers that write into
# the data directory), give it 5 s to shut down, then kill what is left, and only then remove
# the work directory (a server still shutting down would write it back).
cleanup() {
  if [[ -n "$SERVER_PID" ]]; then
    kill -TERM -- "-$SERVER_PID" 2>/dev/null || true
    for _ in $(seq 1 20); do kill -0 -- "-$SERVER_PID" 2>/dev/null || break; sleep 0.25; done
    kill -KILL -- "-$SERVER_PID" 2>/dev/null || true
    for _ in $(seq 1 20); do kill -0 -- "-$SERVER_PID" 2>/dev/null || break; sleep 0.1; done
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

case "$SRC" in
  *.deb) dpkg-deb -x "$SRC" "$WORK/x"; APP="$WORK/x/opt/pichamber-native"
         [[ -L "$WORK/x/usr/bin/pichamber-native" ]] || { echo "missing /usr/bin launcher" >&2; exit 1; }
         [[ -f "$WORK/x/usr/share/applications/pichamber-native.desktop" ]] ;;
  # Resolve before the cd: a relative path would not resolve inside $WORK.
  *.AppImage) IMG="$(readlink -f "$SRC")"
         (cd "$WORK" && APPIMAGE_EXTRACT_AND_RUN=1 "$IMG" --appimage-extract >/dev/null); APP="$WORK/squashfs-root"
         [[ -x "$APP/AppRun" ]] ;;
  *) APP="$(readlink -f "$SRC")" ;;
esac

BIN="$APP/pichamber-native"; NODE="$APP/resources/node/bin/node"; CLI="$APP/resources/web/bin/cli.js"
for f in "$BIN" "$NODE" "$CLI" "$APP/resources/icons/256x256.png" "$APP/resources/web/node_modules/express/package.json"; do
  [[ -e "$f" ]] || { echo "missing: $f" >&2; exit 1; }
done
echo "layout ok"

if ldd "$BIN" | grep -q 'not found'; then ldd "$BIN" | grep 'not found' >&2; echo "unresolved libraries" >&2; exit 1; fi
echo "binary libraries resolve"
"$BIN" --version

echo "node $("$NODE" -v)"
"$NODE" "$CLI" serve --help | head -n 3
"$NODE" -e "const r=require('module').createRequire(process.argv[1]); for (const m of ['express','ws','node-pty','simple-git','yaml']) r(m); console.log('server deps load')" "$APP/resources/web/package.json"

PORT="$("$NODE" -e "const s=require('net').createServer().listen(0,'127.0.0.1',()=>{console.log(s.address().port);s.close()})")"
export PICHAMBER_DATA_DIR="$WORK/data"; mkdir -p "$PICHAMBER_DATA_DIR"
setsid "$NODE" "$CLI" serve --foreground --port "$PORT" --quiet >"$WORK/serve.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 1 30); do
  if body="$(curl -fsS "http://127.0.0.1:$PORT/health" 2>/dev/null)"; then echo "server /health: ${body:0:80}..."; exit 0; fi
  sleep 1
done
cat "$WORK/serve.log" >&2; echo "server did not answer /health" >&2; exit 1
