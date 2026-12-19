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

  it("submits a ready secondary in one click and waits for committed role changes", async () => {
    const hub = makeMachine("studio", "Studio");
    const mini = makeMachine("mini", "Mini");
    const controlPlane = {
      state: "healthy", homeNodeId: "studio", voterNodeIds: ["studio"],
      learnerNodeIds: ["mini"], switchableNodeIds: ["mini"],
    };
    const snapshot: FleetSnapshot = { machines: [hub, mini], alerts: [], controlPlane };
    const onSetHome = vi.fn().mockResolvedValue({ homeNodeId: "mini", handoverPending: true });
    const el = render(<HubRoleSection machine={mini} snapshot={snapshot} live onSetHome={onSetHome} />);
    expect(el.textContent).toContain("Secondary machine");
    const button = el.querySelector<HTMLButtonElement>("[data-machine-set-hub]");
    expect(button?.disabled).toBe(false);
    await act(async () => button?.click());
    expect(onSetHome).toHaveBeenCalledExactlyOnceWith(mini, { confirmSwitch: true });
    expect(el.querySelector("[data-hub-confirm-panel]")).toBeNull();
    expect(el.textContent).not.toContain("is set as Hub");
    const current = render(<HubRoleSection machine={hub} snapshot={snapshot} live onSetHome={onSetHome} />);
    expect(current.textContent).toContain("Current Hub");
    expect(current.querySelector("[data-hub-stepdown-note]")).toBeNull();
  });

  it("gates auto voters on readiness and keeps the Home roster limited to real voters", async () => {
    const hub = makeMachine("studio", "Studio");
    const mini = makeMachine("mini", "Mini");
    const controlPlane = {
      state: "healthy", homeNodeId: "studio", voterNodeIds: ["studio", "mini", "third"],
      switchableNodeIds: [],
    };
    const snapshot: FleetSnapshot = {
      machines: [hub, mini], alerts: [], controlPlane,
      home: { nodeId: "studio", voterNodeIds: controlPlane.voterNodeIds, voterCount: 3 },
    };
    const onSetHome = vi.fn().mockRejectedValue(new Error("Transfer refused"));
    const el = render(<HubRoleSection machine={mini} snapshot={snapshot} live onSetHome={onSetHome} />);
    expect(el.textContent).toContain("Voting standby");
    expect(el.querySelector<HTMLButtonElement>("[data-machine-set-hub]")?.disabled).toBe(true);
    expect(el.querySelector("[data-hub-disabled-reason]")?.textContent).toBeTruthy();
    const ready = { ...snapshot, controlPlane: { ...controlPlane, switchableNodeIds: ["mini"] } };
    const page = render(<MachinesHomeSubpage snapshot={ready} live onBack={vi.fn()} onSetHome={onSetHome} />);
    await act(async () => page.querySelector<HTMLButtonElement>('[data-home-voter-row="mini"] button')?.click());
    expect(onSetHome).toHaveBeenCalledExactlyOnceWith(mini, { confirmSwitch: true });
    expect(page.querySelector("[role=alert]")?.textContent).toContain("Transfer refused");
    const missing = { ...snapshot, home: { nodeId: "studio", voterCount: 0 }, controlPlane: { ...controlPlane, voterNodeIds: [] } };
    const empty = render(<MachinesHomeSubpage snapshot={missing} live onBack={vi.fn()} />);
    expect(empty.querySelector("[data-home-voter-row]")).toBeNull();
    expect(empty.querySelector("[data-home-single-device-note]")).toBeNull();
    const cpOnly = render(
      <MachinesHomeSubpage snapshot={{ machines: [hub, mini], alerts: [], controlPlane }} live onBack={vi.fn()} />,
    );
    expect(cpOnly.querySelector("[data-home-unassigned-note]")).toBeNull();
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

  it.each([false, true])("requires confirmation for offline recovery (coordinated %s)", async (coordinated) => {
    const deadHub = makeMachine("m1", "Mac Studio", { state: "offline" });
    const mini = makeMachine("m2", "Mac mini");
    const linux = makeMachine("m3", "Linux Server");
    const snapshot: FleetSnapshot = {
      machines: [deadHub, mini, linux],
      alerts: [],
      controlPlane: {
        state: "healthy",
        leaderNodeId: "m2",
        ...(coordinated ? { switchableNodeIds: ["m2"] } : {}),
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
    expect(onSetHome).not.toHaveBeenCalled();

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

  it("demotes sleep-prone voters to standby (3 -> 1) and reverse-promotes standbys (1 -> 3) on MachinesHomeSubpage (#6394)", async () => {
    const mini = makeMachine("mac-mini", "Mac mini");
    const mbp = makeMachine("mbp", "MacBook Pro");
    const ec2 = makeMachine("aws-dev", "aws-dev", { state: "offline" });
    const lap2 = makeMachine("lap-2", "MacBook Air");
    const snap3: FleetSnapshot = {
      machines: [mini, mbp, ec2, lap2],
      alerts: [],
      controlPlane: {
        state: "healthy",
        homeNodeId: "mac-mini",
        leaderNodeId: "mac-mini",
        voterNodeIds: ["mac-mini", "mbp", "aws-dev"],
        learnerNodeIds: ["lap-2"],
      },
      home: { nodeId: "mac-mini", voterCount: 3, voterNodeIds: ["mac-mini", "mbp", "aws-dev"], healthy: true },
    };
    const onSetVoters = vi.fn().mockResolvedValue({
      voterNodeIds: ["mac-mini"],
      learnerNodeIds: ["mbp", "aws-dev", "lap-2"],
      previousVoterNodeIds: ["mac-mini", "mbp", "aws-dev"],
      changed: true,
    });

    const el = render(
      <MachinesHomeSubpage snapshot={snap3} live onBack={vi.fn()} onSetHome={vi.fn()} onSetVoters={onSetVoters} />,
    );
    expect(el.querySelectorAll("[data-home-voter-row]").length).toBe(3);
    expect(el.querySelectorAll("[data-home-standby-row]").length).toBe(1);

    const demoteBtn = el.querySelector<HTMLButtonElement>('[data-home-voter-demote="mbp"]');
    expect(demoteBtn).not.toBeNull();
    act(() => demoteBtn?.click());

    const confirmBtn = el.querySelector<HTMLButtonElement>("[data-home-voter-demote-submit]");
    expect(confirmBtn).not.toBeNull();
    await act(async () => {
      confirmBtn?.click();
    });
    expect(onSetVoters).toHaveBeenCalledWith(["mac-mini"], { confirmShrink: true });

    // Reverse promote 1 -> 3 using Choose voters editor.
    const onPromoteVoters = vi.fn().mockResolvedValue({
      voterNodeIds: ["mac-mini", "mbp", "lap-2"],
      learnerNodeIds: [],
      previousVoterNodeIds: ["mac-mini"],
      changed: true,
    });
    const snap1: FleetSnapshot = {
      machines: [mini, mbp, lap2],
      alerts: [],
      controlPlane: {
        state: "healthy",
        homeNodeId: "mac-mini",
        leaderNodeId: "mac-mini",
        voterNodeIds: ["mac-mini"],
        learnerNodeIds: ["mbp", "lap-2"],
      },
      home: { nodeId: "mac-mini", voterCount: 1, voterNodeIds: ["mac-mini"], healthy: true },
    };
    const el1 = render(
      <MachinesHomeSubpage snapshot={snap1} live onBack={vi.fn()} onSetHome={vi.fn()} onSetVoters={onPromoteVoters} />,
    );
    act(() => el1.querySelector<HTMLButtonElement>("[data-home-voter-edit]")?.click());
    act(() => el1.querySelector<HTMLInputElement>('[data-home-voter-checkbox="mbp"]')?.click());
    // 2 voters (even) -> Save stays disabled.
    expect(el1.querySelector<HTMLButtonElement>("[data-home-voter-save]")?.disabled).toBe(true);
    act(() => el1.querySelector<HTMLInputElement>('[data-home-voter-checkbox="lap-2"]')?.click());
    // 3 voters (odd) -> Save enabled and warns about sleep-prone voters.
    const saveBtn = el1.querySelector<HTMLButtonElement>("[data-home-voter-save]");
    expect(saveBtn?.disabled).toBe(false);
    expect(el1.querySelector("[data-home-voter-sleep-warning]")).not.toBeNull();
    await act(async () => {
      saveBtn?.click();
    });
    expect(onPromoteVoters).toHaveBeenCalledWith(["mac-mini", "mbp", "lap-2"], {});

    // Unhealthy Raft service or offline Home hides quick-demote / editor controls (P1-3).
    const snapUnhealthyRaft: FleetSnapshot = {
      ...snap3,
      controlPlane: { ...snap3.controlPlane!, raftServiceHealthy: false },
    };
    const elUnhealthy = render(
      <MachinesHomeSubpage snapshot={snapUnhealthyRaft} live onBack={vi.fn()} onSetHome={vi.fn()} onSetVoters={vi.fn()} />,
    );
    expect(elUnhealthy.querySelector('[data-home-voter-demote="mbp"]')).toBeNull();
    expect(elUnhealthy.querySelector("[data-home-voter-edit]")).toBeNull();

    const snapOfflineHome: FleetSnapshot = {
      ...snap3,
      machines: [makeMachine("mac-mini", "Mac mini", { state: "offline" }), mbp, makeMachine("aws-dev", "aws-dev"), lap2],
    };
    const elOfflineHome = render(
      <MachinesHomeSubpage snapshot={snapOfflineHome} live onBack={vi.fn()} onSetHome={vi.fn()} onSetVoters={vi.fn()} />,
    );
    expect(elOfflineHome.querySelector('[data-home-voter-demote="mbp"]')).toBeNull();
  });
});
