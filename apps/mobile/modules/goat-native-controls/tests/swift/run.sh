#!/bin/sh
# Standalone Swift tests for the Go-free shell pieces (no Expo or device; macOS only).
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
ios="$here/../../ios"
out="$HOME/.cache/goat2/scratch/mobile-pen-hint-shell/swift"
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
swiftc -swift-version 6 -o "$out/tests" "$ios/PenDirectHintOwnership.swift" "$ios/PenGoUse.swift" "$ios/PenTailnet.swift" \
  "$ios/PenShellListeners.swift" "$here/main.swift"
"$out/tests"
# The shell itself (LAN discovery and the path monitor need Network, not UIKit) builds with the pieces it uses.
swiftc -typecheck "$ios/PenShell.swift" "$ios/PenLANDiscovery.swift" "$ios/PenNetworkPath.swift" "$ios/PenGoUse.swift" \
  "$ios/PenShellListeners.swift" "$ios/PenTailnet.swift"
echo "PASS PenShell typechecks"
