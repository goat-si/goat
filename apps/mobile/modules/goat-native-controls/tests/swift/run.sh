#!/bin/sh
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
out="$HOME/.cache/goat2/scratch/mobile-pen-hint-shell/swift"
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
swiftc -swift-version 6 -o "$out/tests" "$here/../../ios/PenDirectHintOwnership.swift" "$here/main.swift"
"$out/tests"
