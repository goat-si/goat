// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { createGoat2FleetAdapter } from "./fleetAdapter";
import { FleetAnalysis } from "./FleetAnalysis";

const since = "2026-11-29T00:00:00.000Z";
const sample: HostSample = {
  cpuPercent: 42,
  memoryUsedBytes: 12,
  memoryTotalBytes: 16,
  loadPerCore: 0.65,
  disk: { level: "ok", since, availableBytes: 50, totalBytes: 100 },
  maxThreads: null,
  heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.65, eventLoopDelayMs: null },
  admission: { running: 3, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function setInputValue(input: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function mountAnalysis(
  snapshot: FleetSnapshot,
  options: {
    readonly onOpenSettings?: (id: string) => void;
    readonly onCordonMachine?: ((id: string, cordoned: boolean) => void) | undefined;
    readonly onDrainMachine?: ((id: string, draining: boolean) => void) | undefined;
  } = {},
) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const view = createGoat2FleetAdapter(() => Date.UTC(2026, 10, 30, 12, 0, 0))(snapshot, true);
  const onOpenSettings = options.onOpenSettings ?? vi.fn();

  act(() => {
    root.render(
      <FleetAnalysis
        view={view}
        live={true}
        unavailable={null}
        tabs={<div role="tablist" />}
        onOpenSettings={onOpenSettings}
        onCordonMachine={options.onCordonMachine}
        onDrainMachine={options.onDrainMachine}
      />,
    );
  });

  const unmount = () => {
    act(() => {
      root.unmount();
    });
    container.remove();
  };
  cleanups.push(unmount);
  return { container, onOpenSettings, unmount };
}

describe("FleetAnalysis responsive grid, summary strip, overflow actions, and virtualization", () => {
  const unreportedSnapshot: FleetSnapshot = {
    machines: [
      {
        status: { machine: { nodeId: "dev-1", name: "Primary Studio" }, state: "online" as const, version: "1" },
        sample,
      },
      {
        status: { machine: { nodeId: "dev-2", name: "Linux Build" }, state: "offline" as const, version: "1" },
        sample: null,
      },
    ],
  };

  const sampleSnapshot = {
    home: { nodeId: "dev-1", name: "Primary Studio", voterCount: 3, healthy: true },
    machines: [
      {
        status: { machine: { nodeId: "dev-1", name: "Primary Studio" }, state: "online" as const, version: "1" },
        sample,
        relayBytesToday: 3 * 1024 * 1024,
      },
      {
        status: { machine: { nodeId: "dev-2", name: "Linux Build" }, state: "offline" as const, version: "1" },
        sample: null,
        relayBytesToday: 256 * 1024,
      },
      {
        status: { machine: { nodeId: "dev-3", name: "Alert Node" }, state: "blocked" as const, version: "1" },
        sample,
      },
    ],
  } as unknown as FleetSnapshot;

  it("hides unreported Home and Relay summary strip on 1-machine hosts and localizes Analysis UI in Korean", () => {
    const singleHostSnapshot: FleetSnapshot = {
      machines: [
        {
          status: { machine: { nodeId: "dev-1", name: "Primary Studio" }, state: "online" as const, version: "1" },
          sample,
        },
      ],
    };
    const { container } = mountAnalysis(singleHostSnapshot);
    expect(container.querySelector("[data-fleet-summary-strip]")).toBeNull();

    act(() => setWebLocaleForTest("ko"));
    expect(container.textContent).toContain("플릿");
    expect(container.textContent).toContain("텔레메트리");
    expect(container.textContent).toContain("이 기기");
  });

  it("never fabricates Home or Relay values when the host does not report them", () => {
    const { container } = mountAnalysis(unreportedSnapshot);
    const strip = container.querySelector<HTMLElement>("[data-fleet-summary-strip]");
    expect(strip?.querySelector("[data-fleet-relay-today]")?.textContent).toContain("—");
    expect(strip?.querySelector("[data-fleet-home-summary]")?.textContent).toContain("Not reported");
    expect(container.querySelector("[data-fleet-home-tag]")).toBeNull();
    expect(container.querySelector('[data-fleet-host-relay="dev-1"]')?.textContent).toBe("—");
    expect(container.querySelector("[data-fleet-filter-bar]")).toBeNull();
  });

  it("uses responsive full-width grid classes, drops THIS MAC hardcoding, and renders host-reported summary strip + Home tag + relay bytes", () => {
    const { container } = mountAnalysis(sampleSnapshot);

    const grid = container.querySelector<HTMLElement>("[data-fleet-analysis-grid]");
    expect(grid?.className).toContain("fleet-analysis-grid");
    expect(container.querySelector(".fleet-analysis-threads")).not.toBeNull();
    expect(container.querySelector(".fleet-analysis-host-grid")).not.toBeNull();

    // Never renders legacy THIS MAC string.
    expect(container.textContent).not.toContain("THIS MAC");
    expect(container.textContent).toContain("THIS DEVICE");

    // Top summary strip shows Relay today + Home name.
    const strip = container.querySelector<HTMLElement>("[data-fleet-summary-strip]");
    expect(strip?.textContent).toContain("Relay today");
    expect(strip?.textContent).toContain("3.3 MB");
    expect(strip?.textContent).toContain("Home:");
    expect(strip?.textContent).toContain("Primary Studio");

    // Home host row carries neutral inline tag; others do not.
    const homeRow = container.querySelector<HTMLElement>('[data-fleet-host="dev-1"]');
    expect(homeRow?.querySelector("[data-fleet-home-tag]")?.textContent).toBe("Home · fires routines");
    const nonHomeRow = container.querySelector<HTMLElement>('[data-fleet-host="dev-2"]');
    expect(nonHomeRow?.querySelector("[data-fleet-home-tag]")).toBeNull();

    // Right-aligned per-host relay bytes column (dash when a host did not report bytes).
    const relayCell = container.querySelector<HTMLElement>('[data-fleet-host-relay="dev-1"]');
    expect(relayCell?.textContent).toBe("3 MB");
    expect(relayCell?.style.textAlign).toBe("right");
    expect(relayCell?.style.fontVariantNumeric).toBe("tabular-nums");
    expect(container.querySelector<HTMLElement>('[data-fleet-host-relay="dev-3"]')?.textContent).toBe("—");
  });

  it("disables Cordon and Drain honestly when host callbacks are absent, and wires portaled actions when provided", () => {
    // 1. Without host callbacks: actions are disabled inside portaled menu and never fake state.
    const { container: disabledContainer, unmount: unmountDisabled } = mountAnalysis(sampleSnapshot);
    const disabledTrigger = disabledContainer.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]');
    act(() => {
      disabledTrigger?.click();
    });
    const disabledMenu = document.body.querySelector<HTMLElement>('[role="menu"][data-fleet-host-menu="dev-1"]');
    expect(disabledMenu).not.toBeNull();
    expect(disabledContainer.contains(disabledMenu)).toBe(false);
    expect(disabledMenu?.querySelector<HTMLButtonElement>('[data-fleet-action="cordon"]')?.disabled).toBe(true);
    expect(disabledMenu?.querySelector<HTMLButtonElement>('[data-fleet-action="drain"]')?.disabled).toBe(true);
    expect(disabledMenu?.textContent).toContain("Host command unavailable");
    unmountDisabled();

    // 2. With host callbacks: Cordon and Drain work inside the portaled menu (never inline).
    const onOpenSettings = vi.fn();
    const onCordonMachine = vi.fn();
    const onDrainMachine = vi.fn();
    const { container } = mountAnalysis(sampleSnapshot, { onOpenSettings, onCordonMachine, onDrainMachine });

    const visibleButtons = [...container.querySelectorAll("button")].map((b) => b.textContent?.trim());
    expect(visibleButtons).not.toContain("Cordon");
    expect(visibleButtons).not.toContain("Drain");

    const trigger = container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]');
    expect(trigger).not.toBeNull();

    act(() => {
      trigger?.click();
    });
    const menu = document.body.querySelector<HTMLElement>('[role="menu"][data-fleet-host-menu="dev-1"]');
    expect(menu).not.toBeNull();

    act(() => {
      menu?.querySelector<HTMLButtonElement>('[data-fleet-action="cordon"]')?.click();
    });
    expect(onCordonMachine).toHaveBeenCalledWith("dev-1", true);
    expect(container.querySelector('[data-fleet-control-tag="cordoned"]')?.textContent).toBe("Cordoned");
    expect(container.querySelector("[data-fleet-action-feedback]")?.textContent).toContain("Primary Studio cordoned");

    act(() => {
      trigger?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[data-fleet-action="drain"]')?.click();
    });
    expect(onDrainMachine).toHaveBeenCalledWith("dev-1", true);
    expect(container.querySelector('[data-fleet-control-tag="draining"]')?.textContent).toBe("Draining");

    act(() => {
      trigger?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[data-fleet-action="settings"]')?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledWith("dev-1");
  });

  it("shows search and status filtering above 12 hosts", () => {
    const mixedSnapshot: FleetSnapshot = {
      machines: Array.from({ length: 15 }, (_, index) => ({
        status: {
          machine: {
            nodeId: `host-${index + 1}`,
            name: index === 0 ? "Primary Studio" : index === 1 ? "Linux Build" : index === 2 ? "Alert Node" : `Host ${String(index + 1).padStart(2, "0")}`,
          },
          state: index === 1 ? ("offline" as const) : index === 2 ? ("blocked" as const) : ("online" as const),
          version: "1",
        },
        sample: index === 1 ? null : sample,
      })),
    };
    const { container } = mountAnalysis(mixedSnapshot);
    expect(container.querySelector("[data-fleet-filter-bar]")).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-status-filter="offline"]')?.click();
    });
    expect(container.querySelectorAll("[data-fleet-host]").length).toBe(1);
    expect(container.querySelector('[data-fleet-host="host-2"]')).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-status-filter="all"]')?.click();
    });
    const search = container.querySelector<HTMLInputElement>("[data-fleet-host-search]");
    act(() => {
      if (search) setInputValue(search, "Alert");
    });
    expect(container.querySelectorAll("[data-fleet-host]").length).toBe(1);
    expect(container.querySelector('[data-fleet-host="host-3"]')).not.toBeNull();
  });

  it("virtualizes Analysis host rows above 12 hosts", () => {
    const denseSnapshot: FleetSnapshot = {
      machines: Array.from({ length: 25 }, (_, index) => ({
        status: {
          machine: { nodeId: `host-${index + 1}`, name: `Host ${String(index + 1).padStart(2, "0")}` },
          state: "online" as const,
          version: "1",
        },
        sample,
      })),
    };
    const { container } = mountAnalysis(denseSnapshot);
    const viewport = container.querySelector<HTMLElement>("[data-fleet-virtual-viewport]");
    expect(viewport).not.toBeNull();
    expect(viewport?.getAttribute("data-fleet-virtualized")).toBe("true");
    expect(viewport?.getAttribute("data-fleet-total-count")).toBe("25");

    const rendered = container.querySelectorAll("[data-fleet-host]").length;
    expect(rendered).toBeGreaterThan(0);
    expect(rendered).toBeLessThan(25);
  });
});
