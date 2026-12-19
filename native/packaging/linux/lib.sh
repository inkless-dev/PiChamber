# Shared helpers, sourced by the other scripts.
set -euo pipefail
PKG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_ROOT="$(cd "$PKG_DIR/../.." && pwd)"
CACHE_DIR="${PC_PACKAGING_CACHE:-$REPO_ROOT/native/target/packaging-cache}"
# shellcheck disable=SC1091
set -a; . "$PKG_DIR/versions.env"; set +a

# Version: PC_VERSION, else the workspace version in native/Cargo.toml.
pc_version() {
  if [[ -n "${PC_VERSION:-}" ]]; then echo "${PC_VERSION#native-v}"; return; fi
  sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' "$REPO_ROOT/native/Cargo.toml" | head -n1
}

verify_sha256() { # file expected
  local actual
  actual="$(sha256sum "$1" | cut -d' ' -f1)"
  [[ "$actual" == "$2" ]] || { echo "sha256 mismatch for $1: got $actual, want $2" >&2; exit 1; }
}
