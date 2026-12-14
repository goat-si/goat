import { describe, expect, it } from "@effect/vitest";
import type { FleetMachineUsage } from "@goat2/contracts-rs";
import { Effect, Stream } from "effect";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD,
  registerGoat2UsageMethods,
  subscribeGoat2FleetUsage,
  type Goat2FleetUsageUpdate,
} from "./usageMethods.ts";
import { makeGoat2Wire } from "./wire.ts";

const usage = (
  nodeId: string,
  state: FleetMachineUsage["state"],
  usedPercent: number,
  lastSeenAt?: string,
): FleetMachineUsage => ({
  machine: { nodeId, name: nodeId.toUpperCase() },
  state,
  ...(lastSeenAt ? { lastSeenAt } : {}),
  providers: [
    {
      instanceId: "codex",
      driver: "codex",
      usage: {
        providerInstanceId: "codex",
        checkedAt: "2026-12-09T00:00:00Z",
        windows: [{ id: "5h", kind: "session", label: "5h window", usedPercent }],
      },
    },
  ],
});

const subIdsOf = (host: ReturnType<typeof makeHostDouble>) =>
  host.sent.filter((frame) => frame.type === "subscribe_fleet_usage").map((frame) => (frame as { subId: string }).subId);

const view = (update: Goat2FleetUsageUpdate) =>
  update.machines.map((m) => `${m.machine.nodeId}:${m.state}:${m.lastSeenAt ?? "-"}:${m.providers[0]?.usage.windows[0]?.usedPercent}`);

/** A host that answers the n-th subscribe_fleet_usage (0-based) with answers(n, subId), as goat2-host would. */
function fleetUsageHost(answers: (n: number, subId: string) => ReadonlyArray<object>) {
  let n = 0;
  return makeHostDouble({
    onSend: (frame, { push }) => {
      if (frame.type !== "subscribe_fleet_usage") return;
      for (const reply of answers(n++, frame.subId)) push({ ...reply, subId: frame.subId });
    },
  });
}

function collect(host: ReturnType<typeof makeHostDouble>, take: number) {
  return Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket);
        const updates = yield* subscribeGoat2FleetUsage(wire).pipe(Stream.take(take), Stream.runCollect);
        return Array.from(updates).map(view);
      }),
    ),
  );
}

describe("subscribeGoat2FleetUsage", () => {
  it("folds the snapshot and its deltas and keeps an offline machine's last reading, state and lastSeenAt", async () => {
    const host = fleetUsageHost(() => [
      { type: "fleet_usage", seq: 1, machines: [usage("b", "online", 20), usage("a", "online", 10)] },
      // b goes offline: the host resends it with its state and lastSeenAt, readings unchanged.
      { type: "fleet_usage_delta", seq: 2, updated: [usage("b", "offline", 20, "2026-12-09T00:05:00Z")] },
      // A duplicate emits nothing; an empty delta must not drop anything.
      { type: "fleet_usage_delta", seq: 2, removed: ["a"] },
      { type: "fleet_usage_delta", seq: 3 },
      { type: "fleet_usage_delta", seq: 4, removed: ["a"] },
    ]);
    expect(await collect(host, 4)).toEqual([
      ["a:online:-:10", "b:online:-:20"],
      ["a:online:-:10", "b:offline:2026-12-09T00:05:00Z:20"],
      ["a:online:-:10", "b:offline:2026-12-09T00:05:00Z:20"],
      ["b:offline:2026-12-09T00:05:00Z:20"],
    ]);
    expect(subIdsOf(host)).toHaveLength(1);
  });

  it("subscribes again on a seq gap and keeps the old readings until the new snapshot", async () => {
    const host = fleetUsageHost((n) =>
      n === 0
        ? [
            { type: "fleet_usage", seq: 1, machines: [usage("a", "offline", 10, "2026-12-09T00:01:00Z")] },
            { type: "fleet_usage_delta", seq: 3, updated: [usage("a", "online", 99)] },
          ]
        : [{ type: "fleet_usage", seq: 7, machines: [usage("a", "online", 50)] }],
    );
    expect(await collect(host, 2)).toEqual([["a:offline:2026-12-09T00:01:00Z:10"], ["a:online:-:50"]]);
    const ids = subIdsOf(host);
    expect(ids).toHaveLength(2);
    expect(host.sent).toContainEqual({ type: "unsubscribe", subId: ids[0] });
  });

  it("is reachable as a goat2 session method and the wire reports the host_status.fleetUsage capability", async () => {
    expect(typeof registerGoat2UsageMethods()[GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD]).toBe("function");
    const host = makeHostDouble({
      subscriptions: { subscribe_host_status: [{ type: "host_status", fleetUsage: true } as never] },
    });
    const capability = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const before = wire.fleetUsage();
          yield* wire.probe;
          return [before, wire.fleetUsage()];
        }),
      ),
    );
    expect(capability).toEqual([null, true]);
  });
});

it("checks delayed host support before starting the phone feed and skips older hosts", async () => {
  for (const supported of [false, true]) {
    const host = makeHostDouble({
      subscriptions: { subscribe_host_status: [{ type: "host_status", ...(supported ? { fleetUsage: true } : {}) } as never] },
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_fleet_usage") {
          push({ type: "fleet_usage", subId: frame.subId, seq: 1, machines: [usage("mini", "online", 35)] });
        }
      },
    });
    const rows = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* registerGoat2UsageMethods()[GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD](wire).pipe(Stream.take(1), Stream.runCollect);
    })));
    expect(subIdsOf(host)).toHaveLength(supported ? 1 : 0);
    expect(Array.from(rows).map(view)).toEqual(supported ? [["mini:online:-:35"]] : []);
  }
});
