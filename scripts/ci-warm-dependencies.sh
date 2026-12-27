#!/usr/bin/env bash
# Builds every dependency that the Fast Rust checks restore from the cache: ci-warm-dependencies.sh linux|windows
# (.github/workflows/ci.yml warm-hosted-rust-cache and warm-hosted-windows-cache).
#
# rust-cache stores dependencies only and never replaces an entry, so the job may succeed, and save, only with all of them.
# A workspace crate that does not compile must not stop that: goat2 is sometimes red, and pull requests need the cache then
# too. No dependency depends on a crate of this repository, so --keep-going still builds them all. After a failed run a
# second one tells which kind it was: Cargo names whatever it still has to build, and local crates with their folder.
# "Local" is every crate below the checkout, vendor/ included: that is the rule by which rust-cache 2.9.3 removes crates
# before it saves (src/workspace.ts getPackagesOutsideWorkspaceRoot), so none of them is missing from an entry.
set -euo pipefail

case "${1:-}" in
  linux) check=(cargo check) ;;
  windows) check=(cargo xwin check --target x86_64-pc-windows-msvc) ;;
  *) echo "usage: $0 linux|windows" >&2; exit 2 ;;
esac
check+=(--workspace --all-targets --locked --keep-going)

echo "+ ${check[*]}"
if "${check[@]}"; then exit 0; fi

log=$(mktemp)
trap 'rm -f "$log"' EXIT
echo "ci-warm-dependencies: checking whether only local crates failed"
if CARGO_TERM_COLOR=never "${check[@]}" 2>&1 | tee "$log"; then exit 0; fi
missing=$(grep -E '^ +(Compiling|Checking) ' "$log" | grep -vF "($PWD/" || true)
if [ -n "$missing" ] || ! grep -E '^error: (could not compile|failed to run custom build command for) ' "$log" >/dev/null; then
  echo "::error::Dependencies are missing, so nothing is saved: $(head -5 <<<"$missing" | tr '\n' ' ')"
  exit 1
fi
echo "::warning::A local crate does not compile on this commit. All dependencies are built, so the cache is saved."
