// @vitest-environment jsdom
// What a person sees about each machine's link on the Fleet screen: the connection path the host reports (direct or
// through the relay) and GOAT 1's busy-first order (FleetPage.tsx:87-95, fleetLayout.ts:120-124 @ 916b5ccc1b2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../i18n/index.ts";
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
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

const idle = { running: 0, attention: 0, agents: [] };

// The host lists this machine first and the remotes by node id (goat2-host-mesh pen_links.rs machines.sort_by).
const fleet: FleetSnapshot = {
  machines: [
    { status: { machine: { nodeId: "a-local", name: "Mac Studio" }, state: "online", version: "1" }, sample, work: idle },
    {
      status: { machine: { nodeId: "b-node", name: "Zed Linux" }, state: "online", path: "direct", version: "1" },
      sample,
      work: idle,
    },
    {
      status: { machine: { nodeId: "c-node", name: "Build Mini" }, state: "online", path: "relay", version: "1" },
      sample,
      work: { running: 2, attention: 0, agents: [] },
    },
    {
      status: { machine: { nodeId: "d-node", name: "Attic PC" }, state: "offline", version: "1" },
      sample: null,
    },
  ],
};

let restoreShims: (() => void) | null = null;
const unmounts: Array<() => void> = [];

afterEach(() => {
  while (unmounts.length > 0) unmounts.pop()?.();
  restoreShims?.();
  restoreShims = null;
  setWebLocaleForTest(null);
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  document.body.innerHTML = "";
});

function mount(data: FleetSnapshot) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const shims = installGraphJsdomShims();
  restoreShims = shims.restore;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <V1I18n>
        <FleetScreen
          snapshot={data}
          unavailable={null}
          live
          tab="table"
          onTab={vi.fn()}
          selectedMachineId={null}
          onSelectMachine={vi.fn()}
          onOpenSettings={vi.fn()}
        />
      </V1I18n>,
    );
  });
  act(() => shims.flushResize());
  unmounts.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

const cell = (container: HTMLElement, id: string) =>
  container.querySelector<HTMLElement>(`[data-fleet-host-relay="${id}"]`)?.textContent;

const headers = (container: HTMLElement) =>
  [...container.querySelectorAll('[data-fleet-machines-table] [role="columnheader"]')].map((h) => h.textContent);

const rowNames = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLElement>("[data-fleet-machine-row]")].map((row) => row.dataset.fleetMachineRow);

describe("Fleet machine connection path", () => {
  it("says Connected for a remote whose path the host only assumed, Relay for a relayed one, and a dash for this machine and a machine that is away", () => {
    const container = mount(fleet);
    expect(headers(container)).toContain("Connection");
    expect(headers(container)).not.toContain("Relay");
    expect(cell(container, "a-local")).toBe("—");
    // goat2-host sends path "direct" for every connected remote it has no measurement for (pen_links.rs fleet machines),
    // so "direct" without a route is not shown as Direct (lane goat2_ts_p10_onboarding_flows slice 2).
    expect(cell(container, "b-node")).toBe("Connected");
    expect(cell(container, "b-node")).not.toContain("Direct");
    expect(cell(container, "c-node")).toBe("Relay");
    expect(cell(container, "d-node")).toBe("—");

    act(() => setWebLocaleForTest("ko"));
    expect(headers(container)).toContain("연결");
    expect(cell(container, "b-node")).toBe("연결됨");
    expect(cell(container, "c-node")).toBe("릴레이");
  });

  it("names a direct link with its route once the host reports one", () => {
    const routed: FleetSnapshot = {
      machines: [
        fleet.machines[0]!,
        { status: { machine: { nodeId: "e-node", name: "Office Mac" }, state: "online", path: "direct", directRoute: "tailscale", version: "1" }, sample, work: idle },
        { status: { machine: { nodeId: "f-node", name: "Den Mac" }, state: "online", path: "direct", directRoute: "lan", version: "1" }, sample, work: idle },
      ],
    };
    const container = mount(routed);
    expect(cell(container, "e-node")).toBe("Direct · Tailscale");
    expect(cell(container, "f-node")).toBe("Direct · LAN");
  });

  it("adds the relay bytes the host reports beside the path", () => {
    const withBytes = {
      machines: fleet.machines.map((machine) =>
        machine.status.machine.nodeId === "c-node" ? { ...machine, relayBytesToday: 2 * 1024 * 1024 } : machine,
      ),
    } as unknown as FleetSnapshot;
    const container = mount(withBytes);
    expect(cell(container, "c-node")).toBe("Relay · 2.1 MB");
    expect(cell(container, "b-node")).toBe("Connected");
  });

  it.each([99, 100, 101])("warns at the reported fleet and device thresholds: %i", (bytes) => {
    const data = { ...fleet, relay: { bytesToday: bytes, capBytes: 100, deviceWarningBytes: 100, perMachineBytes: { "d-node": bytes } } };
    const container = mount(data);
    expect(container.querySelector('[data-fleet-relay-warning]') !== null).toBe(bytes >= 100);
    expect(container.querySelector('[data-fleet-device-relay-warning="d-node"]') !== null).toBe(bytes >= 100);
    expect(cell(container, "b-node")).toBe("Connected");
  });

  it.each([0, undefined])("does not warn when thresholds are disabled or missing: %s", (threshold) => {
    const data = { ...fleet, relay: { bytesToday: 100, capBytes: threshold, deviceWarningBytes: threshold, perMachineBytes: { "d-node": 100 } } };
    const container = mount(data as unknown as Parameters<typeof mount>[0]);
    expect(container.querySelector('[data-fleet-relay-warning]')).toBeNull();
    expect(container.querySelector('[data-fleet-device-relay-warning]')).toBeNull();
  });

  it("names the relay under a relayed machine in the graph, as GOAT 1 names its Pen machines (via …)", () => {
    const container = mount(fleet);
    const nodeTexts = (name: string) => {
      const node = [...container.querySelectorAll("svg [data-fleet-machine-node]")].find((g) =>
        g.getAttribute("aria-label")?.startsWith(name + ","),
      );
      return [...(node?.querySelectorAll(":scope > text") ?? [])].map((t) => t.textContent);
    };
    expect(nodeTexts("Build Mini")).toContain("via relay");
    expect(nodeTexts("Zed Linux")).not.toContain("via relay");
    expect(nodeTexts("Zed Linux")).toContain("Zed Linux");
  });
});

describe("Fleet machine order", () => {
  it("lists machines with work first, then this machine, then the rest by name", () => {
    const container = mount(fleet);
    // Host order is a-local, b-node (Zed Linux), c-node (Build Mini, 2 running), d-node (Attic PC).
    expect(rowNames(container)).toEqual(["c-node", "a-local", "d-node", "b-node"]);
  });
});
