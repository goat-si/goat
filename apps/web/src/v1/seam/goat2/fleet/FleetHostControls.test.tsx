// @vitest-environment jsdom
import { defaultDecommissionOptions } from "../../../../fleet/fleetDecommissionClient.ts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { FleetScreen } from "./FleetScreen.tsx";

const since = "2026-12-01T00:00:00.000Z";
const sample: HostSample = {
  cpuPercent: 20,
  memoryUsedBytes: 8,
  memoryTotalBytes: 16,
  loadPerCore: 0.25,
  disk: { level: "ok", since, availableBytes: 50, totalBytes: 100 },
  maxThreads: null,
  heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.25, eventLoopDelayMs: null },
  admission: { running: 1, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

function installMinimalShims() {
  const originalResizeObserver = globalThis.ResizeObserver;
  const originalMatchMedia = window.matchMedia;
  class NoopResizeObserver implements ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: NoopResizeObserver });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }),
  });
  return () => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: originalResizeObserver });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: originalMatchMedia });
  };
}

function makeSnapshot(dev1Drain?: string): FleetSnapshot {
  return {
    machines: [
      {
        status: {
          machine: { nodeId: "dev-1", name: "Mac Studio" },
          state: "online",
          version: "1",
          ...(dev1Drain !== undefined ? { drainState: dev1Drain } : {}),
        },
        sample,
      },
    ],
  } as unknown as FleetSnapshot;
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("FleetScreen optimistic reconciliation and async rollback (F8)", () => {
  it("hides remote machines by default and offers their visibility actions", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const restoreShims = installMinimalShims();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onHideMachine = vi.fn();
    const snapshot = { machines: [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
      { status: { machine: { nodeId: "remote", name: "Remote" }, state: "online", hidden: true } },
      { status: { machine: { nodeId: "other", name: "Other" }, state: "online" } },
    ] } as unknown as FleetSnapshot;
    act(() => root.render(<V1I18n><FleetScreen snapshot={snapshot} unavailable={null} live tab="table" onTab={vi.fn()} selectedMachineId={null} onSelectMachine={vi.fn()} onOpenSettings={vi.fn()} onHideMachine={onHideMachine} /></V1I18n>));
    expect(container.querySelector('[data-fleet-machine-row="remote"]')).toBeNull();
    const toggle = Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("Show hidden (1)"));
    expect(toggle).toBeDefined();
    act(() => toggle?.click());
    expect(container.querySelector('[data-fleet-machine-row="remote"]')?.textContent).toContain("Hidden");
    act(() => (container.querySelector('[data-fleet-host-menu-trigger="other"]') as HTMLButtonElement).click());
    act(() => (document.querySelector('[data-fleet-action="visibility"]') as HTMLButtonElement).click());
    expect(onHideMachine).toHaveBeenCalledWith("other", true);
    act(() => root.unmount());
    container.remove();
    restoreShims();
  });
  it("offers Decommission for a remote machine only and shows its progress pill (#4437)", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const restoreShims = installMinimalShims();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onDecommission = vi.fn();
    const snapshot = { machines: [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
      { status: { machine: { nodeId: "remote", name: "Remote" }, state: "online" } },
    ] } as unknown as FleetSnapshot;
    const decommissions = { remote: { nodeId: "remote", options: defaultDecommissionOptions(), state: "waiting", activeRuns: 1, dryRun: false, stages: [], createdAtMs: 1, updatedAtMs: 2 } } as never;
    act(() => root.render(<V1I18n><FleetScreen snapshot={snapshot} unavailable={null} live tab="table" onTab={vi.fn()} selectedMachineId={null} onSelectMachine={vi.fn()} onOpenSettings={vi.fn()} decommissions={decommissions} onDecommission={onDecommission} /></V1I18n>));
    expect(container.querySelector('[data-fleet-machine-row="remote"] [data-decommission-pill="waiting"]')?.textContent).toContain("1");
    act(() => (container.querySelector('[data-fleet-host-menu-trigger="local"]') as HTMLButtonElement | null)?.click());
    expect(document.querySelector('[data-fleet-action="decommission"]')).toBeNull();
    act(() => (container.querySelector('[data-fleet-host-menu-trigger="remote"]') as HTMLButtonElement).click());
    act(() => (document.querySelector('[data-fleet-action="decommission"]') as HTMLButtonElement).click());
    expect(document.querySelector('[data-decommission-dialog="remote"]')).not.toBeNull();
    expect(onDecommission).not.toHaveBeenCalled();
    act(() => root.unmount());
    container.remove();
    restoreShims();
  });
  it("does not flicker back to stale pre-mutation baseline on intervening telemetry ticks and reconciles once host confirms", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const restoreShims = installMinimalShims();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onCordonMachine = vi.fn(() => new Promise<void>(() => {}));

    const renderWith = (snap: FleetSnapshot) => {
      act(() => {
        root.render(
          <V1I18n>
            <FleetScreen
              snapshot={snap}
              unavailable={null}
              live={true}
              tab="table"
              onTab={vi.fn()}
              selectedMachineId={null}
              onSelectMachine={vi.fn()}
              onOpenSettings={vi.fn()}
              onCordonMachine={onCordonMachine}
            />
          </V1I18n>,
        );
      });
    };

    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
      restoreShims();
    });

    // Initial snapshot reports dev-1 as cordoned.
    renderWith(makeSnapshot("cordoned"));
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="cordoned"]')).not.toBeNull();

    // User clicks Uncordon -> optimistic state becomes active.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]')?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="cordon"]')?.click();
    });
    expect(onCordonMachine).toHaveBeenCalledWith("dev-1", false);
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag]')).toBeNull();

    // A stale telemetry tick arrives STILL reporting "cordoned" -> must NOT flicker back to Cordoned!
    renderWith(makeSnapshot("cordoned"));
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag]')).toBeNull();

    // Once host confirms a transition away from the baseline (e.g. draining), reconciles immediately.
    renderWith(makeSnapshot("draining"));
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="draining"]')).not.toBeNull();

    // If the host later reverts externally back to the original "cordoned" state, the pruned
    // override must NOT reappear and hide the real host state (R2-F1).
    renderWith(makeSnapshot("cordoned"));
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="cordoned"]')).not.toBeNull();
  });

  it("rolls back optimistic cordon/drain state and shows an accessible error alert when the async mutation rejects", async () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const restoreShims = installMinimalShims();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    let rejectCordon: ((err: Error) => void) | null = null;
    const onCordonMachine = vi.fn(
      () =>
        new Promise<void>((_, reject) => {
          rejectCordon = reject;
        }),
    );
    const onDrainMachine = vi.fn(() => Promise.reject(new Error("host refused drain")));

    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
      restoreShims();
    });

    act(() => {
      root.render(
        <V1I18n>
          <FleetScreen
            snapshot={makeSnapshot("cordoned")}
            unavailable={null}
            live={true}
            tab="table"
            onTab={vi.fn()}
            selectedMachineId={null}
            onSelectMachine={vi.fn()}
            onOpenSettings={vi.fn()}
            onCordonMachine={onCordonMachine}
            onDrainMachine={onDrainMachine}
          />
        </V1I18n>,
      );
    });

    // Click Uncordon -> optimistically removes Cordoned tag.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]')?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="cordon"]')?.click();
    });
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag]')).toBeNull();

    // Reject the promise -> tag rolls back to authoritative "cordoned" and renders role="alert".
    await act(async () => {
      rejectCordon?.(new Error("quorum unavailable"));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="cordoned"]')).not.toBeNull();
    const alert = container.querySelector<HTMLElement>('[role="alert"][data-fleet-action-feedback]');
    expect(alert).not.toBeNull();
    expect(alert?.textContent).toContain("Could not update Mac Studio: quorum unavailable");

    // Korean locale error notice on rejected Drain mutation.
    act(() => {
      setWebLocaleForTest("ko");
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]')?.click();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="drain"]')?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="cordoned"]')).not.toBeNull();
    expect(container.querySelector('[role="alert"][data-fleet-action-feedback]')?.textContent).toContain(
      "Mac Studio 상태를 바꾸지 못했어요: host refused drain",
    );
  });
});

describe("FleetScreen finish drain", () => {
  function mountScreen(
    drainState: string | undefined,
    onCompleteDrainMachine: ((machineId: string) => Promise<void>) | undefined,
  ) {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const restoreShims = installMinimalShims();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
      restoreShims();
    });
    act(() => {
      root.render(
        <V1I18n>
          <FleetScreen
            snapshot={makeSnapshot(drainState)}
            unavailable={null}
            live={true}
            tab="table"
            onTab={vi.fn()}
            selectedMachineId={null}
            onSelectMachine={vi.fn()}
            onOpenSettings={vi.fn()}
            onCordonMachine={vi.fn(async () => {})}
            onDrainMachine={vi.fn(async () => {})}
            onCompleteDrainMachine={onCompleteDrainMachine}
          />
        </V1I18n>,
      );
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]')?.click();
    });
    return container;
  }

  const menuActions = () =>
    [...document.body.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].map((item) => item.dataset.fleetAction);

  it("offers an enabled Finish drain item right after the drain item on a draining machine and finishes the drain", async () => {
    const onCompleteDrainMachine = vi.fn(async () => {});
    const container = mountScreen("draining", onCompleteDrainMachine);

    expect(menuActions()).toEqual(["cordon", "drain", "finish-drain", "settings"]);
    const finish = document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="finish-drain"]');
    expect(finish?.disabled).toBe(false);
    expect(finish?.textContent).toBe("Finish drain");

    await act(async () => {
      finish?.click();
      await Promise.resolve();
    });
    expect(onCompleteDrainMachine).toHaveBeenCalledWith("dev-1");
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="drained"]')).not.toBeNull();
    const notice = container.querySelector<HTMLElement>('[role="status"][data-fleet-action-feedback]');
    expect(notice?.textContent).toContain("Mac Studio finished draining.");
  });

  it("reverts to draining and shows the host's refusal when runs are still active", async () => {
    const onCompleteDrainMachine = vi.fn(() =>
      Promise.reject(new Error("Cannot complete drain while 2 active run(s) remain.")),
    );
    const container = mountScreen("draining", onCompleteDrainMachine);

    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="finish-drain"]')?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(onCompleteDrainMachine).toHaveBeenCalledWith("dev-1");
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="draining"]')).not.toBeNull();
    expect(container.querySelector('[role="alert"][data-fleet-action-feedback]')?.textContent).toContain(
      "Could not finish draining Mac Studio: Cannot complete drain while 2 active run(s) remain.",
    );
  });

  it("renders Finish drain honestly disabled without a host handler", () => {
    mountScreen("draining", undefined);
    const finish = document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="finish-drain"]');
    expect(finish?.disabled).toBe(true);
    expect(finish?.textContent).toContain("Host command unavailable");
  });

  it("hides Finish drain when the machine is not draining", () => {
    mountScreen(undefined, vi.fn(async () => {}));
    expect(menuActions()).toEqual(["cordon", "drain", "settings"]);
  });
});
