#!/usr/bin/env bash
# Rust test shards for CI (.github/workflows/ci.yml, job "Rust tests"). Measured on CI run 47138377133: the one Rust job
# spent 11m45s compiling test binaries and 9m15s running them, nearly all of it goat2-host. Each shard here compiles
# only its own test targets, so the runners split the compile as well as the run.
#
# usage: scripts/ci-rust-tests.sh <shard> [--print]
#   core              goat2-contracts, goat2-memory, goat2-mesh, goat2-control, goat2-thread-store, goat2-repo-map, then every other
#                     workspace crate that is not goat2-host, goat2-host-*, goat2-engine-* or in HOST_BIN_CRATES
#                     (goat2-client-*, the mobile goat2-pen-rs bridge, ...; all their targets, doc tests included)
#   engines           every goat2-engine-* crate (all targets, doc tests included)
#   host-crates       every goat2-host-* crate split out of goat2-host (all targets, doc tests included)
#   host-lib          goat2-host library unit tests
#   host-it-<i>-of-<n> goat2-host integration test targets, round robin over their sorted names (i = 1..n); shard 1
#                     also runs goat2-host's bin targets and doc tests, then HOST_BIN_CRATES (goat2-parity), whose
#                     tests run the goat2-host binary that shard has built
#   coverage          check that the rust-tests matrix in ci.yml runs every shard above (host-it-1..n for one n) and
#                     that every workspace crate is in exactly one shard (or in PLATFORM_ONLY with its reason)
#   --print           print the cargo commands instead of running them
# Crates and integration targets come from cargo metadata, so a new crate or tests/*.rs lands in a shard by itself.
# CI_RUST_TESTS_METADATA (a cargo metadata JSON file) and CI_RUST_TESTS_WORKFLOW (a ci.yml) replace the real ones in
# scripts/ci-rust-tests.test.py.
set -euo pipefail

SHARD=${1:-}
PRINT=${2:-}
[ -n "$SHARD" ] || { echo "usage: scripts/ci-rust-tests.sh <core|engines|host-crates|host-lib|host-it-<i>-of-<n>|coverage> [--print]" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"

if [ -n "${CI_RUST_TESTS_METADATA:-}" ]; then
  META=$(cat "$CI_RUST_TESTS_METADATA")
else
  META=$(cargo metadata --format-version 1 --no-deps --locked)
fi
WORKFLOW=${CI_RUST_TESTS_WORKFLOW:-.github/workflows/ci.yml}

# Prints one line per match: package names for a package shard, goat2-host test target names for "host-tests"; for
# "coverage" it prints the verdict and exits 1 on a gap.
meta() {
  python3 -c '
import json, re, sys
meta = json.load(sys.stdin)
names = {p["name"] for p in meta["packages"]}
CORE = ["goat2-contracts", "goat2-memory", "goat2-mesh", "goat2-control", "goat2-thread-store", "goat2-repo-map"]
# Workspace crates no Linux shard can test, each with the reason. Empty: every crate builds and tests on Linux.
PLATFORM_ONLY = {}
# Crates whose tests run target/debug/goat2-host (goat2-parity: tests/goat2_runner.rs, tests/provider_matrix.rs); they
# run in host-it-1, after it built goat2-host, instead of rebuilding the host inside core.
HOST_BIN_CRATES = ["goat2-parity"]

def family(name):
    if name == "goat2-host" or name in HOST_BIN_CRATES:
        return "goat2-host"
    if name.startswith("goat2-host-"):
        return "host-crates"
    if name.startswith("goat2-engine-"):
        return "engines"
    if name in PLATFORM_ONLY:
        return "platform-only"
    return "core"

def shard(which):
    if which == "core":
        missing = [c for c in CORE if c not in names]
        if missing:
            sys.exit("core crate(s) missing from the workspace: " + " ".join(missing))
        return CORE + sorted(n for n in names if family(n) == "core" and n not in CORE)
    members = sorted(n for n in names if family(n) == which)
    if not members:
        sys.exit("no crates for the " + which + " shard in the workspace")
    return members

which = sys.argv[1]
if which in ("core", "engines", "host-crates"):
    print("\n".join(shard(which)))
elif which == "host-bin-crates":
    missing = [c for c in HOST_BIN_CRATES if c not in names]
    if missing:
        sys.exit("HOST_BIN_CRATES crate(s) missing from the workspace: " + " ".join(missing))
    print("\n".join(HOST_BIN_CRATES))
elif which == "host-tests":
    host = [p for p in meta["packages"] if p["name"] == "goat2-host"][0]
    print("\n".join(sorted(t["name"] for t in host["targets"] if "test" in t["kind"])))
elif which == "coverage":
    problems = []
    job = open(sys.argv[2]).read().split("\n  rust-tests:\n", 1)
    match = re.search(r"^\s+shard:\s*\[([^\]]*)\]", job[1].split("\n  rust:\n", 1)[0], re.MULTILINE) if len(job) == 2 else None
    if not match:
        sys.exit("coverage: no rust-tests shard matrix in " + sys.argv[2])
    matrix = [s.strip() for s in match.group(1).split(",") if s.strip()]
    for needed in ("core", "engines", "host-crates", "host-lib"):
        if needed not in matrix:
            problems.append("the rust-tests matrix does not run the " + needed + " shard")
    its = [re.fullmatch(r"host-it-(\d+)-of-(\d+)", s) for s in matrix]
    its = [(int(m.group(1)), int(m.group(2))) for m in its if m]
    totals = {n for _, n in its}
    if len(totals) != 1 or sorted(i for i, _ in its) != list(range(1, next(iter(totals), 0) + 1)):
        problems.append("the rust-tests matrix must run host-it-1-of-n .. host-it-n-of-n for one n, found " + str(sorted(its)))
    unknown = [s for s in matrix if s not in ("core", "engines", "host-crates", "host-lib") and not re.fullmatch(r"host-it-\d+-of-\d+", s)]
    if unknown:
        problems.append("unknown shard(s) in the rust-tests matrix: " + " ".join(unknown))
    missing = [c for c in CORE if c not in names]
    if missing:
        problems.append("core crate(s) missing from the workspace: " + " ".join(missing))
    if "goat2-host" not in names:
        problems.append("goat2-host is missing from the workspace")
    for name in HOST_BIN_CRATES:
        if name not in names:
            problems.append("HOST_BIN_CRATES names " + name + ", which is not in the workspace")
    for name, reason in PLATFORM_ONLY.items():
        if name not in names:
            problems.append("PLATFORM_ONLY names " + name + ", which is not in the workspace")
        elif not reason.strip():
            problems.append("PLATFORM_ONLY entry " + name + " needs a reason")
    if problems:
        print("\n".join("ci-rust-tests coverage: " + p for p in problems))
        sys.exit(1)
    counts = {}
    for n in names:
        counts[family(n)] = counts.get(family(n), 0) + 1
    shards = ", ".join(k + " " + str(v) for k, v in sorted(counts.items()) if k != "platform-only")
    if PLATFORM_ONLY:
        print("ci-rust-tests coverage: every workspace crate runs in a rust-tests shard except PLATFORM_ONLY " + " ".join(sorted(PLATFORM_ONLY)) + " (" + shards + ")")
    else:
        print("ci-rust-tests coverage: every workspace crate runs in a rust-tests shard (" + shards + ")")
else:
    sys.exit("unknown meta query: " + which)
' "$@" <<<"$META"
}

CMDS=()
case "$SHARD" in
  core|engines|host-crates)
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
      bin_crates=$(meta host-bin-crates)
      args=()
      while IFS= read -r c; do args+=(-p "$c"); done <<<"$bin_crates"
      # Their tests run target/debug/goat2-host; build it explicitly so they never depend on what ran before.
      CMDS+=("cargo build --locked -p goat2-host --bins")
      CMDS+=("cargo test --locked --no-fail-fast ${args[*]}")
    fi
    ;;
  coverage)
    meta coverage "$WORKFLOW"
    exit 0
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
