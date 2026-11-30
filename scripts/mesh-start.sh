#!/bin/sh
# Host startup baseline through fake Pen. Usage: scripts/mesh-start.sh PEERS OUT_DIR [--enforce-zero]
set -eu
cd "$(dirname "$0")/.."
if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then echo 'usage: scripts/mesh-start.sh PEERS OUT_DIR [--enforce-zero]' >&2; exit 2; fi
if [ "$#" -eq 3 ] && [ "$3" != '--enforce-zero' ]; then echo "unknown option: $3" >&2; exit 2; fi
case "$1" in 20|200) ;; *) echo 'PEERS must be 20 or 200' >&2; exit 2;; esac
case "$2" in /*) out=$2 ;; *) out=$PWD/$2 ;; esac
base="$HOME/.cache/goat2/scratch/goat2_parity-rg1"
mkdir -p "$base"
work="$base/run-$$"
if [ -e "$work" ]; then echo "scratch already exists: $work" >&2; exit 1; fi
cleanup() { rm -rf "$work"; }
trap cleanup EXIT HUP INT TERM
scripts/disk-preflight.sh
cargo build -p goat2-host --bins
uptime
peers=$1
shift 2
python3 -B crates/goat2-parity/mesh-start/run.py --work "$work" --out "$out" --peers "$peers" "$@"
