// The Pool's brain shared by the web, the desktop tray and the phone (W2-Pool Step 3, host_status.poolBrain).
import { describe, expect, it } from "vitest";
import type { FleetSnapshot, PoolBrainStatus } from "@goat2/contracts-rs";
import {
  GOAT2_POOL_PRIMARY_SET_METHOD,
  MAX_DISMISSED_FAILOVERS,
  addDismissedFailover,
  clearPoolBrainStatus,
  parseDismissedFailovers,
  poolAvailability,
  poolBrainStatus,
  poolMachineName,
  poolMachinesFromFleet,
  poolPrimaryChoices,
  poolPrimaryFailure,
  poolPrimaryOutcomeFromValue,
  poolPrimarySetFrame,
  setPoolBrainStatus,
  subscribePoolBrainStatus,
  visibleFailover,
} from "./poolBrain.ts";

const machine = (nodeId: string, name: string, state: string, enabled?: boolean) => ({ status: { machine: { nodeId, name }, state, ...(enabled === undefined ? {} : { enabled }) } });
const fleet = (machines: unknown[]) => poolMachinesFromFleet({ machines } as unknown as FleetSnapshot);

describe("poolMachinesFromFleet and poolMachineName", () => {
  it("reads online from the fleet state, a machine switched off here is not online, and an unknown id shows itself", () => {
    const machines = fleet([machine("m-a", "Home Mac", "online"), machine("m-b", "Off here", "online", false), machine("m-c", "Studio", "offline")]);
    expect(machines).toEqual([
      { nodeId: "m-a", name: "Home Mac", online: true },
      { nodeId: "m-b", name: "Off here", online: false },
      { nodeId: "m-c", name: "Studio", online: false },
    ]);
    expect(poolMachineName(machines, "m-c")).toBe("Studio");
    expect(poolMachineName(machines, "m-zz")).toBe("m-zz");
    expect(poolMachineName(null, "m-a")).toBe("m-a");
    expect(poolMachinesFromFleet(null)).toEqual([]);
  });
});

describe("poolPrimaryChoices", () => {
  it("lists this machine and online desktops, keeps a sleeping primary, and leaves out off machines", () => {
    const brain: PoolBrainStatus = { machine: "m-b", primarySet: "m-home", primary: "m-home" };
    const choices = poolPrimaryChoices(brain, fleet([
      machine("m-home", "Home Mac", "offline"),
      machine("m-b", "Travel", "online"),
      machine("m-c", "Studio", "online"),
      machine("m-d", "Old", "offline"),
      machine("m-e", "Off here", "online", false),
    ]));
    expect(choices.map((c) => [c.nodeId, c.name, c.online, c.local])).toEqual([
      ["m-b", "Travel", true, true],
      ["m-c", "Studio", true, false],
      ["m-home", "Home Mac", false, false],
    ]);
    expect(poolPrimaryChoices({ machine: "m-b" }, null).map((c) => [c.nodeId, c.online, c.local])).toEqual([["m-b", true, true]]);
  });
});

describe("pool_primary_set", () => {
  it("builds the frame for a machine and for Auto and reads the record's answer", () => {
    expect(poolPrimarySetFrame("m-c")).toEqual({ type: "pool_primary_set", primary: "m-c" });
    expect(poolPrimarySetFrame(null)).toEqual({ type: "pool_primary_set" });
    expect(poolPrimaryOutcomeFromValue({ poolPrimary: { primarySet: "m-c" } })).toEqual({ ok: true, primarySet: "m-c" });
    expect(poolPrimaryOutcomeFromValue({ poolPrimary: {} })).toEqual({ ok: true, primarySet: null });
    expect(poolPrimaryOutcomeFromValue(null)).toEqual({ ok: true, primarySet: null });
    expect(poolPrimaryFailure(new Error("a worker"))).toEqual({ ok: false, message: "a worker" });
    expect(poolPrimaryFailure({ message: "no leader" })).toEqual({ ok: false, message: "no leader" });
    expect(poolPrimaryFailure("boom")).toEqual({ ok: false, message: null });
    expect(GOAT2_POOL_PRIMARY_SET_METHOD).toBe("goat2.poolPrimarySet");
  });
});

describe("failover dismissals", () => {
  it("parses only string lists, keeps the newest ids, and hides only the dismissed failover", () => {
    expect(parseDismissedFailovers(null)).toEqual([]);
    expect(parseDismissedFailovers("{")).toEqual([]);
    expect(parseDismissedFailovers('{"a":1}')).toEqual([]);
    expect(parseDismissedFailovers('["a",2,"b"]')).toEqual(["a", "b"]);
    let ids: readonly string[] = [];
    for (let i = 0; i < MAX_DISMISSED_FAILOVERS + 2; i++) ids = addDismissedFailover(ids, "id-" + i);
    expect(ids).toHaveLength(MAX_DISMISSED_FAILOVERS);
    expect(ids[0]).toBe("id-2");
    expect(addDismissedFailover(ids, "id-5")).toBe(ids);
    const brain: PoolBrainStatus = { machine: "m-b", failover: { id: "m-home:7", sleepingMachine: "m-home", answeredBy: "m-b" } };
    expect(visibleFailover(brain, [])).toEqual(brain.failover);
    expect(visibleFailover(brain, ["m-home:7"])).toBeNull();
    // The next lease is a new failover and shows again.
    expect(visibleFailover({ ...brain, failover: { ...brain.failover!, id: "m-home:8" } }, ["m-home:7"])?.id).toBe("m-home:8");
    expect(visibleFailover(null, [])).toBeNull();
  });
});

describe("poolAvailability", () => {
  it("separates the brain axis from the primary computer axis", () => {
    expect(poolAvailability({ machine: "m-b", primary: "m-home", answering: "m-home" })).toEqual({
      kind: "primary", brain: "online", primaryMachine: "awake", answering: "m-home", primary: "m-home", answeringHere: false,
    });
    expect(poolAvailability({ machine: "m-b", primary: "m-home", answering: "m-b", failover: { id: "x", sleepingMachine: "m-home", answeredBy: "m-b" } })).toEqual({
      kind: "standIn", brain: "online", primaryMachine: "asleep", answering: "m-b", primary: "m-home", answeringHere: true,
    });
    expect(poolAvailability({ machine: "m-b", primary: "m-home", failover: { id: "x", sleepingMachine: "m-home" } })).toEqual({
      kind: "waiting", brain: "offline", primaryMachine: "asleep", answering: null, primary: "m-home", answeringHere: false,
    });
    expect(poolAvailability({ machine: "m-b", primary: "m-home", answering: "m-c" }).kind).toBe("elsewhere");
    // No failover shown is not proof the primary is awake: the host holds an unconfirmed failover back.
    expect(poolAvailability({ machine: "m-b", primary: "m-home", answering: "m-c" }).primaryMachine).toBe("unknown");
    expect(poolAvailability({ machine: "m-b", answering: "m-c" })).toMatchObject({ kind: "elsewhere", primaryMachine: "unknown" });
    expect(poolAvailability({ machine: "m-b" })).toMatchObject({ kind: "starting", brain: "offline", primaryMachine: "unknown" });
    expect(poolAvailability({ machine: "m-b", primary: "m-home" })).toMatchObject({ kind: "starting", brain: "offline", primaryMachine: "unknown" });
  });
});

describe("the per-session poolBrain store", () => {
  it("keeps one value per environment, keeps the object for equal content, and lets only its owner clear it", () => {
    const oldSession = {};
    const newSession = {};
    let changes = 0;
    const stop = subscribePoolBrainStatus(() => { changes += 1; });
    expect(poolBrainStatus("env-1")).toBeNull();
    expect(poolBrainStatus(null)).toBeNull();
    const brain: PoolBrainStatus = { machine: "m-b", primary: "m-home", answering: "m-home" };
    setPoolBrainStatus("env-1", oldSession, brain);
    const held = poolBrainStatus("env-1");
    expect(held).toEqual(brain);
    setPoolBrainStatus("env-1", oldSession, { ...brain });
    expect(poolBrainStatus("env-1")).toBe(held);
    expect(changes).toBe(1);
    setPoolBrainStatus("env-1", newSession, { ...brain });
    expect(poolBrainStatus("env-1")).toBe(held);
    clearPoolBrainStatus("env-1", oldSession);
    expect(poolBrainStatus("env-1")).toBe(held);
    setPoolBrainStatus("env-1", newSession, undefined);
    expect(poolBrainStatus("env-1")).toBeNull();
    setPoolBrainStatus("env-1", newSession, brain);
    expect(poolBrainStatus("env-1")).toEqual(brain);
    clearPoolBrainStatus("env-1", newSession);
    expect(poolBrainStatus("env-1")).toBeNull();
    expect(changes).toBe(4);
    stop();
  });

  it("ignores a superseded session's late status, so its finalizer cannot remove the newer session's value", () => {
    const oldSession = {};
    const newSession = {};
    const older: PoolBrainStatus = { machine: "m-b", primary: "m-home", answering: "m-home" };
    const newer: PoolBrainStatus = { machine: "m-b", primary: "m-home", answering: "m-b" };
    setPoolBrainStatus("env-2", oldSession, older);
    setPoolBrainStatus("env-2", newSession, newer);
    setPoolBrainStatus("env-2", oldSession, older);
    expect(poolBrainStatus("env-2")).toEqual(newer);
    clearPoolBrainStatus("env-2", oldSession);
    expect(poolBrainStatus("env-2")).toEqual(newer);
    clearPoolBrainStatus("env-2", newSession);
    expect(poolBrainStatus("env-2")).toBeNull();
  });
});
