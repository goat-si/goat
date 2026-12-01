import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Ref from "effect/Ref";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import { Goat2PenConnectionTarget } from "./model.ts";
import * as EnvironmentRegistry from "./registry.ts";
import { awaitConnectionState, makeHarness } from "./registry.testkit.ts";

function makePenTarget(index: number): Goat2PenConnectionTarget {
  return new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make(`pen-env-${index}`),
    label: `Machine ${index}`,
    connectionId: `pen:node-${index}`,
    nodeId: `node-${index}`,
    noisePub: "pub",
    relays: ["wss://relay.example"],
    phoneKeyRef: `key-${index}`,
  });
}

describe("EnvironmentRegistry bounded maxConcurrentConnections", () => {
  it.effect(
    "gates <= 2 active connections across 30 enabled environments and switches demand cleanly with zero evict-and-redial loop",
    () =>
      Effect.gen(function* () {
        const targets = Array.from({ length: 30 }, (_, idx) => makePenTarget(idx + 1));
        const envIds = targets.map((t) => t.environmentId);
        const harness = yield* makeHarness(targets, [], [], {
          maxConcurrentConnections: 2,
        });

        yield* Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
          yield* registry.start;
          yield* awaitConnectionState(registry, envIds[0]!, (s) => s.phase === "connected");
          yield* awaitConnectionState(registry, envIds[1]!, (s) => s.phase === "connected");
          yield* TestClock.adjust("500 millis");

          // Only 2 of 30 enabled environments connect on start!
          const initialSessions = yield* Ref.get(harness.sessions);
          expect(initialSessions).toHaveLength(2);
          const initialConnectedRoutes = [...(yield* Ref.get(harness.connectedRoutes))].sort();
          expect(initialConnectedRoutes).toEqual(["pen:node-1", "pen:node-2"]);

          // Reading state for an inactive environment (env 15) must NOT dial it.
          const env15State = yield* registry.state(envIds[14]!);
          expect(env15State.desired).toBe(false);
          expect(env15State.phase).toBe("available");
          yield* TestClock.adjust("500 millis");
          expect(yield* Ref.get(harness.sessions)).toHaveLength(2);

          // Explicit home only -> fills remaining slot up to cap = 2 (keeps env-1 + env-2).
          yield* registry.setActiveDemand!({
            homeEnvironmentId: envIds[0]!,
            focusedEnvironmentId: null,
          });
          yield* TestClock.adjust("500 millis");
          expect((yield* registry.activeDemandIds!)?.size).toBe(2);
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          expect((yield* registry.state(envIds[1]!)).phase).toBe("connected");

          // Focusing env-12 connects env-12 and cleanly evicts env-2 (<= 2 total active: env-1 + env-12).
          yield* registry.setActiveDemand!({
            homeEnvironmentId: envIds[0]!,
            focusedEnvironmentId: envIds[11]!,
          });
          yield* awaitConnectionState(registry, envIds[1]!, (s) => !s.desired && s.phase === "available");
          yield* awaitConnectionState(registry, envIds[11]!, (s) => s.phase === "connected");
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          expect((yield* registry.state(envIds[11]!)).phase).toBe("connected");
          expect((yield* registry.activeDemandIds!)?.size).toBe(2);

          // Explicit focus without home still fills the remaining slot with env-1 (never drops to 1).
          yield* registry.setActiveDemand!({
            homeEnvironmentId: null,
            focusedEnvironmentId: envIds[19]!,
          });
          yield* awaitConnectionState(registry, envIds[11]!, (s) => !s.desired && s.phase === "available");
          yield* awaitConnectionState(registry, envIds[19]!, (s) => s.phase === "connected");
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          expect((yield* registry.activeDemandIds!)?.size).toBe(2);
          yield* TestClock.adjust("5 seconds");

          // Calling reconnect on an inactive environment (env-25) promotes it into active demand.
          yield* registry.reconnect(envIds[24]!);
          yield* awaitConnectionState(registry, envIds[19]!, (s) => !s.desired && s.phase === "available");
          yield* awaitConnectionState(registry, envIds[24]!, (s) => s.phase === "connected");
          expect((yield* registry.activeDemandIds!)?.has(envIds[24]!)).toBe(true);
          expect((yield* registry.activeDemandIds!)?.size).toBe(2);
          yield* TestClock.adjust("5 seconds");

          // Verify zero redials on evicted supervisors: only 5 total sessions ever created across 30 hosts.
          expect(yield* Ref.get(harness.releasedSessions)).toBe(3);
          expect(yield* Ref.get(harness.sessions)).toHaveLength(5);
          const allConnectedRoutes = [...(yield* Ref.get(harness.connectedRoutes))].sort();
          expect(allConnectedRoutes).toEqual([
            "pen:node-1",
            "pen:node-12",
            "pen:node-2",
            "pen:node-20",
            "pen:node-25",
          ]);
          expect((yield* SubscriptionRef.get(registry.entries)).size).toBe(30);
        }).pipe(Effect.provide(harness.layer), Effect.scoped);
      }),
  );
});
