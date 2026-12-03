#!/usr/bin/env bash
# Real iOS Simulator proof for the Device panel (apps/web/e2e/device-panel.real.spec.ts). macOS only and opt-in:
# nothing runs it in CI; Linux CI covers the same service, proxy, ticket and release paths with the fake device host
# (crates/goat2-host-device/src/device/seam_tests.rs).
#
# It builds target/debug/goat2-host, uses an already booted iOS Simulator or boots the shared "GOAT Dev iPhone"
# (AGENTS.md section 8: reuse, never create one per task; override with GOAT2_DEVICE_SIM_NAME), runs the Playwright
# spec with GOAT2_DEVICE_E2E_REQUIRE=1 so a missing simulator fails instead of skipping, and shuts down only a
# simulator this script booted. Extra arguments go to "playwright test".
set -euo pipefail

[[ "$(uname -s)" == Darwin ]] || { echo "device-real-e2e: macOS only (needs Xcode's iOS Simulator)" >&2; exit 2; }
command -v xcrun >/dev/null || { echo "device-real-e2e: xcrun not found; install Xcode" >&2; exit 2; }
command -v node >/dev/null || { echo "device-real-e2e: node not found" >&2; exit 2; }

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SIM_NAME="${GOAT2_DEVICE_SIM_NAME:-GOAT Dev iPhone}"
cd "$REPO"
scripts/disk-preflight.sh

# Prints the UDID of the first booted iOS Simulator ("booted") or of the available one named $2 ("named").
sim_udid() {
  xcrun simctl list devices available --json | node -e '
    const [mode, name] = process.argv.slice(1);
    let raw = "";
    process.stdin.on("data", (chunk) => (raw += chunk)).on("end", () => {
      const sims = Object.entries(JSON.parse(raw).devices)
        .filter(([runtime]) => runtime.includes("iOS"))
        .flatMap(([, list]) => list);
      const hit = mode === "booted" ? sims.find((d) => d.state === "Booted") : sims.find((d) => d.name === name);
      process.stdout.write(hit ? hit.udid : "");
    });
  ' "$1" "${2:-}"
}

BOOTED_HERE=""
cleanup() {
  if [[ -n "$BOOTED_HERE" ]]; then
    xcrun simctl shutdown "$BOOTED_HERE" || true
  fi
}
trap cleanup EXIT

if [[ -z "$(sim_udid booted)" ]]; then
  udid="$(sim_udid named "$SIM_NAME")"
  if [[ -z "$udid" ]]; then
    echo "device-real-e2e: no iOS Simulator is booted and none is named '$SIM_NAME'." >&2
    echo "Create the shared one once: xcrun simctl create '$SIM_NAME' <device type> <iOS runtime>" >&2
    exit 1
  fi
  echo "device-real-e2e: booting '$SIM_NAME'"
  BOOTED_HERE="$udid"
  xcrun simctl bootstatus "$udid" -b
fi

cargo build -p goat2-host --bin goat2-host --locked
cd apps/web
GOAT2_DEVICE_E2E_REQUIRE=1 pnpm exec playwright test -c playwright.device-real.config.ts "$@"
