#!/bin/sh
# Runs the iOS module tests that need no Expo or device: InboundBatcher (both pods' copies) and PenLANDiscovery.
# macOS only. PEN_MEASURE=1 also prints real-queue flush latencies for the 8 ms and 2 ms windows.
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
modules=$(CDPATH= cd -- "$here/../../.." && pwd)
pen="$modules/goat-pen/ios"
ws="$modules/goat-websocket/ios"
cmp "$pen/InboundBatcher.swift" "$ws/InboundBatcher.swift" || { echo "goat-pen and goat-websocket InboundBatcher.swift differ" >&2; exit 1; }
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
swiftc -O -o "$out/tests" "$pen/InboundBatcher.swift" "$pen/PenLANDiscovery.swift" "$here/main.swift"
"$out/tests"
