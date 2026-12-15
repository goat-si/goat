#!/bin/bash
# Run the real cells and collection view on Catalyst with the existing Expo stand-ins.
set -euo pipefail
module=$(cd "$(dirname "$0")/../.." && pwd)
out="$HOME/.cache/goat2/scratch/goat-thread-feed-interactions"
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
sources=()
for file in "$module"/ios/*.swift; do
  [ "$(basename "$file")" = GoatThreadFeedModule.swift ] && continue
  sed '/^import ExpoModulesCore$/d' "$file" > "$out/$(basename "$file")"
  sources+=("$out/$(basename "$file")")
done
sdk=$(xcrun --sdk macosx --show-sdk-path)
xcrun swiftc -D GOAT_FEED_TEST -parse-as-library -swift-version 5 -target "$(uname -m)-apple-ios16.1-macabi" \
  -sdk "$sdk" -F "$sdk/System/iOSSupport/System/Library/Frameworks" "${sources[@]}" \
  "$module"/tests/ios/{ViewTests,ExpoStubs,FeedCoreTests,TestFeedReducerBackend}.swift \
  "$module"/ios/Tests/FeedInteractionTests.swift -o "$out/tests"
"$out/tests" "$module/tests/fixtures"
