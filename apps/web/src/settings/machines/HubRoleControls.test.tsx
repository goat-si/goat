// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { HubRecoveryBanner, HubRoleSection } from "./HubRoleControls.tsx";
import { MachinesHomeSubpage } from "./MachinesSubpages.tsx";

const roots: Root[] = [];
afterEach(() => {
  while (roots.length > 0) {
    const r = roots.pop()!;
    act(() => r.unmount());
  }
  document.body.innerHTML = "";
});

function render(node: React.ReactNode): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  roots.push(root);
  act(() => {
    root.render(node);
  });
  return host;
}

function makeMachine(
  nodeId: string,
  name: string,
  overrides: {
    state?: FleetMachine["status"]["state"];
    enabled?: boolean;
    diskLevel?: "ok" | "elevated" | "critical";
    running?: number;
  } = {},
): FleetMachine {
  const ts = "2026-12-10T00:00:00Z";
  return {
    status: {
      machine: { nodeId, name },
      state: overrides.state ?? "online",
      ...(overrides.enabled !== undefined ? { enabled: overrides.enabled } : {}),
      version: "2.0.0",
    },
    sample: {
      cpuPercent: 10,
      memoryUsedBytes: 8 * 1024 ** 3,
      memoryTotalBytes: 32 * 1024 ** 3,
      loadPerCore: 0.2,
      disk: {
        level: overrides.diskLevel ?? "ok",
        since: ts,
        availableBytes: 120 * 1024 ** 3,
        totalBytes: 500 * 1024 ** 3,
      },
      maxThreads: 8,
      heavySlots: 0,
      pressure: {
        level: "ok",
        since: ts,
        reasons: [],
        loadPerCore: 0.2,
        eventLoopDelayMs: null,
      },
      admission: { running: overrides.running ?? 0, waiting: 0, waitingThreadIds: [], maxRuns: 8 },
    },
    work: { running: overrides.running ?? 0, attention: 0, agents: [] },
  };
}

describe("HubRoleControls", () => {
  it("stays quiet for solo machines without control plane", () => {
    const solo: FleetSnapshot = { machines: [makeMachine("m1", "Solo MacBook Pro")], alerts: [] };
    const el = render(
      <HubRoleSection machine={solo.machines[0]!} snapshot={solo} live onSetHome={vi.fn()} />,
    );
    expect(el.querySelector("[data-machine-hub-role]")).toBeNull();
  });

  it("shows laptop sleep warning and active-thread handoff confirmation before calling onSetHome", async () => {
    const studio = makeMachine("m1", "Mac Studio", { running: 2 });
    const laptop = makeMachine("m2", "Jun's MacBook Pro");
    const mini = makeMachine("m3", "Mac mini");
    const snapshot: FleetSnapshot = {
      machines: [studio, laptop, mini],
      alerts: [],
      controlPlane: {
        state: "healthy",
        leaderNodeId: "m1",
        homeNodeId: "m1",
        voterNodeIds: ["m1", "m2", "m3"],
      },
      home: { nodeId: "m1", voterCount: 3, voterNodeIds: ["m1", "m2", "m3"], healthy: true },
    };
    const onSetHome = vi.fn().mockResolvedValue({
      homeNodeId: "m2",
      previousHomeNodeId: "m1",
      alreadyHome: false,
      leaderTransferRequested: false,
      handoverPending: true,
    });

    const el = render(
      <HubRoleSection machine={laptop} snapshot={snapshot} live onSetHome={onSetHome} />,
    );

    expect(el.textContent).toContain("Always-on primary machine");
    expect(el.querySelector("[data-hub-sleep-hint]")).not.toBeNull();

    const setBtn = el.querySelector<HTMLButtonElement>('[data-machine-set-hub="m2"]');
    expect(setBtn?.disabled).toBe(false);
    act(() => setBtn?.click());

    const panel = el.querySelector('[data-hub-confirm-panel="switch"]');
    expect(panel).not.toBeNull();
    expect(panel?.querySelector("[data-hub-sleep-warning]")).not.toBeNull();
    expect(panel?.textContent).toContain("2 active thread(s)");

    const submit = panel?.querySelector<HTMLButtonElement>("[data-hub-confirm-submit]");
    await act(async () => {
      submit?.click();
      await Promise.resolve();
    });

    expect(onSetHome).toHaveBeenCalledWith(laptop, { confirmSwitch: true });
    expect(el.querySelector("[data-hub-role-notice]")?.textContent).toContain("~5 min");
  });

  it("renders offline Hub recovery banner and sends confirmTakeover on 1-click takeover", async () => {
    const deadHub = makeMachine("m1", "Mac Studio", { state: "offline" });
    const mini = makeMachine("m2", "Mac mini");
    const linux = makeMachine("m3", "Linux Server");
    const snapshot: FleetSnapshot = {
      machines: [deadHub, mini, linux],
      alerts: [],
      controlPlane: {
        state: "healthy",
        leaderNodeId: "m2",
        homeNodeId: "m1",
        voterNodeIds: ["m1", "m2", "m3"],
      },
      home: { nodeId: "m1", voterCount: 3, voterNodeIds: ["m1", "m2", "m3"], healthy: true },
    };
    const onSetHome = vi.fn().mockResolvedValue({
      homeNodeId: "m2",
      previousHomeNodeId: "m1",
      alreadyHome: false,
      leaderTransferRequested: false,
      handoverPending: false,
    });

    const el = render(<HubRecoveryBanner snapshot={snapshot} live onSetHome={onSetHome} />);
    expect(el.querySelector('[data-hub-recovery-banner="hub_offline"]')).not.toBeNull();

    act(() => {
      el.querySelector<HTMLButtonElement>("[data-hub-takeover-cta]")?.click();
    });
    expect(el.querySelector('[data-hub-confirm-panel="takeover"]')).not.toBeNull();

    await act(async () => {
      el.querySelector<HTMLButtonElement>("[data-hub-confirm-submit]")?.click();
      await Promise.resolve();
    });
    expect(onSetHome).toHaveBeenCalledWith(mini, { confirmTakeover: true });
  });

  it("shows explicit disabled explanations for offline, low-disk, outdated, and non-voter machines", () => {
    const hub = makeMachine("m1", "Mac Studio");
    const worker = makeMachine("m-worker", "Worker Box");
    const full = makeMachine("m-full", "Low Disk Mini", { diskLevel: "critical" });
    const outdated = makeMachine("m-old", "Old Mini", { state: "update_needed" });
    const snapshot: FleetSnapshot = {
      machines: [hub, worker, full, outdated],
      alerts: [],
      controlPlane: {
        state: "healthy",
        leaderNodeId: "m1",
        homeNodeId: "m1",
        voterNodeIds: ["m1", "m-full", "m-old"],
      },
      home: { nodeId: "m1", voterCount: 3, voterNodeIds: ["m1", "m-full", "m-old"], healthy: true },
    };

    const elWorker = render(
      <HubRoleSection machine={worker} snapshot={snapshot} live onSetHome={vi.fn()} />,
    );
    expect(elWorker.querySelector('[data-hub-disabled-reason="not_a_voter"]')).not.toBeNull();

    const elFull = render(
      <HubRoleSection machine={full} snapshot={snapshot} live onSetHome={vi.fn()} />,
    );
    expect(elFull.querySelector('[data-hub-disabled-reason="low_disk"]')).not.toBeNull();

    const elOld = render(
      <HubRoleSection machine={outdated} snapshot={snapshot} live onSetHome={vi.fn()} />,
    );
    expect(elOld.querySelector('[data-hub-disabled-reason="outdated"]')).not.toBeNull();
  });

  it("offers initial Hub selection on MachinesHomeSubpage when controlPlane is healthy and home is unset", () => {
    const studio = makeMachine("m1", "Mac Studio");
    const mini = makeMachine("m2", "Mac mini");
    const linux = makeMachine("m3", "Linux Server");
    const snapshot: FleetSnapshot = {
      machines: [studio, mini, linux],
      alerts: [],
      controlPlane: {
        state: "healthy",
        leaderNodeId: "m1",
        voterNodeIds: ["m1", "m2", "m3"],
      },
    };
    const el = render(
      <MachinesHomeSubpage snapshot={snapshot} live onBack={vi.fn()} onSetHome={vi.fn()} />,
    );
    expect(el.querySelector("[data-home-not-reported]")).toBeNull();
    expect(el.querySelector("[data-home-unassigned-note]")).not.toBeNull();
    expect(el.querySelectorAll("[data-home-voter-row]").length).toBe(3);
  });
});
