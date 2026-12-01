// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { FleetSidebar } from "./FleetScreen.tsx";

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
    {
      status: { machine: { nodeId: "dev-1", name: "Mac Studio" }, state: "online", version: "1" },
      sample,
    },
  ],
};

afterEach(() => {
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("FleetSidebar stub cleanup", () => {
  it("omits Cloud machines coming-soon stub and renders settings icon on Machine settings button", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onOpenSettings = vi.fn();
    const onSelectMachine = vi.fn();

    act(() => {
      root.render(
        <FleetSidebar
          snapshot={snapshot}
          live={true}
          selectedMachineId={null}
          onSelectMachine={onSelectMachine}
          onOpenSettings={onOpenSettings}
        />,
      );
    });

    expect(container.textContent).not.toContain("Cloud machines");
    expect(container.textContent).not.toContain("coming soon");

    const buttons = [...container.querySelectorAll("button")];
    const settingsButton = buttons.find((button) => button.textContent?.includes("Machine settings"));
    expect(settingsButton).toBeDefined();

    const settingsSvg = settingsButton?.querySelector("svg");
    expect(settingsSvg).not.toBeNull();
    expect(settingsSvg?.getAttribute("data-icon")).toBe("settings");
    expect(settingsSvg?.innerHTML).not.toContain("M12 5v14M5 12h14");

    act(() => {
      settingsButton?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);

    act(() => {
      root.unmount();
    });
    container.remove();
  });
});
