// @vitest-environment jsdom
// What a person sees in the Fleet table's Version and Providers columns, from the shared fleet update check
// (v1 parity: hostStatusView.ts "GOAT <v>", versionSkew.ts behind-latest, provider behind_latest @ 916b5ccc1b2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { parseFleetUpdateCheckResult, type FleetUpdateCheckResult } from "../../../../host/fleetUpdateRpc.ts";
import { V1I18n } from "../i18n.tsx";
import { FleetScreen } from "./FleetScreen.tsx";
import { installGraphJsdomShims } from "./fleetTestShims.ts";

const since = "2026-11-29T00:00:00.000Z";
const sample: HostSample = {
  cpuPercent: 18,
  memoryUsedBytes: 8,
  memoryTotalBytes: 16,
  loadPerCore: 0.3,
  disk: { level: "ok", since, availableBytes: 50, totalBytes: 100 },
  maxThreads: null,
  heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.3, eventLoopDelayMs: null },
  admission: { running: 2, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

const snapshot: FleetSnapshot = {
  machines: [
    { status: { machine: { nodeId: "dev-local", name: "This Mac" }, state: "online", version: "0.1.20-nightly.20261203.442" }, sample },
    { status: { machine: { nodeId: "dev-mini", name: "Build Mini" }, state: "online", version: "0.1.19" }, sample },
    { status: { machine: { nodeId: "dev-cc", name: "cc-07" }, state: "offline", version: "0.1.20" } },
  ],
};

// The host's wire shape (crates/goat2-contracts/src/fleet_update.rs), parsed the way the probe parses it.
const wire = {
  checkedAt: "2026-12-05T00:00:00Z",
  appAndServers: [
    { id: "local:server", host: "local", machineLabel: "This machine", platform: "darwin-arm64", isLocal: true, kind: "host_server",
      currentVersion: "0.1.20-nightly.20261203.442", availableVersion: "0.1.20-nightly.20261203.442", updateAvailable: false, selectable: false, reason: "up_to_date" },
    { id: "dev-mini:server", host: "goat2-pen-build-mini", machineLabel: "Build Mini", platform: "linux-x64", isLocal: false, kind: "host_server",
      currentVersion: "0.1.19", availableVersion: "0.1.20-nightly.20261203.445", updateAvailable: true, selectable: true },
  ],
  runtimes: [
    { id: "local:codex", host: "local", machineLabel: "This machine", runtime: "codex", kind: "provider_cli", openCodexRole: null,
      currentVersion: "0.174.0", availableVersion: "0.175.0", updateAvailable: true, selectable: true },
    { id: "local:claude", host: "local", machineLabel: "This machine", runtime: "claude", kind: "provider_cli", openCodexRole: null,
      currentVersion: "2.1.3", availableVersion: "2.1.3", updateAvailable: false, selectable: false, reason: "up_to_date" },
    { id: "dev-mini:codex", host: "goat2-pen-build-mini", machineLabel: "Build Mini", runtime: "codex", kind: "provider_cli", openCodexRole: null,
      currentVersion: "0.175.0", availableVersion: "0.175.0", updateAvailable: false, selectable: false, reason: "up_to_date" },
  ],
};

let cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0)) fn();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mount(updateCheck: FleetUpdateCheckResult | null) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const shims = installGraphJsdomShims();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <V1I18n>
        <FleetScreen snapshot={snapshot} unavailable={null} live tab="table" onTab={vi.fn()} selectedMachineId={null}
          onSelectMachine={vi.fn()} onOpenSettings={vi.fn()} updateCheck={updateCheck} />
      </V1I18n>,
    );
  });
  act(() => shims.flushResize());
  cleanup.push(() => { act(() => root.unmount()); container.remove(); shims.restore(); });
  const row = (id: string) => container.querySelector(`[data-fleet-machine-row="${id}"]`);
  return { container, row };
}

describe("Fleet table versions", () => {
  it("shows each machine's GOAT version and whether it is behind the latest Nightly", () => {
    const check = parseFleetUpdateCheckResult(wire);
    expect(check).not.toBeNull();
    const { container, row } = mount(check);
    const headers = [...container.querySelectorAll('[role="columnheader"]')].map((h) => h.textContent);
    expect(headers).toContain("Version");
    expect(headers).toContain("Providers");

    const local = row("dev-local")?.querySelector("[data-fleet-version]");
    expect(local?.textContent).toContain("GOAT 0.1.20 Nightly 442");
    expect(local?.textContent).toContain("Up to date");

    const mini = row("dev-mini")?.querySelector("[data-fleet-version]");
    expect(mini?.textContent).toContain("GOAT 0.1.19");
    expect(mini?.textContent).toContain("0.1.20 Nightly 445 available");

    // Not checked (offline, no row): the version the machine last reported, no claim about latest.
    const cc = row("dev-cc")?.querySelector("[data-fleet-version]");
    expect(cc?.textContent).toBe("GOAT 0.1.20");
  });

  it("lists each machine's provider versions and how many are behind", () => {
    const { row } = mount(parseFleetUpdateCheckResult(wire));
    const local = row("dev-local")?.querySelector("[data-fleet-providers]");
    expect(local?.textContent).toContain("Codex 0.174.0 → 0.175.0");
    expect(local?.textContent).toContain("Claude 2.1.3");
    expect(local?.textContent).toContain("1 update available");

    const mini = row("dev-mini")?.querySelector("[data-fleet-providers]");
    expect(mini?.textContent).toContain("Codex 0.175.0");
    expect(mini?.textContent).toContain("Up to date");

    expect(row("dev-cc")?.querySelector("[data-fleet-providers]")?.textContent).toBe("—");
  });

  it("shows only the reported GOAT version before any update check answered", () => {
    const { row } = mount(null);
    expect(row("dev-mini")?.querySelector("[data-fleet-version]")?.textContent).toBe("GOAT 0.1.19");
    expect(row("dev-mini")?.querySelector("[data-fleet-providers]")?.textContent).toBe("—");
  });
});

