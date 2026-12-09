#!/usr/bin/env bash
# Compiles the pure-Swift input mirror with its checks and runs them on the host Mac.
# Needs only the Command Line Tools' swiftc; the mirror imports Foundation, not UIKit.
set -euo pipefail

MODULE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="$(mktemp -d)"
trap 'rm -rf "$BUILD_DIR"' EXIT

swiftc -O \
  "$MODULE_DIR/ios/TerminalTextInputMirror.swift" \
  "$MODULE_DIR/ios-tests/main.swift" \
  -o "$BUILD_DIR/terminal-input-mirror-tests"
"$BUILD_DIR/terminal-input-mirror-tests"
