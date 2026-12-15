import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { createGoat2FleetAdapter } from "./fleetAdapter.ts";
import { FleetMachinesTable } from "./FleetMachinesTable.tsx";
import type { FleetMachineVersions } from "./fleetVersions.ts";

const since = "2026-12-06T00:00:00.000Z";
const sample: HostSample = {
  cpuPercent: 28,
  memoryUsedBytes: 24 * 1024 * 1024 * 1024,
  memoryTotalBytes: 32 * 1024 * 1024 * 1024,
  loadPerCore: 0.42,
  disk: { level: "ok", since, availableBytes: 260 * 1024 * 1024 * 1024, totalBytes: 1000 * 1024 * 1024 * 1024 },
  maxThreads: null,
  heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.42, eventLoopDelayMs: null },
  admission: { running: 3, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

const snapshot = {
  homeMachineId: "local-studio",
  relay: {
    bytesToday: 137_100_000,
    capBytes: 1_000_000_000,
    perMachineBytes: {
      "local-studio": 67_500_000,
      "remote-mini": 69_600_000,
      "remote-linux": 42_100_000,
    },
  },
  machines: [
    {
      status: {
        machine: { nodeId: "local-studio", name: "Studio Mac" },
        state: "online",
        version: "goat2-v0.1.0-nightly.20261206.442",
      },
      sample,
      work: { running: 2, attention: 0, agents: [] },
    },
    {
      status: {
        machine: { nodeId: "remote-mini", name: "Build Mini" },
        state: "online",
        enabled: true,
        path: "relay",
        link: { phase: "reconnecting", reason: "timeout", retryAt: 1800000000000 },
        version: "goat2-v0.1.0-nightly.20261206.440",
      },
      sample: { ...sample, loadPerCore: null },
      work: { running: 1, attention: 0, agents: [] },
    },
    {
      status: {
        machine: { nodeId: "remote-linux", name: "GPU Worker" },
        state: "offline",
        enabled: true,
        link: { phase: "reconnecting", reason: "unreachable", retryAt: 1800000000000 },
        version: "goat2-v0.1.0-nightly.20261206.439",
      },
      sample,
      work: { running: 0, attention: 0, agents: [] },
    },
  ],
} as unknown as FleetSnapshot;

const versions: ReadonlyMap<string, FleetMachineVersions> = new Map([
  [
    "local-studio",
    {
      goat: "goat2-v0.1.0-nightly.20261206.442",
      goatState: "current",
      goatLatest: null,
      providers: [
        { label: "Codex", current: "0.174.0", latest: "0.175.0" },
        { label: "Claude", current: "2.1.3", latest: null },
      ],
    },
  ],
  [
    "remote-mini",
    {
      goat: "goat2-v0.1.0-nightly.20261206.440",
      goatState: "behind",
      goatLatest: "goat2-v0.1.0-nightly.20261206.442",
      providers: [
        { label: "Codex", current: "0.175.0", latest: null },
        { label: "Claude", current: "2.1.3", latest: null },
      ],
    },
  ],
  [
    "remote-linux",
    {
      goat: "goat2-v0.1.0-nightly.20261206.439",
      goatState: "unknown",
      goatLatest: null,
      providers: [],
    },
  ],
]);

function makeHostValue(): HostContextValue {
  const client = {
    getSnapshot: () => ({ connection: "open" }),
    command: vi.fn().mockResolvedValue({ ok: true }),
    setDocumentHidden: () => {},
  } as unknown as HostClient;
  return { client, now: () => new Date("2026-12-06T00:00:00.000Z"), desktop: false, build: null };
}

async function flushFrames(): Promise<void> {
  if (typeof document !== "undefined" && "fonts" in document) {
    await document.fonts.ready;
  }
  await new Promise<void>((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
  });
}

let activeCleanup: (() => void) | null = null;

afterEach(() => {
  activeCleanup?.();
  activeCleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

describe("FleetMachinesTable layout geometry (Settings-pane 1000px & full 1380px)", () => {
  it.each([1000, 1380])(
    "keeps On, Retry now, Settings…, and menu on one single non-wrapping line without row or column overlap at %ipx",
    async (containerWidth) => {
      const host = document.createElement("div");
      host.style.margin = "0";
      host.style.padding = "0";
      host.style.width = `${containerWidth}px`;
      document.body.appendChild(host);
      const root = createRoot(host);
      activeCleanup = () => {
        root.unmount();
        host.remove();
      };

      const view = createGoat2FleetAdapter(() => Date.parse(since))(snapshot, true, false);
      const hostValue = makeHostValue();

      root.render(
        <V1I18n>
          <HostProvider value={hostValue}>
            <FleetMachinesTable
              view={view}
              live
              versions={versions}
              selected={null}
              hostControls={{}}
              statusNotice={null}
              onSelect={vi.fn()}
              onOpenSettings={vi.fn()}
              dotOf={() => "var(--goat2-fleet-online, #34C759)"}
              machineLine={() => "Offline"}
            />
          </HostProvider>
        </V1I18n>,
      );

      await flushFrames();

      const table = host.querySelector<HTMLElement>("[data-fleet-machines-table]");
      expect(table).not.toBeNull();
      const tableRect = table!.getBoundingClientRect();
      expect(tableRect.width, `table should fit cleanly within ${containerWidth}px without horizontal overflow`).toBeLessThanOrEqual(containerWidth + 1);

      const headers = [...table!.querySelectorAll<HTMLElement>('[role="columnheader"]')];
      expect(headers.length).toBe(9);
      const machineHeaderRect = headers[0]!.getBoundingClientRect();
      const loadHeaderRect = headers[2]!.getBoundingClientRect();
      const memoryHeaderRect = headers[3]!.getBoundingClientRect();
      const diskHeaderRect = headers[4]!.getBoundingClientRect();
      const connectionHeaderRect = headers[7]!.getBoundingClientRect();
      const actionsHeaderRect = headers[8]!.getBoundingClientRect();

      // Balanced column proportions: compact meters and non-bloated Machine column.
      expect(machineHeaderRect.width).toBeLessThanOrEqual(containerWidth * 0.25);
      expect(loadHeaderRect.width).toBeLessThanOrEqual(96);
      expect(memoryHeaderRect.width).toBeLessThanOrEqual(96);
      expect(diskHeaderRect.width).toBeLessThanOrEqual(96);

      // Strips redundant `goat2-` prefix on nightly tags while keeping "GOAT <version>" contract.
      const localVersionText = table!.querySelector('[data-fleet-machine-row="local-studio"] [data-fleet-version]')?.textContent ?? "";
      expect(localVersionText).toContain("GOAT 0.1.0 Nightly 442");
      expect(localVersionText).not.toContain("goat2-");

      const rows = [...table!.querySelectorAll<HTMLElement>("[data-fleet-machine-row]")];
      expect(rows.length).toBe(3);
      const meters = (id: string) =>
        [...table!.querySelectorAll(`[data-fleet-machine-row="${id}"] [data-fleet-percent]`)].map((el) => el.textContent);
      expect(headers[2]?.textContent).toBe("Load / CPU");
      expect(meters("local-studio")).toEqual(["42%", "75%", "74%"]);
      expect(meters("remote-mini")).toEqual(["28%", "75%", "74%"]);

      // Zero vertical overlap between adjacent rows.
      for (let i = 0; i < rows.length - 1; i++) {
        const curr = rows[i]!.getBoundingClientRect();
        const next = rows[i + 1]!.getBoundingClientRect();
        expect(curr.bottom, `row ${i} overlaps row ${i + 1}`).toBeLessThanOrEqual(next.top + 0.5);
      }

      // Inspect every row's action controls and Connection cell alignment.
      let checkedFullActionCluster = 0;
      for (const row of rows) {
        const id = row.dataset.fleetMachineRow ?? "unknown";
        const rowRect = row.getBoundingClientRect();
        const cells = [...row.querySelectorAll<HTMLElement>(':scope > [role="cell"]')];
        expect(cells.length).toBe(9);

        const connectionCell = cells[7]!;
        const actionsCell = cells[8]!;
        const connRect = connectionCell.getBoundingClientRect();
        const actionsRect = actionsCell.getBoundingClientRect();

        // Header alignment with body cells.
        expect(Math.abs(connectionHeaderRect.left - connRect.left), `${id} Connection left alignment`).toBeLessThanOrEqual(2);
        expect(Math.abs(connectionHeaderRect.right - connRect.right), `${id} Connection right alignment`).toBeLessThanOrEqual(2);
        expect(Math.abs(actionsHeaderRect.left - actionsRect.left), `${id} Actions left alignment`).toBeLessThanOrEqual(2);

        // Zero horizontal overlap between Connection cell and Actions cell.
        expect(connRect.right, `${id} Connection overlaps Actions`).toBeLessThanOrEqual(actionsRect.left + 0.5);

        const controls = [...actionsCell.querySelectorAll<HTMLButtonElement>("button")];
        expect(controls.length).toBeGreaterThanOrEqual(2);

        const hasSwitch = actionsCell.querySelector('[role="switch"]') !== null;
        const hasRetry = actionsCell.querySelector("[data-machine-retry]") !== null;
        if (hasSwitch && hasRetry) {
          checkedFullActionCluster++;
          expect(controls.length).toBe(4);
        }

        const firstRect = controls[0]!.getBoundingClientRect();
        const firstCenterY = (firstRect.top + firstRect.bottom) / 2;

        for (let i = 0; i < controls.length; i++) {
          const btn = controls[i]!;
          const rect = btn.getBoundingClientRect();
          const centerY = (rect.top + rect.bottom) / 2;

          // Single horizontal line (zero wrapping), consistent height, and strictly contained within the row.
          expect(Math.abs(centerY - firstCenterY), `${id} control ${i} wrapped vertically`).toBeLessThanOrEqual(2);
          expect(Math.abs(rect.height - firstRect.height), `${id} control ${i} mismatched button height`).toBeLessThanOrEqual(2);
          expect(rect.top, `${id} control ${i} overflows top of row`).toBeGreaterThanOrEqual(rowRect.top - 0.5);
          expect(rect.bottom, `${id} control ${i} overflows bottom of row`).toBeLessThanOrEqual(rowRect.bottom + 0.5);
          expect(rect.left, `${id} control ${i} overflows left of Actions cell`).toBeGreaterThanOrEqual(actionsRect.left - 0.5);
          expect(rect.right, `${id} control ${i} overflows right of table`).toBeLessThanOrEqual(tableRect.right + 0.5);
          // No collision with Connection cell.
          expect(connRect.right, `${id} Connection overlaps control ${i}`).toBeLessThanOrEqual(rect.left + 0.5);

          if (i > 0) {
            const prevRect = controls[i - 1]!.getBoundingClientRect();
            expect(prevRect.right, `${id} control ${i - 1} overlaps control ${i}`).toBeLessThanOrEqual(rect.left + 0.5);
          }
        }
      }

      // Ensure our fixture exercised rows with all 4 controls: On, Retry now, Settings…, and ⋯.
      expect(checkedFullActionCluster).toBe(2);
    },
  );

  it("keeps Korean localized action controls on one non-wrapping line inside 1000px Settings width", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const host = document.createElement("div");
    host.style.margin = "0";
    host.style.padding = "0";
    host.style.width = "1000px";
    document.body.appendChild(host);
    const root = createRoot(host);
    activeCleanup = () => {
      root.unmount();
      host.remove();
    };

    const view = createGoat2FleetAdapter(() => Date.parse(since))(snapshot, true, false);
    const hostValue = makeHostValue();

    root.render(
      <V1I18n>
        <HostProvider value={hostValue}>
          <FleetMachinesTable
            view={view}
            live
            versions={versions}
            selected={null}
            hostControls={{}}
            statusNotice={null}
            onSelect={vi.fn()}
            onOpenSettings={vi.fn()}
            dotOf={() => "var(--goat2-fleet-online, #34C759)"}
            machineLine={() => "오프라인"}
          />
        </HostProvider>
      </V1I18n>,
    );

    await flushFrames();

    const row = host.querySelector<HTMLElement>('[data-fleet-machine-row="remote-mini"]');
    expect(row).not.toBeNull();
    const rowRect = row!.getBoundingClientRect();
    const cells = [...row!.querySelectorAll<HTMLElement>(':scope > [role="cell"]')];
    const connRect = cells[7]!.getBoundingClientRect();
    const actionsCell = cells[8]!;
    const controls = [...actionsCell.querySelectorAll<HTMLButtonElement>("button")];
    expect(controls.length).toBe(4);
    const firstRect = controls[0]!.getBoundingClientRect();
    const firstCenterY = (firstRect.top + firstRect.bottom) / 2;

    for (let i = 0; i < controls.length; i++) {
      const rect = controls[i]!.getBoundingClientRect();
      expect(Math.abs((rect.top + rect.bottom) / 2 - firstCenterY)).toBeLessThanOrEqual(2);
      expect(rect.top).toBeGreaterThanOrEqual(rowRect.top - 0.5);
      expect(rect.bottom).toBeLessThanOrEqual(rowRect.bottom + 0.5);
      expect(connRect.right).toBeLessThanOrEqual(rect.left + 0.5);
      if (i > 0) {
        expect(controls[i - 1]!.getBoundingClientRect().right).toBeLessThanOrEqual(rect.left + 0.5);
      }
    }
  });

  it("scrolls horizontally without crushing columns at 820px and keeps virtualized header/row columns aligned", async () => {
    const manySnapshot = {
      machines: Array.from({ length: 16 }, (_, i) => ({
        status: {
          machine: { nodeId: `peer-${i}`, name: `Peer ${String(i).padStart(2, "0")}` },
          state: i === 0 ? "online" : "offline",
          enabled: true,
          link: { phase: "reconnecting", reason: "timeout", retryAt: 1800000000000 },
          version: "goat2-v0.1.0-nightly.20261206.442",
        },
        sample,
        work: { running: i % 3, attention: 0, agents: [] },
      })),
    } as unknown as FleetSnapshot;

    const host = document.createElement("div");
    host.style.margin = "0";
    host.style.padding = "0";
    host.style.width = "820px";
    document.body.appendChild(host);
    const root = createRoot(host);
    activeCleanup = () => {
      root.unmount();
      host.remove();
    };

    const view = createGoat2FleetAdapter(() => Date.parse(since))(manySnapshot, true, false);
    const hostValue = makeHostValue();

    root.render(
      <V1I18n>
        <HostProvider value={hostValue}>
          <FleetMachinesTable
            view={view}
            live
            versions={versions}
            selected={null}
            hostControls={{}}
            statusNotice={null}
            onSelect={vi.fn()}
            onOpenSettings={vi.fn()}
            dotOf={() => "var(--goat2-fleet-online, #34C759)"}
            machineLine={() => "Offline"}
          />
        </HostProvider>
      </V1I18n>,
    );

    await flushFrames();

    const scrollWrap = host.querySelector<HTMLElement>("[data-fleet-machines-scroll]");
    const table = host.querySelector<HTMLElement>("[data-fleet-machines-table]");
    expect(scrollWrap).not.toBeNull();
    expect(table).not.toBeNull();
    // Overflow fallback activates cleanly instead of crushing columns below 1000px.
    expect(scrollWrap!.scrollWidth).toBeGreaterThan(820);

    const headers = [...table!.querySelectorAll<HTMLElement>('[role="columnheader"]')];
    const actionsHeaderRect = headers[8]!.getBoundingClientRect();
    const row = table!.querySelector<HTMLElement>('[data-fleet-machine-row="peer-1"]');
    expect(row).not.toBeNull();
    const cells = [...row!.querySelectorAll<HTMLElement>(':scope > [role="cell"]')];
    const connRect = cells[7]!.getBoundingClientRect();
    const actionsCell = cells[8]!;
    const actionsRect = actionsCell.getBoundingClientRect();
    expect(Math.abs(actionsHeaderRect.left - actionsRect.left)).toBeLessThanOrEqual(2);
    expect(connRect.right).toBeLessThanOrEqual(actionsRect.left + 0.5);

    const controls = [...actionsCell.querySelectorAll<HTMLButtonElement>("button")];
    expect(controls.length).toBe(4);
    const firstRect = controls[0]!.getBoundingClientRect();
    const firstCenterY = (firstRect.top + firstRect.bottom) / 2;
    for (let i = 0; i < controls.length; i++) {
      const rect = controls[i]!.getBoundingClientRect();
      expect(Math.abs((rect.top + rect.bottom) / 2 - firstCenterY)).toBeLessThanOrEqual(2);
      if (i > 0) {
        expect(controls[i - 1]!.getBoundingClientRect().right).toBeLessThanOrEqual(rect.left + 0.5);
      }
    }
  });
});
