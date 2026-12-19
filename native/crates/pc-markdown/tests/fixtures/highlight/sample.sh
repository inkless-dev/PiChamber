#!/usr/bin/env bash
# Build and test.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

bun test billing --watch
cargo clippy --workspace --all-targets -- -D warnings 2>&1 | tee /tmp/log.txt

for f in "$ROOT"/*.rs; do
  if [[ -f "$f" && ! -L "$f" ]]; then
    echo "file: ${f##*/}" >> out.log
  elif [ "$1" == "--force" ]; then
    rm -rf -- "$f"
  fi
done

case "${1:-}" in
  build|b) make -j"$(nproc)" ;;
  *) echo 'usage' >&2; exit 1 ;;
esac

cat <<EOF > config.ini
name=$USER
count=$((1 + 2 * 3))
EOF

function cleanup() { local code=$?; trap - EXIT; return $code; }
trap cleanup EXIT
arr=(one two "three four")
echo "${#arr[@]} items" && ls -la | grep -v '^total' || true
