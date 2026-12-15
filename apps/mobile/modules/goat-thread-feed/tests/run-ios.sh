#!/bin/bash
# Compiles the module's real Swift sources and runs the harness. The Expo bridge file is left out and
# ExpoView is stubbed (tests/ios/ExpoStubs.swift); model, policies, markdown, cells and the collection
# view are the shipped code.
set -euo pipefail
module_dir=$(cd "$(dirname "$0")/.." && pwd)
scratch=${GOAT_THREAD_FEED_TEST_DIR:-$HOME/.cache/goat2/scratch/goat-thread-feed-tests}
rm -rf "$scratch" && mkdir -p "$scratch"
trap 'rm -rf "$scratch"' EXIT
sources=()
for file in "$module_dir"/ios/*.swift; do
  [ "$(basename "$file")" = "GoatThreadFeedModule.swift" ] && continue
  sed 's/^import ExpoModulesCore$//' "$file" > "$scratch/$(basename "$file")"
  sources+=("$scratch/$(basename "$file")")
done
for file in "$module_dir"/tests/ios/*.swift; do sources+=("$file"); done

# 1. The iOS simulator SDK: the sources build for the app's real target.
sim_sdk=$(xcrun --sdk iphonesimulator --show-sdk-path)
if ! xcrun swiftc -D GOAT_FEED_TEST -parse-as-library -swift-version 5 -wmo -c -target arm64-apple-ios16.1-simulator -sdk "$sim_sdk" \
  -module-name GoatThreadFeedSim "${sources[@]}" -o "$scratch/sim.o" 2> "$scratch/sim.log"; then
  cat "$scratch/sim.log"
  exit 1
fi
echo "iOS simulator SDK compile: ok"

# 2. Mac Catalyst: the same sources as a test binary that runs on this Mac.
mac_sdk=$(xcrun --sdk macosx --show-sdk-path)
xcrun swiftc -D GOAT_FEED_TEST -parse-as-library -O -swift-version 5 -target "$(uname -m)-apple-ios16.1-macabi" -sdk "$mac_sdk" \
  -F "$mac_sdk/System/iOSSupport/System/Library/Frameworks" \
  "${sources[@]}" -o "$scratch/feed-tests" 2> "$scratch/mac.log" || { cat "$scratch/mac.log"; exit 1; }
"$scratch/feed-tests" "$module_dir/tests/fixtures"
