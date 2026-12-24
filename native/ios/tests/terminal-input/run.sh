#!/usr/bin/env bash
# Compiles the terminal's pure Swift parts (input mirror, surface visibility, hardware key map, resize convergence) with
# their checks and runs them on this Mac. Needs only the Command Line Tools' swiftc: they import Foundation, not UIKit.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
core="$here/../../Packages/GoatMobileKit/Sources/GoatTerminalCore"
build="$(mktemp -d)"
trap 'rm -rf "$build"' EXIT

swiftc -O \
  "$core/TerminalTextInputMirror.swift" \
  "$core/TerminalSurfaceVisibility.swift" \
  "$core/TerminalHardwareKeyMap.swift" \
  "$core/TerminalResizeConvergence.swift" \
  "$here/main.swift" \
  -o "$build/terminal-input-tests"
"$build/terminal-input-tests"
