#!/bin/sh
# Only the Foundation relay helper. No Expo, device, LAN discovery or user defaults.
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
out="$HOME/.cache/goat2/scratch/native1215-boot/swift-relay"
mkdir -p "$(dirname "$out")"
mkdir "$out"
trap 'rm -rf "$out"' EXIT
swiftc -O -o "$out/tests" "$here/../../ios/PenRelayStartup.swift" "$here/PenRelayStartupTests.swift"
"$out/tests"
