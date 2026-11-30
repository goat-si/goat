#!/bin/sh
# Usage: mesh-start.sh PEERS OUT_DIR [--enforce-zero] [--real-pen [--pen-only|--seed-bindings]]
set -eu
cd "$(dirname "$0")/.."
if [ "$#" -lt 2 ]; then echo 'usage: mesh-start.sh PEERS OUT_DIR [--enforce-zero] [--real-pen [--pen-only|--seed-bindings]]' >&2; exit 2; fi
case "$1" in 20|200) ;; *) echo 'PEERS must be 20 or 200' >&2; exit 2;; esac
peers=$1
case "$2" in /*) out=$2 ;; *) out=$PWD/$2 ;; esac
shift 2
real=0
for arg in "$@"; do
    case "$arg" in --real-pen) real=1 ;; --pen-only|--enforce-zero|--seed-bindings) ;; *) echo "unknown option: $arg" >&2; exit 2 ;; esac
done
base="$HOME/.cache/goat2/scratch/goat2_parity"
mkdir -p "$base"
work="$base/run-$$"
if [ -e "$work" ]; then echo "scratch already exists: $work" >&2; exit 1; fi
cleanup() { rm -rf "$work"; }
runner=
trap cleanup EXIT
terminate() {
    if [ -n "$runner" ]; then kill -TERM "$runner" 2>/dev/null || :; wait "$runner" 2>/dev/null || :; fi
    exit 1
}
trap terminate HUP INT TERM
scripts/disk-preflight.sh
if [ "$real" -eq 1 ]; then
    binaries="$base/rg1b-build"
    test -x "$binaries/relaytest" && test -x "$binaries/goat2-pen" && test -x target/debug/goat2-host || { echo 'build binaries before real-Pen run' >&2; exit 1; }
    python3 -B crates/goat2-parity/mesh-start/run.py --work "$work" --out "$out" --peers "$peers" --binaries "$binaries" "$@" &
    runner=$!
    wait "$runner"
    runner=
else
    cargo build -p goat2-host --bins
    python3 -B crates/goat2-parity/mesh-start/run.py --work "$work" --out "$out" --peers "$peers" "$@" &
    runner=$!
    wait "$runner"
    runner=
fi
