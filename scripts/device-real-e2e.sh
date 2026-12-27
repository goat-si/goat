#!/usr/bin/env bash
# Real iOS Simulator proof for the Device panel (apps/web/e2e/device-panel.real.spec.ts). macOS only and opt-in:
# nothing runs it in CI; Linux CI covers the same service, proxy, ticket and release paths with the fake device host
# (crates/goat2-host-device/src/device/seam_tests.rs).
#
# It builds target/debug/goat2-host, boots the shared "GOAT Dev iPhone" (AGENTS.md section 8: reuse it, never create
# one per task; GOAT2_DEVICE_SIM_NAME overrides the name), runs the Playwright spec against exactly that simulator
# (GOAT2_DEVICE_SIM_UDID) with GOAT2_DEVICE_E2E_REQUIRE=1 so a missing simulator fails instead of skipping, and at the
# end shuts down that simulator only, and only when this run booted it (section 8). Extra arguments go to "playwright test".
set -euo pipefail

[[ "$(uname -s)" == Darwin ]] || { echo "device-real-e2e: macOS only (needs Xcode's iOS Simulator)" >&2; exit 2; }
command -v xcrun >/dev/null || { echo "device-real-e2e: xcrun not found; install Xcode" >&2; exit 2; }
command -v node >/dev/null || { echo "device-real-e2e: node not found" >&2; exit 2; }

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SIM_NAME="${GOAT2_DEVICE_SIM_NAME:-GOAT Dev iPhone}"
cd "$REPO"
scripts/disk-preflight.sh

# Prints the UDID of the available iOS Simulator named $1.
sim_udid_named() {
  xcrun simctl list devices available --json | node -e '
    const [name] = process.argv.slice(1);
    let raw = "";
    process.stdin.on("data", (chunk) => (raw += chunk)).on("end", () => {
      const sims = Object.entries(JSON.parse(raw).devices)
        .filter(([runtime]) => runtime.includes("iOS"))
        .flatMap(([, list]) => list);
      const hit = sims.find((d) => d.name === name);
      process.stdout.write(hit ? hit.udid : "");
    });
  ' "$1"
}

UDID="$(sim_udid_named "$SIM_NAME")"
if [[ -z "$UDID" ]]; then
  echo "device-real-e2e: no available iOS Simulator named '$SIM_NAME'." >&2
  echo "Create the shared one once: xcrun simctl create '$SIM_NAME' <device type> <iOS runtime>" >&2
  exit 1
fi
# simctl boot succeeds only for the run that boots the simulator, so one that someone else booted is left running.
if boot_error="$(xcrun simctl boot "$UDID" 2>&1)"; then
  trap 'xcrun simctl shutdown "$UDID" || true' EXIT
elif [[ "$boot_error" != *"current state: Boot"* ]]; then   # Booted or Booting
  echo "device-real-e2e: cannot boot '$SIM_NAME': $boot_error" >&2
  exit 1
fi
echo "device-real-e2e: using '$SIM_NAME'"
xcrun simctl bootstatus "$UDID" -b

cargo build -p goat2-host --bin goat2-host --locked
cd apps/web
GOAT2_DEVICE_E2E_REQUIRE=1 GOAT2_DEVICE_SIM_UDID="$UDID" \
  pnpm exec playwright test -c playwright.device-real.config.ts "$@"
