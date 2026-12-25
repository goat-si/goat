#!/usr/bin/env bash
set -euo pipefail
[[ "$(uname -s)" == Darwin ]] || { echo 'NOT RUN: update supervisor Swift checks require macOS'; exit 0; }
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/apps/desktop/native/update-supervisor"
WORK="$HOME/.cache/goat2/scratch/update-supervisor"
mkdir -p "$WORK"
trap 'rm -rf "$WORK"' EXIT
xcrun swiftc -parse-as-library "$SRC/Relocation.swift" "$SRC/tests/RelocationTests.swift" -o "$WORK/RelocationTests"
"$WORK/RelocationTests"
