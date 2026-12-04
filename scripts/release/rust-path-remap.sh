#!/usr/bin/env bash
# Rust embeds dependency source paths (~/.cargo/registry/..., the checkout) in its binaries; remap them out by adding
# --remap-path-prefix flags to RUSTFLAGS in $GITHUB_ENV (lifted from v1 .github/workflows/goat-nightly.yml:812-824,
# cygpath -w on Windows). goat2-release.yml desktop_other and the goat2-release-cache.yml warm-up both call this, so the
# warm-up builds with byte-identical RUSTFLAGS and its cache is the one the release restores (rust-cache keys on them).
set -euo pipefail
native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s' "$1"; fi; }
# The last matching prefix wins, so the cargo homes come after the home.
flags="--remap-path-prefix=$(native "$HOME")=~"
cargo_bin="$(command -v cargo || true)"
for cargo_home in "${CARGO_HOME:-$HOME/.cargo}" ${cargo_bin:+"$(dirname "$(dirname "$cargo_bin")")"}; do
  flags="$flags --remap-path-prefix=$(native "$cargo_home")=/cargo"
done
flags="$flags --remap-path-prefix=$(native "$GITHUB_WORKSPACE")=/goat2-build"
echo "RUSTFLAGS=$flags" >> "$GITHUB_ENV"
