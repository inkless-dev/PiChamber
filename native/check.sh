#!/usr/bin/env bash
# Fast local checks before each commit (PLAN.md §6.4).
#   ./check.sh          fmt + clippy + tests for crates touched since HEAD (staged, unstaged, untracked)
#   ./check.sh --all    the same for the whole workspace
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"

cargo fmt --all -- --check

if [[ "${1:-}" == "--all" ]]; then
  pkgs=(--workspace)
else
  mapfile -t crates < <( { git diff --name-only HEAD -- .; git ls-files --others --exclude-standard -- .; } \
    | sed -nE 's#^(native/)?crates/([^/]+)/.*#\2#p' | sort -u)
  if (( ${#crates[@]} == 0 )); then echo "check: no crate changes"; exit 0; fi
  pkgs=(); for c in "${crates[@]}"; do pkgs+=(-p "$c"); done
fi

cargo clippy -q "${pkgs[@]}" --all-targets -- -D warnings
cargo test -q "${pkgs[@]}"
echo "check: ok (${pkgs[*]})"
