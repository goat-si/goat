#!/usr/bin/env bash
# Compile and run the computer use helper's Swift checks: port of GOAT v1's runSwiftChecks
# (apps/desktop/src/cua/ComputerUseHelperSwift.testkit.ts) and the test files that call it
# (ComputerUseHelper{Environment,Frames,Grants,Host,Input,Overlay,Safety}.test.ts) @ 916b5ccc1b2:
# each check compiles with only the helper sources it tests (swiftc -parse-as-library) and exits 0.
# macOS only. Builds in ~/.cache/goat2/scratch/computer_use/helper-checks (overwritten each run).
set -euo pipefail
[[ "$(uname -s)" == Darwin ]] || { echo "test-computer-use-helper: macOS only" >&2; exit 1; }
SRC="$(cd "$(dirname "$0")/.." && pwd)/apps/desktop/native/computer-use-helper"
WORK="$HOME/.cache/goat2/scratch/computer_use/helper-checks"
rm -rf "$WORK"
mkdir -p "$WORK"
checks=(
  "DriverEnvironment.swift:DriverEnvironmentTests.swift"
  "WindowServer.swift:WindowServerInitTests.swift"
  "PermissionSettle.swift:GrantSettleTests.swift"
  "HostIdentity.swift:HostIdentityTests.swift"
  "HumanInput.swift:HumanInputTests.swift"
  "OverlayOrder.swift:OverlayOrderTests.swift"
  "OverlayOrder.swift:OverlayFollowTests.swift"
  "HelperSafety.swift:HelperSafetyTests.swift"
)
failed=0
for pair in "${checks[@]}"; do
  source="${pair%%:*}"
  check="${pair##*:}"
  binary="$WORK/${check%.swift}"
  if ! xcrun swiftc -parse-as-library -o "$binary" "$SRC/$source" "$SRC/tests/$check" 2>"$binary.build.log"; then
    echo "FAIL build $check"; cat "$binary.build.log"; failed=1; continue
  fi
  xattr -d com.apple.quarantine "$binary" 2>/dev/null || true
  if "$binary" >"$binary.log" 2>&1; then
    echo "ok   $check ($(grep -c '^ok' "$binary.log") checks)"
  else
    echo "FAIL $check"; grep -v '^ok' "$binary.log"; failed=1
  fi
done
exit $failed
