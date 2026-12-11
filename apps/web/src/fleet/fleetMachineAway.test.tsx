// @vitest-environment jsdom
// P0 UNVERIFIED "A linked machine shows Nothing running when it is not connected" (docs/backlog/P0.md): reproduce the
// GOAT 2 Fleet machine-card path (FleetScreen.tsx machineLine) for a machine that is offline, switched off (host down,
// Pen up) or in a state this client does not know, each still carrying the counters of its last reading. GOAT 1 shows
// "Nothing running on this machine." only for a selected machine whose work list is empty (FleetPage.tsx:234 @
// 916b5ccc1b2); a machine that does not answer must say why, never a run count.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { V1I18n } from "../i18n.tsx";
import { FleetScreen, FleetSidebar } from "./FleetScreen.tsx";
import { installGraphJsdomShims } from "./fleetTestShims.ts";

const since = "2026-12-03T00:00:00.000Z";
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
const idleWork = { running: 0, attention: 0, agents: [] };

/** This Mac online; three linked machines that do not answer, each with its last reading and counters. */
const snapshot = {
  machines: [
    { status: { machine: { nodeId: "home", name: "Studio" }, state: "online", version: "1" }, sample, work: idleWork },
    { status: { machine: { nodeId: "w-off", name: "Worker Offline" }, state: "offline", version: "1" }, sample, work: idleWork },
    { status: { machine: { nodeId: "w-down", name: "Worker Down" }, state: "goat_off", version: "1" }, sample, work: idleWork },
    { status: { machine: { nodeId: "w-new", name: "Worker Unbound" }, state: "unbound", version: "1" }, sample, work: idleWork },
  ],
} as unknown as FleetSnapshot;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function mount(node: React.ReactNode): HTMLElement {
  const shims = installGraphJsdomShims();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => root.render(<V1I18n>{node}</V1I18n>));
  cleanup = () => {
    act(() => root.unmount());
    shims.restore();
  };
  return container;
}

/** The sidebar row's text for a machine: its name and its status line. */
function sidebarLine(container: HTMLElement, name: string): string {
  const row = [...container.querySelectorAll("button")].find((b) => (b.textContent ?? "").startsWith(name));
  return (row?.textContent ?? "").slice(name.length);
}

describe("a linked machine that is not connected never reads as idle (P0)", () => {
  it("says why each non-answering machine is away in the sidebar, never a run count", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const container = mount(
      <FleetSidebar snapshot={snapshot} live={true} selectedMachineId="w-off" onSelectMachine={vi.fn()} onOpenSettings={vi.fn()} />,
    );
    expect(sidebarLine(container, "Studio")).toContain("0 running");
    expect(sidebarLine(container, "Worker Offline")).toBe("Offline");
    expect(sidebarLine(container, "Worker Down")).toBe("Switched off");
    expect(sidebarLine(container, "Worker Unbound")).not.toMatch(/running/i);
    expect(container.textContent).not.toMatch(/Nothing running/);
  });

  it("shows no run count for a machine that does not answer in the table, with overview and with an offline machine selected", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const allContainer = mount(
      <FleetScreen
        snapshot={snapshot}
        unavailable={null}
        live={true}
        tab="table"
        onTab={vi.fn()}
        selectedMachineId={null}
        onSelectMachine={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );
    expect(allContainer.textContent).not.toMatch(/Nothing running/);
    for (const name of ["Worker Offline", "Worker Down", "Worker Unbound"]) {
      const row = [...allContainer.querySelectorAll("tr, [role='row']")].find((r) => (r.textContent ?? "").includes(name));
      expect(row, name).toBeDefined();
      expect(row?.textContent ?? "", name).not.toMatch(/\b0 running\b/);
    }
    cleanup?.();
    cleanup = null;
    document.body.innerHTML = "";

    const selectedContainer = mount(
      <FleetScreen
        snapshot={snapshot}
        unavailable={null}
        live={true}
        tab="table"
        onTab={vi.fn()}
        selectedMachineId="w-off"
        onSelectMachine={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );
    expect(selectedContainer.textContent).not.toMatch(/Nothing running/);
    const offlineRow = [...selectedContainer.querySelectorAll("tr, [role='row']")].find((r) =>
      (r.textContent ?? "").includes("Worker Offline"),
    );
    expect(offlineRow, "Worker Offline").toBeDefined();
    expect(offlineRow?.textContent ?? "", "Worker Offline").not.toMatch(/\b0 running\b/);
  });
});
