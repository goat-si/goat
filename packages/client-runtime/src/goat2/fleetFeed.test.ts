import { describe, expect, it } from "@effect/vitest";
import type { FleetMachine } from "@goat2/contracts-rs";
import { Duration, Effect, Queue } from "effect";
import { followGoat2Fleet } from "./fleetFeed.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const summary = (nodeId: string, state: "online" | "offline" = "online") => ({
  machine: { nodeId, name: nodeId.toUpperCase() },
  state,
  running: 1,
  lastSeenAt: "2026-12-04T00:00:00Z",
});
const names = (machines: ReadonlyArray<FleetMachine>) => machines.map((m) => m.status.machine.nodeId + ":" + m.status.state);

const follow = (host: ReturnType<typeof makeHostDouble>, firstFrameMs?: number, push?: () => void) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket);
        const seen: Array<Array<string>> = [];
        yield* followGoat2Fleet(wire, (machines) => void seen.push(names(machines)), firstFrameMs === undefined ? undefined : { firstFrameMs }).pipe(
          Effect.forkScoped,
        );
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        yield* Effect.sleep("60 millis");
        push?.();
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        yield* Effect.sleep(Duration.millis((firstFrameMs ?? 0) + 60));
        return seen;
      }),
    ),
  );

describe("followGoat2Fleet", () => {
  const followHomes = (host: ReturnType<typeof makeHostDouble>, count: number) =>
    Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const homes = yield* Queue.unbounded<string | null | undefined>();
      yield* followGoat2Fleet(wire, (_, home) => void Queue.offerUnsafe(homes, home)).pipe(Effect.forkScoped);
      return yield* Effect.all(Array.from({ length: count }, () => Queue.take(homes)));
    })));

  it("keeps Home unknown through a provisional delta until the current summary arrives", async () => {
    const host = makeHostDouble({
      subscriptions: { subscribe_fleet_summary: [
        { type: "fleet_delta", seq: 1, homeNodeId: "early" },
        { type: "fleet_summary", seq: 2, machines: [], alertCount: 0, homeNodeId: "current" },
      ] },
    });
    expect(await followHomes(host, 2)).toEqual([undefined, "current"]);
  });

  it("keeps Home through unrelated deltas, replaces it on summaries and clears it on null", async () => {
    const host = makeHostDouble({
      subscriptions: { subscribe_fleet_summary: [
        { type: "fleet_summary", seq: 1, machines: [], alertCount: 0, homeNodeId: "a" },
        { type: "fleet_delta", seq: 2, alertCount: 2 },
        { type: "fleet_delta", seq: 3, homeNodeId: "b" },
        { type: "fleet_delta", seq: 4, homeNodeId: null },
        { type: "fleet_delta", seq: 5, homeNodeId: "c" },
        { type: "fleet_summary", seq: 6, machines: [], alertCount: 0 },
      ] },
    });
    expect(await followHomes(host, 6)).toEqual(["a", "a", "b", null, "c", null]);
  });

  it("prefers full snapshot Home and falls back to control-plane Home", async () => {
    const controlPlane = { state: "healthy", voterNodeIds: [], homeNodeId: "b" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_fleet_summary: [{ type: "error", code: "unknown_frame", message: "no" }],
        subscribe_fleet: [
          { type: "fleet", snapshot: { machines: [], home: { nodeId: "a", voterCount: 1 }, controlPlane } },
          { type: "fleet", snapshot: { machines: [], controlPlane } },
          { type: "fleet", snapshot: { machines: [] } },
        ],
      },
    });
    expect(await followHomes(host, 3)).toEqual(["a", "b", null]);
  });

  it("reads the compact summary and its deltas, sorted by node id, and never opens the whole-fleet feed", async () => {
    const host = makeHostDouble({
      subscriptions: { subscribe_fleet_summary: [{ type: "fleet_summary", seq: 1, machines: [summary("b"), summary("a")], alertCount: 0 }] as never },
    });
    const seen = await follow(host, undefined, () => {
      const sub = host.sent.find((frame) => frame.type === "subscribe_fleet_summary");
      host.push({ type: "fleet_delta", subId: (sub as { subId: string }).subId, seq: 2, updated: [summary("c", "offline")], removed: ["a"] });
    });
    expect(seen).toEqual([["a:online", "b:online"], ["b:online", "c:offline"]]);
    expect(host.sent.some((frame) => frame.type === "subscribe_fleet")).toBe(false);
  });

  it("falls back to the whole-fleet feed when the host refuses the summary", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_fleet_summary: [{ type: "error", code: "unknown_frame", message: "no" }] as never,
        subscribe_fleet: [{ type: "fleet", snapshot: { machines: [{ status: { machine: { nodeId: "x", name: "X" }, state: "online" } }] } }] as never,
      },
    });
    expect(await follow(host)).toEqual([["x:online"]]);
  });

  it("falls back to the whole-fleet feed when an older host never answers the summary (it drops unknown frames)", async () => {
    const host = makeHostDouble({
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_fleet") {
          push({ type: "fleet", subId: frame.subId, snapshot: { machines: [{ status: { machine: { nodeId: "x", name: "X" }, state: "online" } }] } });
        }
      },
      subscriptions: { subscribe_fleet_summary: [] },
    });
    expect(await follow(host, 100)).toEqual([["x:online"]]);
  });

  it("applies delta updates before removals, publishes empty deltas, and still falls back when only a delta arrives before summary", async () => {
    const host = makeHostDouble({
      subscriptions: { subscribe_fleet_summary: [{ type: "fleet_summary", seq: 1, machines: [summary("a")], alertCount: 0 }] as never },
    });
    const seen = await follow(host, undefined, () => {
      const sub = host.sent.find((frame) => frame.type === "subscribe_fleet_summary") as { subId: string };
      // Same node updated AND removed in one delta -> removal wins.
      host.push({ type: "fleet_delta", subId: sub.subId, seq: 2, updated: [summary("b", "offline")], removed: ["b"] });
      // Empty delta still publishes.
      host.push({ type: "fleet_delta", subId: sub.subId, seq: 3 });
    });
    expect(seen).toEqual([["a:online"], ["a:online"], ["a:online"]]);

    // Delta arriving before any fleet_summary does NOT mark answered -> falls back after timeout.
    const deltaOnlyHost = makeHostDouble({
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_fleet") {
          push({ type: "fleet", subId: frame.subId, snapshot: { machines: [{ status: { machine: { nodeId: "fallback", name: "FB" }, state: "online" } }] } });
        }
      },
      subscriptions: {
        subscribe_fleet_summary: [{ type: "fleet_delta", seq: 1, updated: [summary("early")] }] as never,
      },
    });
    expect(await follow(deltaOnlyHost, 100)).toEqual([["early:online"], ["fallback:online"]]);
  });
});
