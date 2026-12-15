#!/bin/bash
# Compiles the module's real Swift sources and runs the harness. The Expo module file is left out and
# ExpoView is stubbed (tests/ios/ExpoStubs.swift); model, path parser, image loader, avatar and the view
# are the shipped code.
set -euo pipefail
module_dir=$(cd "$(dirname "$0")/.." && pwd)
scratch=${GOAT_BOT_ROSTER_TEST_DIR:-$HOME/.cache/goat2/scratch/goat-bot-roster-tests}
rm -rf "$scratch" && mkdir -p "$scratch"
trap 'rm -rf "$scratch"' EXIT
sources=()
for file in "$module_dir"/ios/*.swift; do
  [ "$(basename "$file")" = "GoatBotRosterModule.swift" ] && continue
  sed 's/^import ExpoModulesCore$//' "$file" > "$scratch/$(basename "$file")"
  sources+=("$scratch/$(basename "$file")")
done
for file in "$module_dir"/tests/ios/*.swift; do sources+=("$file"); done

# 1. The iOS simulator SDK: the sources build for the app's real target.
# Command Line Tools have no simulator SDK: say so (NOT RUN) unless GOAT_BOT_ROSTER_REQUIRE_SIM=1 asks for it.
if ! sim_sdk=$(xcrun --sdk iphonesimulator --show-sdk-path 2>/dev/null); then
  if [ "${GOAT_BOT_ROSTER_REQUIRE_SIM:-0}" = "1" ]; then
    echo "iOS simulator SDK not found (install Xcode)" >&2
    exit 1
  fi
  echo "NOT RUN: iOS simulator SDK compile (no Xcode on this machine)"
elif ! xcrun swiftc -parse-as-library -swift-version 5 -wmo -c -target arm64-apple-ios16.1-simulator -sdk "$sim_sdk" \
  -module-name GoatBotRosterSim "${sources[@]}" -o "$scratch/sim.o" 2> "$scratch/sim.log"; then
  cat "$scratch/sim.log"
  exit 1
else
  echo "iOS simulator SDK compile: ok"
fi

# 2. Mac Catalyst: the same sources as a test binary that runs on this Mac.
mac_sdk=$(xcrun --sdk macosx --show-sdk-path)
xcrun swiftc -parse-as-library -O -swift-version 5 -target "$(uname -m)-apple-ios16.1-macabi" -sdk "$mac_sdk" \
  -F "$mac_sdk/System/iOSSupport/System/Library/Frameworks" \
  "${sources[@]}" -o "$scratch/roster-tests" 2> "$scratch/mac.log" || { cat "$scratch/mac.log"; exit 1; }
"$scratch/roster-tests"
