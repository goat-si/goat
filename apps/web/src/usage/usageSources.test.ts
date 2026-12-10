import { describe, expect, it } from "vitest";
import { applyFleetUsageFrame, createFleetUsageState, fleetUsageMachines, type FleetUsageFrame } from "@goat2/client";
import type { FleetMachine, FleetMachineUsage, MachineState } from "@goat2/contracts-rs";
import { buildFleetAccountQuotaView } from "./fleetAccountQuota.ts";
import { buildUsageSources, type LocalUsageSourceInput } from "./usageSources.ts";

const NOW = Date.parse("2026-12-09T00:10:00.000Z");
const KEY_B = "acct1_" + "b".repeat(32);

const reading = (nodeId: string, state: MachineState, usedPercent: number, lastSeenAt?: string): FleetMachineUsage => ({
  machine: { nodeId, name: nodeId.toUpperCase() },
  state,
  ...(lastSeenAt ? { lastSeenAt } : {}),
  providers: [
    {
      instanceId: "codex",
      driver: "codex",
      displayName: "Codex",
      usage: {
        providerInstanceId: "codex",
        checkedAt: "2026-12-09T00:00:00.000Z",
        accountKey: KEY_B,
        accountLabel: "b\u2022\u2022\u2022@example.com",
        windows: [{ id: "5h", kind: "session", label: "5h window", usedPercent, resetsAt: "2026-12-09T05:00:00.000Z" }],
      },
    },
  ],
});

const fleetMachine = (nodeId: string, state: MachineState, lastSeenAt?: string): FleetMachine =>
  ({ status: { machine: { nodeId, name: nodeId.toUpperCase() }, state, ...(lastSeenAt ? { lastSeenAt } : {}) } }) as FleetMachine;

const local: LocalUsageSourceInput = {
  machine: { nodeId: "local", name: "This Mac" },
  state: "online",
  lastSeenAt: null,
  feedStatus: "live",
  refusal: null,
  entries: [],
};

const LIVE = { fleetUsageStatus: "live", fleetUsageRefusal: null } as const;

function fold(frames: ReadonlyArray<FleetUsageFrame>) {
  let state = createFleetUsageState();
  for (const frame of frames) state = applyFleetUsageFrame(state, frame);
  return fleetUsageMachines(state);
}

describe("buildUsageSources with the fleet usage feed", () => {
  it("keeps an offline machine's last reading, state and lastSeenAt from fleet_usage + fleet_usage_delta", () => {
    const fleetUsage = fold([
      { type: "fleet_usage", subId: "u", seq: 1, machines: [reading("mac-b", "online", 40)] },
      { type: "fleet_usage_delta", subId: "u", seq: 2, updated: [reading("mac-b", "offline", 40, "2026-12-09T00:05:00.000Z")] },
      { type: "fleet_usage_delta", subId: "u", seq: 3 },
    ]);
    const { sources } = buildUsageSources({
      local,
      localNodeKnown: true,
      fleetMachines: [fleetMachine("mac-b", "offline", "2026-12-09T00:05:00.000Z")],
      fleetUsage,
      ...LIVE,
    });
    const offline = sources.find((s) => s.machine.nodeId === "mac-b")!;
    expect(offline.state).toBe("offline");
    expect(offline.lastSeenAt).toBe("2026-12-09T00:05:00.000Z");
    expect(offline.feedStatus).toBe("offline");
    expect(offline.entries?.map((e) => [e.instanceId, e.driver, e.usage?.windows[0]?.usedPercent])).toEqual([["codex", "codex", 40]]);

    const view = buildFleetAccountQuotaView({ sources, now: NOW });
    const summary = view.machines.find((m) => m.nodeId === "mac-b")!;
    expect(summary).toMatchObject({ state: "offline", online: false, lastSeenAt: "2026-12-09T00:05:00.000Z", reportingProviderCount: 1 });
    const card = view.accounts.find((a) => a.machines.some((m) => m.nodeId === "mac-b"))!;
    expect(card.attribution).toBe("keyed");
    expect(card.windows[0]?.usedPercent).toBe(40);
    expect(card.machines.find((m) => m.nodeId === "mac-b")).toMatchObject({ online: false });
  });

  it("before the fleet names this machine, lists feed-only machines and takes the row without lastSeenAt as this host", () => {
    const fleetUsage = fold([
      {
        type: "fleet_usage",
        subId: "u",
        seq: 1,
        // The host's own machine has no lastSeenAt (FleetMachineUsage contract).
        machines: [reading("host-self", "online", 5), reading("mac-c", "offline", 70, "2026-12-08T23:00:00.000Z")],
      },
    ]);
    const { sources, nodeIds } = buildUsageSources({ local, localNodeKnown: false, fleetMachines: [], fleetUsage, ...LIVE });
    expect(sources.map((s) => s.machine.nodeId)).toEqual(["local", "mac-c"]);
    expect([...nodeIds]).toEqual(["local", "mac-c"]);
    expect(sources[1]).toMatchObject({ state: "offline", lastSeenAt: "2026-12-08T23:00:00.000Z", feedStatus: "offline" });
  });

  it("skips machines switched off in the fleet", () => {
    const fleetUsage = fold([
      { type: "fleet_usage", subId: "u", seq: 1, machines: [reading("mac-b", "online", 40, "2026-12-09T00:09:00.000Z"), reading("mac-off", "offline", 1, "2026-12-01T00:00:00.000Z")] },
    ]);
    const off = { ...fleetMachine("mac-off", "offline"), status: { ...fleetMachine("mac-off", "offline").status, enabled: false } } as FleetMachine;
    const { sources } = buildUsageSources({
      local,
      localNodeKnown: true,
      fleetMachines: [fleetMachine("mac-b", "online", "2026-12-09T00:09:00.000Z"), off],
      fleetUsage,
      ...LIVE,
    });
    expect(sources.map((s) => s.machine.nodeId)).toEqual(["local", "mac-b"]);
    expect(sources[1]).toMatchObject({ feedStatus: "live", entriesFrom: "fleetUsage" });
  });

  it("shows the kept readings while the fleet usage feed resubscribes", () => {
    const fleetUsage = fold([{ type: "fleet_usage", subId: "u", seq: 1, machines: [reading("mac-b", "online", 40, "2026-12-09T00:09:00.000Z")] }]);
    const { sources } = buildUsageSources({ local, localNodeKnown: true, fleetMachines: [fleetMachine("mac-b", "online")], fleetUsage, fleetUsageStatus: "loading", fleetUsageRefusal: null });
    expect(sources[1]?.feedStatus).toBe("loading");
    expect(sources[1]?.entries?.map((e) => e.usage?.windows[0]?.usedPercent)).toEqual([40]);
  });
  it("once the fleet names this machine, matches the host's row by node id and keeps a remote row without lastSeenAt", () => {
    const remoteNoAge: FleetMachineUsage = { ...reading("mac-d", "online", 33), lastSeenAt: undefined } as unknown as FleetMachineUsage;
    delete (remoteNoAge as { lastSeenAt?: string }).lastSeenAt;
    const fleetUsage = fold([{ type: "fleet_usage", subId: "u", seq: 1, machines: [reading("local", "online", 5), remoteNoAge] }]);
    const { sources } = buildUsageSources({ local: { ...local, entries: null, feedStatus: "loading" }, localNodeKnown: true, fleetMachines: [], fleetUsage, ...LIVE });
    expect(sources.map((s) => s.machine.nodeId)).toEqual(["local", "mac-d"]);
    expect(sources[0]?.entries?.map((e) => e.usage?.windows[0]?.usedPercent)).toEqual([5]);
    expect(sources[0]?.entriesFrom).toBe("fleetUsage");
    expect(sources[1]).toMatchObject({ lastSeenAt: null, entriesFrom: "fleetUsage" });
  });

  it("never infers that two cached readings without an account key are one account", () => {
    const unkeyed = (nodeId: string): FleetMachineUsage => {
      const r = reading(nodeId, "offline", 40, "2026-12-09T00:05:00.000Z");
      const p = r.providers[0]!;
      // Same rolling reset second on both machines: providers-list entries would be merged as "inferred".
      return { ...r, providers: [{ ...p, usage: { providerInstanceId: "codex", checkedAt: p.usage.checkedAt, windows: [{ id: "5h", kind: "session", label: "5h window", usedPercent: 40, resetsAt: "2026-12-09T05:00:07.000Z" }] } }] };
    };
    const fleetUsage = fold([{ type: "fleet_usage", subId: "u", seq: 1, machines: [unkeyed("mac-b"), unkeyed("mac-c")] }]);
    const { sources } = buildUsageSources({
      local,
      localNodeKnown: true,
      fleetMachines: [fleetMachine("mac-b", "offline"), fleetMachine("mac-c", "offline")],
      fleetUsage,
      ...LIVE,
    });
    const view = buildFleetAccountQuotaView({ sources, now: NOW });
    const codex = view.accounts.filter((a) => a.driver === "codex");
    expect(codex).toHaveLength(2);
    expect(codex.every((a) => a.attribution === "unattributed")).toBe(true);
  });
});

// Track C-2: the Usage page reads remote machines from the host's one subscribe_fleet_usage stream, never from a
// provider stream per machine. A remote machine's status follows that feed and its own state.
describe("buildUsageSources from the host's fleet usage feed alone", () => {
  /** A reading as the host reports it: no account key, and the route the instance used. */
  const routed = (nodeId: string, route: "custom" | "native" | undefined): FleetMachineUsage => {
    const r = reading(nodeId, "online", 30, "2026-12-09T00:09:00.000Z");
    const p = r.providers[0]!;
    const usage = {
      providerInstanceId: "codex",
      checkedAt: p.usage.checkedAt,
      ...(route !== undefined ? { route } : {}),
      windows: [{ id: "5h", kind: "session" as const, label: "5h window", usedPercent: 30, resetsAt: "2026-12-09T05:00:07.000Z" }],
    };
    return { ...r, providers: [{ ...p, usage }] };
  };

  it("an online machine is live from the host feed with its readings", () => {
    const fleetUsage = fold([{ type: "fleet_usage", subId: "u", seq: 1, machines: [reading("mac-b", "online", 40, "2026-12-09T00:09:00.000Z")] }]);
    const { sources } = buildUsageSources({
      local,
      localNodeKnown: true,
      fleetMachines: [fleetMachine("mac-b", "online")],
      fleetUsage,
      fleetUsageStatus: "live",
      fleetUsageRefusal: null,
    });
    expect(sources[1]).toMatchObject({ feedStatus: "live", lastSeenAt: "2026-12-09T00:09:00.000Z", entriesFrom: "fleetUsage" });
    expect(sources[1]?.entries?.map((e) => e.usage?.windows[0]?.usedPercent)).toEqual([40]);
  });

  it("an online machine without readings is live with no providers, never loading forever", () => {
    const { sources } = buildUsageSources({
      local,
      localNodeKnown: true,
      fleetMachines: [fleetMachine("mac-b", "online")],
      fleetUsage: [],
      fleetUsageStatus: "live",
      fleetUsageRefusal: null,
    });
    expect(sources[1]).toMatchObject({ feedStatus: "live", entries: [] });
  });

  it("remote machines read loading until the first snapshot and refused with the host's message", () => {
    const input = { local, localNodeKnown: true, fleetMachines: [fleetMachine("mac-b", "online"), fleetMachine("mac-c", "offline")], fleetUsage: [] };
    const loading = buildUsageSources({ ...input, fleetUsageStatus: "loading", fleetUsageRefusal: null }).sources;
    expect(loading.map((s) => s.feedStatus)).toEqual(["live", "loading", "offline"]);
    const refused = buildUsageSources({ ...input, fleetUsageStatus: "refused", fleetUsageRefusal: "fleet usage is not served" }).sources;
    expect(refused[1]).toMatchObject({ feedStatus: "refused", refusal: "fleet usage is not served" });
    expect(refused[2]).toMatchObject({ feedStatus: "offline" });
  });

  it("same-route readings (custom or native) with matching rolling resets fold into one inferred account; route-less or mixed routes stay apart", () => {
    const view = (routes: readonly ("custom" | "native" | undefined)[]) => {
      const fleetUsage = fold([
        {
          type: "fleet_usage",
          subId: "u",
          seq: 1,
          machines: routes.map((route, i) => routed(`mac-${i}`, route)),
        },
      ]);
      const { sources } = buildUsageSources({
        local,
        localNodeKnown: true,
        fleetMachines: routes.map((_, i) => fleetMachine(`mac-${i}`, "online")),
        fleetUsage,
        fleetUsageStatus: "live",
        fleetUsageRefusal: null,
      });
      return buildFleetAccountQuotaView({ sources, now: NOW }).accounts.filter((a) => a.driver === "codex");
    };
    const customInferred = view(["custom", "custom"]);
    expect(customInferred).toHaveLength(1);
    expect(customInferred[0]?.attribution).toBe("inferred");
    expect(customInferred[0]?.machines.map((m) => m.nodeId)).toEqual(["mac-0", "mac-1"]);
    const nativeInferred = view(["native", "native"]);
    expect(nativeInferred).toHaveLength(1);
    expect(nativeInferred[0]?.attribution).toBe("inferred");
    expect(nativeInferred[0]?.machines.map((m) => m.nodeId)).toEqual(["mac-0", "mac-1"]);
    // Native and custom never mix; older hosts omitting route stay apart.
    expect(view(["native", "custom"]).map((a) => a.attribution)).toEqual(["unattributed", "unattributed"]);
    expect(view([undefined, undefined]).map((a) => a.attribution)).toEqual(["unattributed", "unattributed"]);
  });

  it("a selected remote machine shows its readings only: no provider without a reading, none shown as not set up", () => {
    const fleetUsage = fold([{ type: "fleet_usage", subId: "u", seq: 1, machines: [reading("mac-b", "online", 40, "2026-12-09T00:09:00.000Z")] }]);
    const { sources } = buildUsageSources({ local, localNodeKnown: true, fleetMachines: [fleetMachine("mac-b", "online")], fleetUsage, ...LIVE });
    const remote = sources[1]!;
    expect(remote.entries?.map((e) => e.instanceId)).toEqual(["codex"]);
    const view = buildFleetAccountQuotaView({ sources: [remote], now: NOW });
    expect(view.quiet).toEqual([]);
    expect(view.sidebarProviders.map((p) => p.kind)).toEqual(["codex"]);
  });
});
