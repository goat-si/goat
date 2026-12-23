// The Pool's brain shared by the web, the desktop tray and the phone (W2-Pool Step 3, host_status.poolBrain).
import { describe, expect, it } from "vitest";
import type { FleetSnapshot, PoolBrainStatus } from "@goat2/contracts-rs";
import {
  GOAT2_POOL_PRIMARY_SET_METHOD,
  MAX_DISMISSED_FAILOVERS,
  addDismissedFailover,
  parseDismissedFailovers,
  poolMachineName,
  poolMachinesFromFleet,
  poolPrimaryChoices,
  poolPrimaryFailure,
  poolPrimaryOutcomeFromValue,
  poolPrimarySetFrame,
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
