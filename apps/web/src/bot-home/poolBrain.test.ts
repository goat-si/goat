// W2-Pool Step 3 helpers: the host_status.poolBrain reader, the primary computer choices and pool_primary_set's frame.
import { describe, expect, it } from "vitest";
import type { FleetSnapshot, PoolBrainStatus } from "@goat2/contracts-rs";
import type { HostStatus } from "../host/hostStatus.ts";
import { poolMachinesFromFleet, poolPrimaryChoices } from "@goat2/client/pool-brain";
import { createPoolBrainReader, createPoolBrainSnapshotReader, setPoolPrimary } from "./poolBrain.ts";

function feed() {
  let emit: (status: HostStatus | null) => void = () => {};
  let watchers = 0;
  return {
    client: { watchHostStatus: (cb: (status: HostStatus | null) => void) => { emit = cb; watchers += 1; return () => { watchers -= 1; }; } },
    emit: (fields: Record<string, unknown> | null) => emit(fields === null ? null : ({ type: "host_status", subId: "s", ...fields } as unknown as HostStatus)),
    watchers: () => watchers,
  };
}

const machine = (nodeId: string, name: string, state: string, enabled?: boolean) => ({ status: { machine: { nodeId, name }, state, ...(enabled === undefined ? {} : { enabled }) } });
const snapshot = (machines: unknown[]) => ({ machines }) as unknown as FleetSnapshot;

describe("createPoolBrainReader", () => {
  it("follows poolBrain, keeps the object for equal content, keeps it across a disconnect and is null without it", () => {
    const f = feed();
    const reader = createPoolBrainReader(f.client as never);
    let changes = 0;
    const stop = reader.subscribe(() => { changes += 1; });
    f.emit({ remoteBots: true });
    expect(reader.get()).toBeNull();
    expect(changes).toBe(0);
    const brain: PoolBrainStatus = { machine: "m-b", primary: "m-home" };
    f.emit({ poolBrain: brain });
    const first = reader.get();
    f.emit({ poolBrain: { ...brain } });
    expect(reader.get()).toBe(first);
    f.emit(null);
    expect(reader.get()).toEqual(brain);
    f.emit({});
    expect(reader.get()).toBeNull();
    expect(changes).toBe(2);
    stop();
    expect(f.watchers()).toBe(0);
  });
});

describe("createPoolBrainSnapshotReader", () => {
  it("tracks automaticHub from host_status.poolOwner, preserves identity, and survives disconnect", () => {
    const f = feed();
    const reader = createPoolBrainSnapshotReader(f.client as never);
    let changes = 0;
    const stop = reader.subscribe(() => { changes += 1; });
    expect(reader.get()).toEqual({ brain: null, automaticHub: false });

    const brain: PoolBrainStatus = { machine: "m-b", primary: "m-home", answering: "m-home" };
    const poolOwner = {
      v: 1,
      clusterId: "cluster-1",
      nodeId: "m-home",
      generation: "1",
      rosterRevision: "1",
      phase: "ready",
      roster: { "origin/goat": "goat" },
    };
    f.emit({ poolBrain: brain, poolOwner });
    const autoSnap = reader.get();
    expect(autoSnap).toEqual({ brain, automaticHub: true });

    f.emit({ poolBrain: { ...brain }, poolOwner: { ...poolOwner } });
    expect(reader.get()).toBe(autoSnap);

    f.emit(null);
    expect(reader.get()).toEqual({ brain, automaticHub: true });

    f.emit({ poolBrain: brain });
    expect(reader.get()).toEqual({ brain, automaticHub: false });
    expect(changes).toBe(2);
    stop();
    expect(f.watchers()).toBe(0);
  });
});

describe("poolPrimaryChoices", () => {
  it("lists this machine and online desktops, keeps a sleeping primary, and leaves out off machines", () => {
    const brain: PoolBrainStatus = { machine: "m-b", primarySet: "m-home", primary: "m-home" };
    const choices = poolPrimaryChoices(brain, poolMachinesFromFleet(snapshot([
      machine("m-home", "Home Mac", "offline"),
      machine("m-b", "Travel", "online"),
      machine("m-c", "Studio", "online"),
      machine("m-d", "Old", "offline"),
      machine("m-e", "Off here", "online", false),
    ])));
    expect(choices.map((c) => [c.nodeId, c.name, c.online, c.local])).toEqual([
      ["m-b", "Travel", true, true],
      ["m-c", "Studio", true, false],
      ["m-home", "Home Mac", false, false],
    ]);
    expect(poolPrimaryChoices({ machine: "m-b" }, null).map((c) => c.nodeId)).toEqual(["m-b"]);
  });
});

describe("setPoolPrimary", () => {
  it("sends the machine, Auto without one, and returns the host's reason on a refusal", async () => {
    const frames: unknown[] = [];
    const ok = { command: async (frame: unknown) => { frames.push(frame); return { ok: true, value: { poolPrimary: { primarySet: "m-c" } } }; } };
    expect(await setPoolPrimary(ok as never, "m-c")).toEqual({ ok: true, primarySet: "m-c" });
    const auto = { command: async (frame: unknown) => { frames.push(frame); return { ok: true, value: { poolPrimary: {} } }; } };
    expect(await setPoolPrimary(auto as never, null)).toEqual({ ok: true, primarySet: null });
    expect(frames).toEqual([{ type: "pool_primary_set", primary: "m-c" }, { type: "pool_primary_set" }]);
    const refused = { command: async () => ({ ok: false, error: { message: "a worker" } }) };
    expect(await setPoolPrimary(refused as never, "m-w")).toEqual({ ok: false, message: "a worker" });
    const thrown = { command: async () => { throw new Error("socket closed"); } };
    expect(await setPoolPrimary(thrown as never, "m-c")).toEqual({ ok: false, message: "socket closed" });
  });
});
