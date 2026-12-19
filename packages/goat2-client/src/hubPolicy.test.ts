import { describe, expect, it } from "vitest";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import {
  canStepDownWebHub,
  classifyMachineFormFactor,
  evaluateFleetVoterPlan,
  evaluateMobileHubCandidate,
  evaluateMobileOfflineHubRecovery,
  evaluateWebHubCandidate,
  isSleepProneMachine,
  summarizeFleetHub,
} from "./hubPolicy.ts";

function makeMachine(
  nodeId: string,
  name: string,
  overrides: {
    state?: FleetMachine["status"]["state"];
    enabled?: boolean;
    path?: FleetMachine["status"]["path"];
    diskLevel?: "ok" | "elevated" | "critical";
    pressureLevel?: "ok" | "elevated" | "critical";
    running?: number;
  } = {},
): FleetMachine {
  const ts = "2026-12-10T00:00:00Z";
  return {
    status: {
      machine: { nodeId, name },
      state: overrides.state ?? "online",
      ...(overrides.enabled !== undefined ? { enabled: overrides.enabled } : {}),
      ...(overrides.path !== undefined ? { path: overrides.path } : {}),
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
        level: overrides.pressureLevel ?? "ok",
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

describe("hubPolicy", () => {
  it("classifies laptops as sleep-prone and desktops/servers as always-on", () => {
    expect(classifyMachineFormFactor("Jun's MacBook Pro")).toBe("laptop");
    expect(isSleepProneMachine("MacBook Air")).toBe(true);
    expect(isSleepProneMachine("Office Machine", "laptop")).toBe(true);
    expect(classifyMachineFormFactor("Mac Studio")).toBe("desktop");
    expect(isSleepProneMachine("Mac Studio")).toBe(false);
    expect(classifyMachineFormFactor("Mac mini")).toBe("desktop");
    expect(classifyMachineFormFactor("lidge-linux")).toBe("server");
    expect(isSleepProneMachine("lidge-linux")).toBe(false);
    expect(classifyMachineFormFactor("Workstation Alpha")).toBe("desktop");
  });

  it("keeps solo machines quiet without synthetic control plane", () => {
    const solo: FleetSnapshot = { machines: [makeMachine("m1", "Solo MacBook Pro")], alerts: [] };
    const overview = summarizeFleetHub(solo, true);
    expect(overview.singleMachineQuiet).toBe(true);
    expect(overview.controlPlanePresent).toBe(false);
    const evalM1 = evaluateWebHubCandidate({
      machine: solo.machines[0]!,
      snapshot: solo,
      live: true,
      hostControlsAvailable: true,
    });
    expect(evalM1.canSetAsHub).toBe(false);
    expect(evalM1.disabledReason).toBe("single_machine");
  });

  it("allows initial Set as Hub when controlPlane is healthy and home is still unset", () => {
    const snap: FleetSnapshot = {
      machines: [
        makeMachine("m1", "Mac Studio"),
        makeMachine("m2", "MacBook Pro"),
        makeMachine("m3", "Linux Server"),
      ],
      alerts: [],
      controlPlane: {
        state: "healthy",
        leaderNodeId: "m1",
        voterNodeIds: ["m1", "m2", "m3"],
      },
    };
    const res = evaluateWebHubCandidate({
      machine: snap.machines[0]!,
      snapshot: snap,
      live: true,
      hostControlsAvailable: true,
    });
    expect(res.canSetAsHub).toBe(true);
    expect(res.mode).toBe("initial");
    expect(res.sleepProne).toBe(false);

    const laptopRes = evaluateWebHubCandidate({
      machine: snap.machines[1]!,
      snapshot: snap,
      live: true,
      hostControlsAvailable: true,
    });
    expect(laptopRes.canSetAsHub).toBe(true);
    expect(laptopRes.sleepProne).toBe(true);
    expect(laptopRes.warnings).toContain("sleep_prone");
  });

  it("distinguishes switch vs offline takeover and refuses ineligible machines", () => {
    const m1 = makeMachine("m1", "Mac Studio", { running: 2 });
    const m2 = makeMachine("m2", "Mac mini");
    const m3 = makeMachine("m3", "Worker Box");
    const mOff = makeMachine("m4", "Offline Mini", { state: "offline" });
    const mDisk = makeMachine("m5", "Full Mini", { diskLevel: "critical" });
    const mOld = makeMachine("m6", "Old Mini", { state: "update_needed" });
    const mSw = makeMachine("m7", "Switched Off", { enabled: false });

    const activeSnap: FleetSnapshot = {
      machines: [m1, m2, m3, mOff, mDisk, mOld, mSw],
      alerts: [],
      controlPlane: {
        state: "healthy",
        leaderNodeId: "m1",
        homeNodeId: "m1",
        voterNodeIds: ["m1", "m2", "m4", "m5", "m6", "m7"],
      },
      home: { nodeId: "m1", voterCount: 6, voterNodeIds: ["m1", "m2", "m4", "m5", "m6", "m7"], healthy: true },
    };

    const switchRes = evaluateWebHubCandidate({
      machine: m2,
      snapshot: activeSnap,
      live: true,
      hostControlsAvailable: true,
    });
    expect(switchRes.canSetAsHub).toBe(true);
    expect(switchRes.mode).toBe("switch");
    expect(switchRes.warnings).toContain("active_threads_on_current_hub");

    expect(
      evaluateWebHubCandidate({ machine: m3, snapshot: activeSnap, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("not_a_voter");
    expect(
      evaluateWebHubCandidate({ machine: mOff, snapshot: activeSnap, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("offline");
    expect(
      evaluateWebHubCandidate({ machine: mDisk, snapshot: activeSnap, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("low_disk");
    expect(
      evaluateWebHubCandidate({ machine: mOld, snapshot: activeSnap, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("outdated");
    expect(
      evaluateWebHubCandidate({ machine: mSw, snapshot: activeSnap, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("switched_off");

    // When current Hub m1 goes offline with live quorum, m2 switches into takeover mode.
    const takeoverSnap: FleetSnapshot = {
      ...activeSnap,
      machines: [makeMachine("m1", "Mac Studio", { state: "offline" }), m2],
    };
    const takeoverRes = evaluateWebHubCandidate({
      machine: m2,
      snapshot: takeoverSnap,
      live: true,
      hostControlsAvailable: true,
    });
    expect(takeoverRes.canSetAsHub).toBe(true);
    expect(takeoverRes.mode).toBe("takeover");
    expect(takeoverRes.currentHubOnline).toBe(false);
  });

  it("allows only live, explicitly ready auto switches without inventing voters", () => {
    const hub = makeMachine("hub", "Studio");
    const target = makeMachine("target", "Mini");
    const controlPlane = {
      state: "healthy",
      homeNodeId: "hub",
      voterNodeIds: ["hub"],
      learnerNodeIds: ["target"],
      switchableNodeIds: ["target"],
    };
    const snapshot: FleetSnapshot = { machines: [hub, target], alerts: [], controlPlane };
    const input = { machine: target, snapshot, live: true, hostControlsAvailable: true };
    expect(evaluateWebHubCandidate(input)).toMatchObject({
      mode: "switch", canSetAsHub: true, isVoter: false, oneClickSwitch: true,
    });
    expect(summarizeFleetHub(snapshot, true).voterNodeIds).toEqual(["hub"]);
    expect(summarizeFleetHub({
      ...snapshot, controlPlane: { ...controlPlane, voterNodeIds: [] },
    }, true).voterNodeIds).toEqual([]);
    for (const change of [
      { switchableNodeIds: [] },
      { switchableNodeIds: ["other"], voterNodeIds: ["hub", "target"] },
      { state: "reconnecting" },
      { state: "unknown" },
      { hasQuorum: false },
      { raftServiceHealthy: false },
    ]) {
      const result = evaluateWebHubCandidate({
        ...input, snapshot: { ...snapshot, controlPlane: { ...controlPlane, ...change } },
      });
      expect(result.canSetAsHub).toBe(false);
    }
    const malformed = JSON.parse('{"switchableNodeIds":["target",42]}') as Partial<typeof controlPlane>;
    expect(evaluateWebHubCandidate({
      ...input, snapshot: { ...snapshot, controlPlane: { ...controlPlane, ...malformed } },
    }).canSetAsHub).toBe(false);
    expect(evaluateWebHubCandidate({ ...input, live: false }).canSetAsHub).toBe(false);
    expect(evaluateWebHubCandidate({ ...input, hostControlsAvailable: false }).canSetAsHub).toBe(false);
    for (const machine of [
      makeMachine("target", "Mini", { state: "offline" }),
      makeMachine("target", "Mini", { diskLevel: "critical" }),
      makeMachine("target", "Mini", { enabled: false }),
    ]) {
      expect(evaluateWebHubCandidate({ ...input, machine }).canSetAsHub).toBe(false);
    }
    const offline = { ...snapshot, machines: [makeMachine("hub", "Studio", { state: "offline" }), target] };
    expect(evaluateWebHubCandidate({ ...input, snapshot: offline }).canSetAsHub).toBe(false);
    expect(evaluateWebHubCandidate({
      ...input, snapshot: {
        ...offline,
        controlPlane: { ...controlPlane, voterNodeIds: ["hub", "target", "third"], learnerNodeIds: [] },
      },
    })).toMatchObject({ mode: "takeover", canSetAsHub: true, oneClickSwitch: false });
  });

  it("refuses superseded and quorum_lost clusters", () => {
    const m1 = makeMachine("m1", "Mac Studio");
    const m2 = makeMachine("m2", "Mac mini");
    const superseded: FleetSnapshot = {
      machines: [m1, m2],
      alerts: [],
      controlPlane: { state: "superseded", superseded: true, homeNodeId: "m1", voterNodeIds: ["m1", "m2"] },
    };
    expect(
      evaluateWebHubCandidate({ machine: m2, snapshot: superseded, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("control_plane_superseded");

    const quorumLost: FleetSnapshot = {
      machines: [m1, m2],
      alerts: [],
      controlPlane: { state: "quorum_lost", homeNodeId: "m1", voterNodeIds: ["m1", "m2"] },
    };
    expect(
      evaluateWebHubCandidate({ machine: m2, snapshot: quorumLost, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("quorum_lost");
  });

  it("keys controlPlanePresent strictly off snapshot.controlPlane, fails closed on empty voter list, and gates step-down cleanly", () => {
    const m1 = makeMachine("m1", "Mac Studio");
    const m2 = makeMachine("m2", "Mac mini");
    const m3 = makeMachine("m3", "Linux Box");

    // home without controlPlane must NOT synthesize controlPlanePresent or controlPlaneState.
    const homeOnly: FleetSnapshot = {
      machines: [m1, m2, m3],
      alerts: [],
      home: { nodeId: "m1", voterCount: 3, voterNodeIds: ["m1", "m2", "m3"], healthy: false },
    };
    const homeOnlySummary = summarizeFleetHub(homeOnly, true);
    expect(homeOnlySummary.controlPlanePresent).toBe(false);
    expect(homeOnlySummary.controlPlaneState).toBeNull();
    expect(
      evaluateWebHubCandidate({ machine: m2, snapshot: homeOnly, live: true, hostControlsAvailable: true })
        .disabledReason,
    ).toBe("control_plane_disabled");
    expect(
      canStepDownWebHub({ machine: m1, snapshot: homeOnly, live: true, stepDownAvailable: true }),
    ).toBe(false);

    // Empty voterNodeIds fails closed (`not_a_voter`), never enabling every machine.
    const emptyVoters: FleetSnapshot = {
      machines: [m1, m2],
      alerts: [],
      controlPlane: { state: "healthy", voterNodeIds: [] },
    };
    const emptyEval = evaluateWebHubCandidate({
      machine: m2,
      snapshot: emptyVoters,
      live: true,
      hostControlsAvailable: true,
    });
    expect(emptyEval.isVoter).toBe(false);
    expect(emptyEval.disabledReason).toBe("not_a_voter");

    // Healthy 3-voter Hub can step down, but switched-off (enabled:false + raw online), offline, or unhealthy quorum cannot.
    const healthy3: FleetSnapshot = {
      machines: [m1, m2, m3],
      alerts: [],
      controlPlane: { state: "healthy", homeNodeId: "m1", voterNodeIds: ["m1", "m2", "m3"] },
      home: { nodeId: "m1", voterCount: 3, voterNodeIds: ["m1", "m2", "m3"], healthy: true },
    };
    expect(
      canStepDownWebHub({ machine: m1, snapshot: healthy3, live: true, stepDownAvailable: true }),
    ).toBe(true);

    const switchedOffHub = makeMachine("m1", "Mac Studio", { state: "online", enabled: false });
    expect(
      canStepDownWebHub({
        machine: switchedOffHub,
        snapshot: { ...healthy3, machines: [switchedOffHub, m2, m3] },
        live: true,
        stepDownAvailable: true,
      }),
    ).toBe(false);

    const offlineHub = makeMachine("m1", "Mac Studio", { state: "offline" });
    expect(
      canStepDownWebHub({
        machine: offlineHub,
        snapshot: { ...healthy3, machines: [offlineHub, m2, m3] },
        live: true,
        stepDownAvailable: true,
      }),
    ).toBe(false);

    for (const badState of ["quorum_lost", "no_leader", "superseded", "failed"] as const) {
      expect(
        canStepDownWebHub({
          machine: m1,
          snapshot: {
            ...healthy3,
            controlPlane: { ...healthy3.controlPlane!, state: badState },
          },
          live: true,
          stepDownAvailable: true,
        }),
      ).toBe(false);
    }
  });

  it("evaluates Mobile Hub candidates and offline Hub recovery with desktop preference", () => {
    const mbp = {
      environmentId: "env-mbp",
      label: "Jun's MacBook Pro",
      connectionState: "error",
      isEnabled: true,
      machineKind: "laptop",
    };
    const studio = {
      environmentId: "env-studio",
      label: "Mac Studio",
      connectionState: "connected",
      isEnabled: true,
      machineKind: "desktop",
    };
    const air = {
      environmentId: "env-air",
      label: "MacBook Air",
      connectionState: "connected",
      isEnabled: true,
      machineKind: "laptop",
    };

    const cand = evaluateMobileHubCandidate({ target: studio, currentHub: mbp });
    expect(cand.canSetAsHub).toBe(true);
    expect(cand.sleepProne).toBe(false);
    expect(cand.requiresHandoffConfirm).toBe(true);
    expect(cand.currentHubOffline).toBe(true);

    const laptopCand = evaluateMobileHubCandidate({ target: air, currentHub: studio });
    expect(laptopCand.canSetAsHub).toBe(true);
    expect(laptopCand.sleepProne).toBe(true);

    // Before catalog ready -> none (never flashes on cold boot).
    expect(
      evaluateMobileOfflineHubRecovery({
        catalogReady: false,
        environments: [mbp, air, studio],
        preferredHubId: mbp.environmentId,
        activeHubId: null,
        failedOver: false,
      }).kind,
    ).toBe("none");

    // Hub offline, both Air and Studio online -> recommends desktop Mac Studio over laptop Air!
    const recovery = evaluateMobileOfflineHubRecovery({
      catalogReady: true,
      environments: [mbp, air, studio],
      preferredHubId: mbp.environmentId,
      activeHubId: null,
      failedOver: false,
    });
    expect(recovery.kind).toBe("hub_offline_standby_available");
    expect(recovery.recommendedStandby?.environmentId).toBe(studio.environmentId);

    // When failed over to standby -> failed_over_to_standby.
    const failedOver = evaluateMobileOfflineHubRecovery({
      catalogReady: true,
      environments: [mbp, studio],
      preferredHubId: mbp.environmentId,
      activeHubId: studio.environmentId,
      failedOver: true,
    });
    expect(failedOver.kind).toBe("failed_over_to_standby");
    expect(failedOver.activeStandby?.environmentId).toBe(studio.environmentId);

    // When the phone itself is offline -> none.
    expect(
      evaluateMobileOfflineHubRecovery({
        catalogReady: true,
        environments: [
          { ...mbp, connectionState: "offline" },
          { ...studio, connectionState: "offline" },
        ],
        preferredHubId: mbp.environmentId,
        activeHubId: null,
        failedOver: false,
      }).kind,
    ).toBe("none");
  });

  it("validates Raft voter demote, reverse promote, odd quorum, Home lock, and sleep-prone warnings (#6394)", () => {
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
        voterNodeIds: ["mac-mini", "mbp", "aws-dev"],
        learnerNodeIds: ["lap-2"],
      },
      home: { nodeId: "mac-mini", voterCount: 3, voterNodeIds: ["mac-mini", "mbp", "aws-dev"], healthy: true },
    };

    expect(summarizeFleetHub(snap3, true).learnerNodeIds).toEqual(["lap-2"]);

    // Even count rejected
    expect(
      evaluateFleetVoterPlan({
        snapshot: snap3,
        live: true,
        desiredVoterIds: ["mac-mini", "mbp"],
        hostControlsAvailable: true,
      }).disabledReason,
    ).toBe("invalid_voter_count");

    // Demoting Home rejected
    expect(
      evaluateFleetVoterPlan({
        snapshot: snap3,
        live: true,
        desiredVoterIds: ["mbp"],
        hostControlsAvailable: true,
      }).disabledReason,
    ).toBe("home_must_vote");

    // Shrinking 3 -> 1 to online Home succeeds even when aws-dev is offline
    const shrink = evaluateFleetVoterPlan({
      snapshot: snap3,
      live: true,
      desiredVoterIds: ["mac-mini"],
      hostControlsAvailable: true,
    });
    expect(shrink.valid).toBe(true);
    expect(shrink.isShrink).toBe(true);
    expect(shrink.demotedNodeIds).toEqual(["mbp", "aws-dev"]);

    // Unknown desired voter missing from snapshot.machines fails closed
    expect(
      evaluateFleetVoterPlan({
        snapshot: snap3,
        live: true,
        desiredVoterIds: ["mac-mini", "mbp", "ghost-node"],
        hostControlsAvailable: true,
      }).disabledReason,
    ).toBe("voter_offline");

    // Promoting an offline machine rejected
    expect(
      evaluateFleetVoterPlan({
        snapshot: snap3,
        live: true,
        desiredVoterIds: ["mac-mini", "aws-dev", "lap-2"],
        hostControlsAvailable: true,
      }).disabledReason,
    ).toBe("voter_offline");

    // Reverse promote 1 -> 3 flags sleep-prone voters cleanly
    const snap1: FleetSnapshot = {
      machines: [mini, mbp, lap2],
      alerts: [],
      controlPlane: {
        state: "healthy",
        homeNodeId: "mac-mini",
        voterNodeIds: ["mac-mini"],
        learnerNodeIds: ["mbp", "lap-2"],
      },
      home: { nodeId: "mac-mini", voterCount: 1, voterNodeIds: ["mac-mini"], healthy: true },
    };
    const promote = evaluateFleetVoterPlan({
      snapshot: snap1,
      live: true,
      desiredVoterIds: ["mac-mini", "mbp", "lap-2"],
      hostControlsAvailable: true,
    });
    expect(promote.valid).toBe(true);
    expect(promote.isShrink).toBe(false);
    expect(promote.promotedNodeIds).toEqual(["lap-2", "mbp"]);
    expect(promote.sleepProneVoterIds).toEqual(["lap-2", "mbp"]);
  });
});
