#!/usr/bin/env bash
# Compiles the pure-Swift input mirror, surface visibility tracker and hardware key map with their
# checks and runs them on the host Mac. Needs only the Command Line Tools' swiftc; all three import
# Foundation, not UIKit.
set -euo pipefail

MODULE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="$(mktemp -d)"
trap 'rm -rf "$BUILD_DIR"' EXIT

swiftc -O \
  "$MODULE_DIR/ios/TerminalTextInputMirror.swift" \
  "$MODULE_DIR/ios/TerminalSurfaceVisibility.swift" \
  "$MODULE_DIR/ios/TerminalHardwareKeyMap.swift" \
  "$MODULE_DIR/ios/TerminalResizeConvergence.swift" \
  "$MODULE_DIR/ios-tests/main.swift" \
  -o "$BUILD_DIR/terminal-input-mirror-tests"
"$BUILD_DIR/terminal-input-mirror-tests"
