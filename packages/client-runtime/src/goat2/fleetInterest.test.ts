import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import type { ClientFrame } from "./frames.ts";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { applyPenSession, makeGoat2RpcSession, retirePenSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  FleetInterestSession,
  getMobileFleetSnapshots,
  getMobileExecutionSettings,
  holdMobileMachineInterest,
  selectMobileFleetMachine,
  setMobileFleetHidden,
  subscribeMobileFleetSnapshots,
  visibleFleetMachines,
} from "@goat2/client/fleet-interest";
import { DEFAULT_HOST_SETTINGS, applyFleetSummaryFrame, createFleetSummaryState } from "@goat2/client";
import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { COUNTER_SCENARIO, COUNTER_SCENARIO_LOCAL, COUNTER_SCENARIO_PEER } from "@goat2/client/testing/fleetCounters";
import { LIVE_SCENARIO, LIVE_SCENARIO_LOCAL, LIVE_SCENARIO_PEER, liveScenarioPeer } from "@goat2/client/testing/fleetLiveHeads";

// P0-A (subscribe_fleet_summary work drop): driven by the compact summary feed, a machine past the eighth idle slot that
// starts running is held "visible" on the very delta that reports it, and the published snapshot carries its counts.
it("holds a machine visible as soon as a fleet_delta reports it running, from the compact summary feed", () => {
  const levels = new Map<string, string>();
  const session = new FleetInterestSession("env-summary", "local", {
    openMachine: () => {},
    setMachineInterest: (machine, level) => void levels.set(machine.nodeId, level),
  });
  const node = (n: number) => `m${String(n).padStart(2, "0")}`;
  const peer = (n: number, running: number): FleetMachineSummary => ({
    machine: { nodeId: node(n), name: `Worker ${n}` },
    state: "online",
    running,
    waiting: 0,
  });
  const state = createFleetSummaryState();
  const apply = (frame: Parameters<typeof applyFleetSummaryFrame>[1]) => session.update(applyFleetSummaryFrame(state, frame)!.machines);
  const snapshotWork = (nodeId: string) =>
    getMobileFleetSnapshots()
      .find((snapshot) => snapshot.environmentId === "env-summary")
      ?.machines.find((machine) => machine.status.machine.nodeId === nodeId)?.work;
  try {
    apply({
      type: "fleet_summary",
      machines: [{ machine: { nodeId: "local", name: "Local" }, state: "online" }, ...Array.from({ length: 12 }, (_, n) => peer(n, 0))],
    });
    expect(levels.get("m10")).toBeUndefined();
    expect(snapshotWork("m10")).toEqual({ running: 0, attention: 0, agents: [] });

    apply({ type: "fleet_delta", updated: [peer(10, 1)] });
    expect(levels.get("m10")).toBe("visible");
    expect(levels.get("m07")).toBe("summary");
    expect(snapshotWork("m10")).toEqual({ running: 1, attention: 0, agents: [] });

    apply({ type: "fleet_delta", updated: [peer(10, 0)] });
    expect(levels.get("m10")).toBe("summary");
    expect(levels.get("m07")).toBe("visible");
  } finally {
    session.close();
  }
});

it("subscribes to fleet and elevates online remote machines", async () => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "local",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  let fleetSub = "";
  const machines = [
    { status: { machine: { nodeId: "machine", name: "Local" }, state: "online" } },
    { status: { machine: { nodeId: "remote", name: "Remote" }, state: "online" } },
    { status: { machine: { nodeId: "remote2", name: "Remote 2" }, state: "online" } },
  ];
  const events = Effect.runSync(Queue.unbounded<ClientFrame>());
  const makeHost = () =>
    makeHostDouble({
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_fleet")
          push({ type: "fleet", subId: frame.subId, snapshot: {
            machines: [...machines], home: { nodeId: "remote2", voterCount: 1 },
          } });
        if (frame.type === "subscribe_fleet") fleetSub = frame.subId;
        if (frame.type === "set_machine_interest" || frame.type === "open_machine")
          Queue.offerUnsafe(events, frame);
      },
    });
  const host = makeHost();
  const run = (host: ReturnType<typeof makeHost>, exercise: boolean) =>
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          host.socket,
          { subscribeProvidersOnConnect: false },
        );
        yield* session.ready;
        yield* Queue.take(events);
        yield* Queue.take(events);
        expect(getMobileFleetSnapshots().some((snapshot) => snapshot.environmentId === "machine")).toBe(false);
        applyPenSession(session);
        expect(getMobileFleetSnapshots().find((snapshot) => snapshot.environmentId === "machine")?.homeNodeId)
          .toBe("remote2");
        if (exercise) {
          host.push({ type: "fleet", subId: fleetSub, snapshot: { machines } });
          selectMobileFleetMachine({ environmentId: "machine", nodeId: "remote" });
          yield* Queue.take(events);
          yield* Queue.take(events);
          setMobileFleetHidden(true);
          yield* Queue.take(events);
          yield* Queue.take(events);
          setMobileFleetHidden(false);
          yield* Queue.take(events);
          yield* Queue.take(events);
        } else {
          yield* Queue.take(events);
        }
        retirePenSession(session);
        expect(getMobileFleetSnapshots().some((snapshot) => snapshot.environmentId === "machine")).toBe(false);
        expect(getMobileExecutionSettings("machine")).toBeUndefined();
      }),
    );
  await Effect.runPromise(run(host, true));
  expect(host.sent.filter((frame) => frame.type === "set_machine_interest")).toMatchObject([
    { machine: { nodeId: "remote" }, level: "visible" },
    { machine: { nodeId: "remote2" }, level: "visible" },
    { machine: { nodeId: "remote" }, level: "focus" },
    { machine: { nodeId: "remote" }, level: "summary" },
    { machine: { nodeId: "remote2" }, level: "summary" },
    { machine: { nodeId: "remote" }, level: "focus" },
    { machine: { nodeId: "remote2" }, level: "visible" },
  ]);
  expect(host.sent.filter((frame) => frame.type === "open_machine")).toHaveLength(1);
  const reconnected = makeHost();
  await Effect.runPromise(run(reconnected, false));
  expect(reconnected.sent.filter((frame) => frame.type === "set_machine_interest")).toMatchObject([
    { machine: { nodeId: "remote" }, level: "focus" },
    { machine: { nodeId: "remote2" }, level: "visible" },
  ]);
  selectMobileFleetMachine(null);
});

it("folds visible and selected holds, demotes in background, caps visible peers and restores on reconnect", () => {
  const frames: unknown[] = [];
  const sink = {
    openMachine: (machine: { nodeId: string; name: string }) =>
      frames.push(["open", machine.nodeId]),
    setMachineInterest: (machine: { nodeId: string; name: string }, level: string) =>
      frames.push([level, machine.nodeId]),
  };
  const peers = Array.from({ length: 10 }, (_, i) => ({
    status: { machine: { nodeId: `peer${i}`, name: `Peer ${i}` }, state: "online" as const },
  }));
  const first = new FleetInterestSession("machine", "machine", sink);
  first.update(peers);
  first.update(peers);
  expect(frames).toEqual(peers.slice(0, 8).map(({ status }) => ["visible", status.machine.nodeId]));
  selectMobileFleetMachine({ environmentId: "machine", nodeId: "peer1" });
  expect(frames.slice(-2)).toEqual([
    ["open", "peer1"],
    ["focus", "peer1"],
  ]);
  setMobileFleetHidden(true);
  expect(frames.slice(-8)).toEqual(
    peers.slice(0, 8).map(({ status }) => ["summary", status.machine.nodeId]),
  );
  setMobileFleetHidden(false);
  expect(frames.slice(-8)).toEqual([
    ["visible", "peer0"],
    ["focus", "peer1"],
    ...peers.slice(2, 8).map(({ status }) => ["visible", status.machine.nodeId]),
  ]);
  first.close();
  frames.length = 0;
  const second = new FleetInterestSession("machine", "machine", sink);
  second.update(peers);
  expect(frames.filter((frame) => Array.isArray(frame) && frame[0] === "focus")).toEqual([
    ["focus", "peer1"],
  ]);
  expect(frames.filter((frame) => Array.isArray(frame) && frame[0] === "open")).toEqual([
    ["open", "peer1"],
  ]);
  second.close();
  selectMobileFleetMachine(null);
});

it("keeps a remote machine visible while its fleet state flaps online/offline", () => {
  const sent: string[] = [];
  const session = new FleetInterestSession("flap-env", "local", {
    openMachine: (machine) => sent.push(`${machine.nodeId}:open`),
    setMachineInterest: (machine, level) => sent.push(`${machine.nodeId}:${level}`),
  });
  const fleet = (state: "online" | "offline") =>
    [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
      { status: { machine: { nodeId: "peer", name: "Peer" }, state } },
    ] as unknown as Parameters<FleetInterestSession["update"]>[0];
  session.update(fleet("online"));
  expect(sent).toContain("peer:visible");
  const before = sent.length;
  session.update(fleet("offline"));
  session.update(fleet("online"));
  session.update(fleet("offline"));
  // no demotion and no duplicate frames while the peer flaps
  expect(sent.slice(before)).toEqual([]);
  session.close();
});

it("holds a screen's machine through its environment's socket, again after a reconnect, and releases it", () => {
  const frames: string[] = [];
  const sink = (tag: string) => ({
    openMachine: (machine: { nodeId: string }) => void frames.push(`${tag} open ${machine.nodeId}`),
    setMachineInterest: (machine: { nodeId: string }, level: string) =>
      void frames.push(`${tag} ${level} ${machine.nodeId}`),
  });
  setMobileFleetHidden(false);
  const first = new FleetInterestSession("env-hub", "node-hub", sink("first"));
  const other = new FleetInterestSession("env-other", "node-other", sink("other"));
  const release = holdMobileMachineInterest("env-hub", { nodeId: "peer-c3", name: "cc-03" }, "visible", { open: true });
  expect(frames).toEqual(["first open peer-c3", "first visible peer-c3"]);
  // The socket closes and a new one opens while the card is still shown: the hold comes back on it.
  first.close();
  const second = new FleetInterestSession("env-hub", "node-hub", sink("second"));
  expect(frames.slice(2)).toEqual(["second open peer-c3", "second visible peer-c3"]);
  release();
  expect(frames.slice(4)).toEqual(["second summary peer-c3"]);
  release();
  expect(frames).toHaveLength(5);
  second.close();
  other.close();
});

// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md, phone row): the phone held "visible" only the
// first 8 machines by fleet order, so a machine with running or waiting threads past the 8th never had its cards relayed.
it("holds every machine with work visible in a fleet of 100, then fills idle ones up to 8", () => {
  const levels = new Map<string, string>();
  const sink = {
    openMachine: () => {},
    setMachineInterest: (machine: { nodeId: string }, level: string) => {
      levels.set(machine.nodeId, level);
    },
  };
  const fleetOf = (busy: ReadonlySet<number>) => [
    { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
    ...Array.from({ length: 100 }, (_, n) => ({
      status: { machine: { nodeId: "m" + String(n).padStart(3, "0"), name: "Worker " + n }, state: "online" },
      work: { running: busy.has(n) ? 1 : 0, attention: 0, agents: [] },
    })),
  ] as unknown as ReadonlyArray<FleetMachine>;
  const visibleIds = () => [...levels].filter(([, level]) => level === "visible").map(([id]) => id).sort();
  const session = new FleetInterestSession("env-100", "local", sink);
  try {
    // 12 busy machines, all past the first 8: every one of them is visible, no idle filler is needed.
    const busy = new Set([20, 31, 42, 53, 64, 75, 86, 90, 95, 97, 98, 99]);
    session.update(fleetOf(busy));
    expect(visibleIds()).toEqual([...busy].map((n) => "m" + String(n).padStart(3, "0")).sort());
    expect(visibleFleetMachines(fleetOf(busy), "local")).toHaveLength(12);

    // Work moves: only m050 is busy now (a counts-only change still re-ranks), so m050 plus the first 7 idle machines.
    session.update(fleetOf(new Set([50])));
    expect(visibleIds()).toEqual(["m000", "m001", "m002", "m003", "m004", "m005", "m006", "m050"]);
    expect(levels.get("m099")).toBe("summary");
  } finally {
    session.close();
  }
});


// Light check P2 (docs/lanes/goat2_fleet_scale_100.md M1): a change of a machine's running or waiting count republishes
// the fleet (the phone row shows it), a reading-only change (CPU, lastSeenAt) does not.
it("republishes the fleet when a machine's counts change and not when only its readings do", () => {
  const sink = { openMachine: () => {}, setMachineInterest: () => {} };
  const fleet = (running: number, cpu: number) =>
    [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
      {
        status: { machine: { nodeId: "m1", name: "Worker 1" }, state: "online", lastSeenAt: "2026-12-05T00:00:0" + cpu + "Z" },
        work: { running, attention: 0, agents: [] },
        sample: { cpuPercent: cpu },
      },
    ] as unknown as ReadonlyArray<FleetMachine>;
  const session = new FleetInterestSession("env-counts", "local", sink);
  let published = 0;
  const stop = subscribeMobileFleetSnapshots(() => {
    published += 1;
  });
  try {
    session.update(fleet(1, 1));
    const first = published;
    session.update(fleet(2, 1));
    session.update(fleet(0, 1));
    expect(published - first).toBe(2);
    session.update(fleet(0, 7));
    expect(published - first).toBe(2);
  } finally {
    stop();
    session.close();
  }
});

// FLEET-WIRE-1 (#4495): the compact summary feed's ThreadCounters reach the published snapshot as work.counters, in
// counter order, one frame at a time and as a burst before anyone reads the snapshot.
it("publishes each machine's ThreadCounters from the compact summary feed in (storeEpoch, counterSeq) order", () => {
  const sink = { openMachine: () => {}, setMachineInterest: () => {} };
  const peerCounters = (environmentId: string) =>
    getMobileFleetSnapshots()
      .find((snapshot) => snapshot.environmentId === environmentId)
      ?.machines.find((machine) => machine.status.machine.nodeId === COUNTER_SCENARIO_PEER.nodeId)?.work?.counters;
  const stepwise = new FleetInterestSession("env-counters", COUNTER_SCENARIO_LOCAL.nodeId, sink);
  const burst = new FleetInterestSession("env-counters-burst", COUNTER_SCENARIO_LOCAL.nodeId, sink);
  try {
    const state = createFleetSummaryState();
    for (const step of COUNTER_SCENARIO) {
      stepwise.update(applyFleetSummaryFrame(state, step.frame)!.machines);
      expect(peerCounters("env-counters"), step.label).toEqual(step.expected);
    }
    const burstState = createFleetSummaryState();
    for (const step of COUNTER_SCENARIO) burst.update(applyFleetSummaryFrame(burstState, step.frame)!.machines);
    expect(peerCounters("env-counters-burst")).toEqual(COUNTER_SCENARIO.at(-1)!.expected);
  } finally {
    stepwise.close();
    burst.close();
  }
});

// FLEET-WIRE-3 (#4502): a peer's live heads reach the published snapshot from the compact summary feed, so Mobile lists
// an unlinked busy machine's running and needs-you threads; a status flip with unchanged counts republishes too.
it("publishes each machine's liveHeads from the compact summary feed, and republishes when only the heads change", () => {
  const sink = { openMachine: () => {}, setMachineInterest: () => {} };
  const peerHeads = () =>
    getMobileFleetSnapshots()
      .find((snapshot) => snapshot.environmentId === "env-live-heads")
      ?.machines.find((machine) => machine.status.machine.nodeId === LIVE_SCENARIO_PEER.nodeId)?.liveHeads;
  const session = new FleetInterestSession("env-live-heads", LIVE_SCENARIO_LOCAL.nodeId, sink);
  try {
    const state = createFleetSummaryState();
    for (const step of LIVE_SCENARIO) {
      const frame = step.frame;
      const peer = (frame.type === "fleet_summary" ? frame.machines : frame.updated ?? []).find(
        (machine) => machine.machine.nodeId === LIVE_SCENARIO_PEER.nodeId,
      );
      session.update(applyFleetSummaryFrame(state, frame)!.machines);
      expect(peerHeads(), step.label).toEqual(peer?.liveHeads);
    }
    const flip = (status: "running" | "needs_you", hash: string): FleetMachineSummary => ({
      ...liveScenarioPeer({
        storeEpoch: 9,
        digestSeq: hash === "e" ? 1 : 2,
        heads: [{ threadId: "t", titleShort: "T", status, providerInstanceId: "codex", activityBucket30s: 1 }],
        overflow: 0,
        contentHash: hash.repeat(64),
      }),
      running: 1,
      waiting: 0,
    });
    session.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [flip("running", "e")] })!.machines);
    session.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [flip("needs_you", "f")] })!.machines);
    expect(peerHeads()?.heads[0]?.status).toBe("needs_you");
  } finally {
    session.close();
  }
});

it("publishes settings changes on the existing phone subscription and forgets them on close", async () => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "machine",
    noisePub: "key", relays: [], phoneKeyRef: "ref",
  });
  const host = makeHostDouble();
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession({
      environmentId: target.environmentId, label: target.label, target,
      httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null,
    }, host.socket);
    yield* session.ready;
    applyPenSession(session);
    yield* Effect.yieldNow;
    const subscriptions = host.sent.filter((frame) => frame.type === "subscribe_settings");
    expect(subscriptions).toHaveLength(1);
    const subId = subscriptions[0]!.subId;
    for (const kind of [undefined, "unreadable", "newer", "future_issue", "mcp_servers"]) {
      host.push({
        type: "settings", subId,
        settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: "hub" },
        ...(kind ? { settingsReadIssue: { kind } } : {}),
      });
      yield* Effect.yieldNow;
      expect(getMobileExecutionSettings("machine")?.value).toMatchObject(
        kind === undefined || kind === "mcp_servers"
          ? { defaultExecutionMachine: "hub" }
          : { executionMachineReadFailed: true },
      );
    }
  })));
  expect(getMobileExecutionSettings("machine")).toBeUndefined();
});
