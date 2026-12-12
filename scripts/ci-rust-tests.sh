#!/usr/bin/env bash
# Rust test shards for CI (.github/workflows/ci.yml, job "Rust tests"). Measured on CI run 47138377133: the one Rust job
# spent 11m45s compiling test binaries and 9m15s running them, nearly all of it goat2-host. Each shard here compiles
# only its own test targets, so the runners split the compile as well as the run.
#
# usage: scripts/ci-rust-tests.sh <shard> [--print]
#   core              goat2-contracts, goat2-memory, goat2-mesh, goat2-control, goat2-thread-store, goat2-repo-map
#                     (all their targets, doc tests included)
#   host-crates       every goat2-host-* crate split out of goat2-host (all targets, doc tests included)
#   host-lib          goat2-host library unit tests
#   host-it-<i>-of-<n> goat2-host integration test targets, round robin over their sorted names (i = 1..n); shard 1
#                     also runs goat2-host's bin targets and doc tests
#   --print           print the cargo commands instead of running them
# Integration targets come from cargo metadata, so a new tests/*.rs or goat2-host-* crate lands in a shard by itself.
set -euo pipefail

SHARD=${1:-}
PRINT=${2:-}
[ -n "$SHARD" ] || { echo "usage: scripts/ci-rust-tests.sh <core|host-lib|host-it-<i>-of-<n>> [--print]" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"

META=$(cargo metadata --format-version 1 --no-deps --locked)
# Prints one line per match: package names for "core" and "host-crates", goat2-host test target names for "host-tests".
meta() {
  python3 -c '
import json, sys
meta = json.load(sys.stdin)
names = {p["name"] for p in meta["packages"]}
if sys.argv[1] == "core":
    core = ["goat2-contracts", "goat2-memory", "goat2-mesh", "goat2-control", "goat2-thread-store", "goat2-repo-map"]
    missing = [c for c in core if c not in names]
    if missing:
        sys.exit("core crate(s) missing from the workspace: " + " ".join(missing))
    print("\n".join(core))
elif sys.argv[1] == "host-crates":
    split = sorted(n for n in names if n.startswith("goat2-host-"))
    if not split:
        sys.exit("no goat2-host-* crates in the workspace")
    print("\n".join(split))
else:
    host = [p for p in meta["packages"] if p["name"] == "goat2-host"][0]
    print("\n".join(sorted(t["name"] for t in host["targets"] if "test" in t["kind"])))
' "$1" <<<"$META"
}

CMDS=()
case "$SHARD" in
  core|host-crates)
    # Command substitution (not < <(...)) so a failed lookup, e.g. a renamed core crate, stops the shard under set -e.
    names=$(meta "$SHARD")
    args=()
    while IFS= read -r c; do args+=(-p "$c"); done <<<"$names"
    CMDS+=("cargo test --locked --no-fail-fast ${args[*]}")
    ;;
  host-lib)
    CMDS+=("cargo test --locked --no-fail-fast -p goat2-host --lib")
    ;;
  host-it-*-of-*)
    rest=${SHARD#host-it-}; i=${rest%%-of-*}; n=${rest#*-of-}
    case "$i$n" in *[!0-9]*|"") echo "bad shard: $SHARD" >&2; exit 2 ;; esac
    if [ "$i" -lt 1 ] || [ "$i" -gt "$n" ]; then echo "bad shard: $SHARD (i must be 1..n)" >&2; exit 2; fi
    names=$(meta host-tests)
    args=(); k=0
    while IFS= read -r t; do
      [ -n "$t" ] || continue
      [ $((k % n + 1)) -eq "$i" ] && args+=(--test "$t")
      k=$((k + 1))
    done <<<"$names"
    [ "$k" -gt 0 ] || { echo "goat2-host has no integration test targets" >&2; exit 1; }
    if [ "${#args[@]}" -gt 0 ]; then
      CMDS+=("cargo test --locked --no-fail-fast -p goat2-host ${args[*]}")
    fi
    if [ "$i" -eq 1 ]; then
      CMDS+=("cargo test --locked --no-fail-fast -p goat2-host --bins")
      CMDS+=("cargo test --locked --no-fail-fast -p goat2-host --doc")
    fi
    ;;
  *) echo "unknown shard: $SHARD" >&2; exit 2 ;;
esac

rc=0
for cmd in "${CMDS[@]}"; do
  echo "+ $cmd"
  [ "$PRINT" = --print ] && continue
  # Crate and target names hold no spaces or globs, so word splitting rebuilds the argument list.
  # shellcheck disable=SC2086
  $cmd || rc=1
done
exit "$rc"
