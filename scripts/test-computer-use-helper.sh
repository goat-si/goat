#!/usr/bin/env bash
# Compile and run the computer use helper's pure Swift unit checks on macOS.
# Each check compiles with only the helper source it tests (swiftc -parse-as-library) and exits 0.
# Builds in ~/.cache/goat2/scratch/computer_use/helper-checks (overwritten each run).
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
  "FrameScale.swift:FrameScaleTests.swift"
  "FramePixelHash.swift:FramePixelHashTests.swift"
  "WindowAXWindowMatch.swift:WindowAXWindowMatchTests.swift"
  "PidOwnership.swift:PidOwnershipTests.swift"
  "DisplayLayoutGuard.swift:DisplayLayoutGuardTests.swift"
  "AXWatchdog.swift:AXWatchdogTests.swift"
  "WindowTextFinder.swift:WindowTextFinderTests.swift"
  "WindowPlacement.swift:WindowPlacementTests.swift"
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

# Multi-file pure checks: NativeRecordingTests & McpModeFlagsTests.
run_multi_check() {
  local name="$1"; shift
  local binary="$WORK/$name"
  if ! xcrun swiftc -parse-as-library -o "$binary" "$@" 2>"$binary.build.log"; then
    echo "FAIL build $name"; cat "$binary.build.log"; failed=1; return
  fi
  xattr -d com.apple.quarantine "$binary" 2>/dev/null || true
  if "$binary" >"$binary.log" 2>&1; then
    echo "ok   $name ($(grep -c '^ok' "$binary.log") checks)"
  else
    echo "FAIL $name"; grep -v '^ok' "$binary.log"; failed=1
  fi
}

run_multi_check "AXReliabilityTests.swift" \
  "$SRC/AXWatchdog.swift" "$SRC/AXReliability.swift" "$SRC/tests/AXReliabilityTests.swift"

run_multi_check "AXDropdownSelectorTests.swift" \
  "$SRC/AXWatchdog.swift" "$SRC/AXReliability.swift" "$SRC/WindowAXWindowMatch.swift" \
  "$SRC/AXDropdownSelector.swift" "$SRC/tests/AXDropdownSelectorTests.swift"

run_multi_check "AXClosedMenuTests.swift" \
  "$SRC/AXWatchdog.swift" "$SRC/AXReliability.swift" "$SRC/WindowAXWindowMatch.swift" \
  "$SRC/AXDropdownSelector.swift" "$SRC/AXClosedMenu.swift" "$SRC/tests/AXClosedMenuTests.swift"

run_multi_check "McpModeFlagsTests.swift" \
  "$SRC/HelperSafety.swift" "$SRC/NativeManifest.swift" "$SRC/WindowSettle.swift" "$SRC/McpObject.swift" "$SRC/McpNativeToolContract.swift" \
  "$SRC/OverlayOrder.swift" "$SRC/tests/McpModeFlagsTests.swift"

run_multi_check "NativeRecordingTests.swift" \
  -target "$(uname -m)-apple-macos13.0" \
  "$SRC/HelperSafety.swift" "$SRC/HostIdentity.swift" "$SRC/PidOwnership.swift" \
  "$SRC/FrameScale.swift" "$SRC/NativeRecording.swift" "$SRC/tests/NativeRecordingTests.swift"

# Settle fixtures: the state machine, the accessibility observer and the MCP session, each scenario as
# its own run (a scenario traps or exits non-zero when it fails).
run_fixture() {
  local name="$1" scenarios="$2"; shift 2
  local binary="$WORK/$name" passed=0 scenario
  if ! xcrun swiftc -parse-as-library -o "$binary" "$@" "$SRC/fixtures/$name.swift" 2>"$binary.build.log"; then
    echo "FAIL build $name"; cat "$binary.build.log"; failed=1; return
  fi
  xattr -d com.apple.quarantine "$binary" 2>/dev/null || true
  for scenario in $scenarios; do
    if "$binary" "$scenario" >"$binary.$scenario.log" 2>&1; then
      passed=$((passed + 1))
    else
      echo "FAIL $name $scenario"; cat "$binary.$scenario.log"; failed=1
    fi
  done
  [[ $passed -eq $(wc -w <<<"$scenarios") ]] && echo "ok   $name ($passed scenarios)"
  return 0
}

run_fixture WindowSettleFixture \
  "freshness dirty-final attribution deadline budget failures destruction cancellation invalidations noisy-ceiling resize page-load" \
  "$SRC/WindowSettle.swift"
run_fixture WindowAXFixture \
  "manifest filter attribution destruction coverage privacy no-focus calculator resize page-load sample-gate admission lifetime revision-count revision-doubt revision-ends revision-runloop" \
  "$SRC/HelperSafety.swift" "$SRC/WindowAXObserver.swift" "$SRC/NativeManifest.swift" "$SRC/WindowAXSystem.swift" "$SRC/AXRevision.swift" \
  "$SRC/McpDeltaReads.swift" "$SRC/McpObject.swift" "$SRC/WindowAXWindowMatch.swift" "$SRC/AXReliability.swift" "$SRC/AXWatchdog.swift"
run_fixture McpNativeFixture \
  "fresh dirty-final attribution deadline deadline-recovery cancel-recovery cancellation session-bytes busy observer-checks delayed-check interrupts sample-errors unsupported admission arguments noisy-ceiling degraded-recovery collisions opaque numeric-identity discovery delta-fast delta-refusals delta-overlap delta-silent delta-windows delta-held delta-order delta-teardown delta-discovery" \
  "$SRC/HelperSafety.swift" "$SRC/McpNativeSession.swift" "$SRC/McpDeltaReads.swift" "$SRC/McpNativeToolContract.swift" "$SRC/McpObject.swift" "$SRC/McpJsonSyntax.swift" \
  "$SRC/McpWire.swift" "$SRC/McpFraming.swift" "$SRC/NativeManifest.swift" "$SRC/WindowSettle.swift" \
  "$SRC/AXReliability.swift" "$SRC/AXWatchdog.swift"

# Full helper compile (macOS 13.0 deployment target) + nm -u ZERO private SPI audit.
ALL_SOURCES=()
while IFS= read -r f; do ALL_SOURCES+=("$f"); done < <(find "$SRC" -maxdepth 1 -name '*.swift' | LC_ALL=C sort)
ARCH="$(uname -m)"
FULL_BIN="$WORK/helper-nm-audit"
if ! xcrun swiftc -O -target "$ARCH-apple-macos13.0" -lbsm -o "$FULL_BIN" "${ALL_SOURCES[@]}" 2>"$FULL_BIN.build.log"; then
  echo "FAIL build full helper ($ARCH-apple-macos13.0)"; cat "$FULL_BIN.build.log"; failed=1
else
  # Audit undefined symbols: ZERO private SkyLight/CGS/SLPS/SLS/_AXUIElementGetWindow symbols.
  # Public CoreGraphics `CGSessionCopyCurrentDictionary` (CGSession.h) starts with `_CGS` by prefix only.
  PRIVATE_SYMS="$(nm -u "$FULL_BIN" | grep -E '(_CGS|_SLS|_SLPS|SkyLight|_AXUIElementGetWindow)' | grep -vx '_CGSessionCopyCurrentDictionary' || true)"
  if [[ -n "$PRIVATE_SYMS" ]]; then
    echo "FAIL nm -u private SPI audit found forbidden symbols:"
    echo "$PRIVATE_SYMS"
    failed=1
  else
    echo "ok   full helper compile ($ARCH-apple-macos13.0) + nm -u private SPI audit (0 private symbols)"
  fi
  # Source scan for dynamic dlsym references to forbidden private SPIs.
  FORBIDDEN_SRC="$(grep -rnE '(_AXUIElementGetWindow|SkyLight|CGSMainConnectionID|SLSMainConnectionID|_SLPS|SLPS)' "$SRC"/*.swift | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' || true)"
  if [[ -n "$FORBIDDEN_SRC" ]]; then
    echo "FAIL source private SPI audit found forbidden reference:"
    echo "$FORBIDDEN_SRC"
    failed=1
  else
    echo "ok   source private SPI audit (0 forbidden references)"
  fi
fi

# Compile NativeRecordingTests against NativeRecording + dependencies (uses test stub for HelperError/randomToken/focusedSecureField).
exit $failed
