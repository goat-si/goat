// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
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
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function setInputValue(input: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function mountAnalysis(snapshot: FleetSnapshot, onOpenSettings = vi.fn()) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const view = createGoat2FleetAdapter(() => Date.UTC(2026, 10, 30, 12, 0, 0))(snapshot, true);

  act(() => {
    root.render(
      <FleetAnalysis
        view={view}
        live={true}
        unavailable={null}
        tabs={<div role="tablist" />}
        onOpenSettings={onOpenSettings}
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
  const sampleSnapshot = {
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
        relayBytesToday: 1024,
      },
    ],
  } as unknown as FleetSnapshot;

  it("uses responsive full-width grid classes, drops THIS MAC hardcoding, and renders summary strip + Home tag + relay bytes", () => {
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

    // Right-aligned per-host relay bytes column.
    const relayCell = container.querySelector<HTMLElement>('[data-fleet-host-relay="dev-1"]');
    expect(relayCell?.textContent).toBe("3 MB");
    expect(relayCell?.style.textAlign).toBe("right");
    expect(relayCell?.style.fontVariantNumeric).toBe("tabular-nums");
  });

  it("places Cordon and Drain strictly inside the per-host overflow menu (never inline)", () => {
    const onOpenSettings = vi.fn();
    const { container } = mountAnalysis(sampleSnapshot, onOpenSettings);

    const visibleButtons = [...container.querySelectorAll("button")].map((b) => b.textContent?.trim());
    expect(visibleButtons).not.toContain("Cordon");
    expect(visibleButtons).not.toContain("Drain");

    const trigger = container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]');
    expect(trigger).not.toBeNull();

    act(() => {
      trigger?.click();
    });
    const menu = container.querySelector<HTMLElement>('[role="menu"][data-fleet-host-menu="dev-1"]');
    expect(menu).not.toBeNull();

    act(() => {
      menu?.querySelector<HTMLButtonElement>('[data-fleet-action="cordon"]')?.click();
    });
    expect(container.querySelector('[data-fleet-control-tag="cordoned"]')?.textContent).toBe("Cordoned");
    expect(container.querySelector("[data-fleet-action-feedback]")?.textContent).toContain("Primary Studio cordoned");

    act(() => {
      trigger?.click();
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-action="drain"]')?.click();
    });
    expect(container.querySelector('[data-fleet-control-tag="draining"]')?.textContent).toBe("Draining");

    act(() => {
      trigger?.click();
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-action="settings"]')?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledWith("dev-1");
  });

  it("supports search and status filtering across Analysis hosts", () => {
    const { container } = mountAnalysis(sampleSnapshot);
    expect(container.querySelectorAll("[data-fleet-host]").length).toBe(3);

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-status-filter="online"]')?.click();
    });
    expect(container.querySelectorAll("[data-fleet-host]").length).toBe(1);
    expect(container.querySelector('[data-fleet-host="dev-1"]')).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-status-filter="all"]')?.click();
    });
    const search = container.querySelector<HTMLInputElement>("[data-fleet-host-search]");
    act(() => {
      if (search) setInputValue(search, "Alert");
    });
    expect(container.querySelectorAll("[data-fleet-host]").length).toBe(1);
    expect(container.querySelector('[data-fleet-host="dev-3"]')).not.toBeNull();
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
