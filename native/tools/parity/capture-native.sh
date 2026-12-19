#!/usr/bin/env bash
# Launch the native app on X display :0, capture its window to PNG, then quit it.
# Usage: tools/parity/capture-native.sh out.png [wait_seconds] [-- app args...]
set -euo pipefail
out=${1:?out.png}; wait=${2:-4}; shift $(( $# >= 2 ? 2 : 1 )); [[ "${1:-}" == "--" ]] && shift
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd)
bin=${PC_BIN:-$root/target/debug/pichamber-native}
export DISPLAY=${DISPLAY:-:0}
"$bin" "$@" > /tmp/opencode/pc-native.log 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null || true' EXIT
sleep "$wait"
xwd -silent -name "${PC_TITLE:-PiChamber}" > /tmp/opencode/pc-capture.xwd
python3 -I "$here/xwd2png.py" /tmp/opencode/pc-capture.xwd "$out"
