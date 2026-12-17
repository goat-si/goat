#!/bin/sh
# Runs the iOS module tests that need no Expo or device: InboundBatcher, NativeFrameIngress and PenLANDiscovery.
# macOS only. PEN_MEASURE=1 also prints real-queue flush latencies for the 8 ms and 2 ms windows.
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
modules=$(CDPATH= cd -- "$here/../../.." && pwd)
pen="$modules/goat-pen/ios"
shell="$modules/goat-native-controls/ios"
out="$HOME/.cache/goat2/scratch/mobile-pen-hint-shell/ingress"
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
swiftc -O -o "$out/tests" "$shell/InboundBatcher.swift" "$shell/NativeFrameIngress.swift" "$pen/PenLANDiscovery.swift" "$here/main.swift"
"$out/tests"
