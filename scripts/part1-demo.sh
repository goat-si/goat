#!/bin/sh
# Part 1 demo in one command: builds goat2-host and the parity binaries (the demo, the fake
# codex app-server), then runs the seven Part 1 done criteria (PRD part1/index.md "완료 조건")
# headless against a real goat2-host and writes docs/part1-demo/RESULT.md and evidence/.
# Usage: scripts/part1-demo.sh --v1-root <GOAT v1 export> [--out docs/part1-demo] [--only N]
# Without --v1-root, criterion 7 cannot measure GOAT 1 and fails. No model calls.
set -eu
cd "$(dirname "$0")/.."
cargo build -q -p goat2-host -p goat2-parity --bins
bin="${CARGO_TARGET_DIR:-target}/debug"
case "$bin" in /*) ;; *) bin="$PWD/$bin" ;; esac
GOAT2_HOST_BIN="$bin/goat2-host" GOAT2_PARITY_FAKE_BIN="$bin/goat2-parity-fake-codex" \
  exec "$bin/goat2-parity-part1-demo" "$@"
