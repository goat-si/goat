import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import type { ConnectionCatalogEntry } from "./catalog.ts";
import { Goat2PenConnectionTarget } from "./model.ts";
import * as EnvironmentRegistry from "./registry.ts";
import { activeDemandIds } from "./registryDemand.ts";
import { awaitConnectionState, makeHarness } from "./registry.testkit.ts";
import { EnvironmentSupervisor } from "./supervisor.ts";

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

function makeCatalogEntries(
  count: number,
  options?: { readonly disabled?: ReadonlySet<number>; readonly unsupported?: ReadonlySet<number> },
): Map<EnvironmentId, ConnectionCatalogEntry> {
  const entries = new Map<EnvironmentId, ConnectionCatalogEntry>();
  for (let i = 1; i <= count; i++) {
    const target = makePenTarget(i);
    entries.set(target.environmentId, {
      target,
      profile: Option.none(),
      enabled: !(options?.disabled?.has(i) ?? false),
      ...(options?.unsupported?.has(i) ? { unsupportedReason: "unsupported" } : {}),
    });
  }
  return entries;
}

describe("activeDemandIds pure rules", () => {
  it("returns null when unbounded and empty set when cap is 0", () => {
    const entries = makeCatalogEntries(5);
    expect(activeDemandIds(entries, {}, undefined)).toBeNull();
    expect(activeDemandIds(entries, { homeEnvironmentId: EnvironmentId.make("pen-env-1") }, 0)).toEqual(
      new Set(),
    );
  });

  it("bootstraps at most 1 Home entry on cold start and never refills Socket #2", () => {
    const entries = makeCatalogEntries(30);
    const env1 = EnvironmentId.make("pen-env-1");
    const env12 = EnvironmentId.make("pen-env-12");
    const env20 = EnvironmentId.make("pen-env-20");

    // Cold startup (home: null, focus: null) -> only 1 fallback Home socket.
    expect([...(activeDemandIds(entries, { homeEnvironmentId: null, focusedEnvironmentId: null }, 2) ?? [])]).toEqual([
      env1,
    ]);

    // Explicit home only -> only 1 socket, zero Socket #2 refill.
    expect([
      ...(activeDemandIds(entries, { homeEnvironmentId: env1, focusedEnvironmentId: null }, 2) ?? []),
    ]).toEqual([env1]);

    // Focus same as home -> only 1 socket, zero Socket #2 refill.
    expect([
      ...(activeDemandIds(entries, { homeEnvironmentId: env1, focusedEnvironmentId: env1 }, 2) ?? []),
    ]).toEqual([env1]);

    // Focusing a second machine -> opens Socket #2 (size 2).
    expect([
      ...(activeDemandIds(entries, { homeEnvironmentId: env1, focusedEnvironmentId: env12 }, 2) ?? []),
    ]).toEqual([env1, env12]);

    // Releasing focus after idle/background eviction -> drops cleanly to 1 socket (env-1).
    expect([
      ...(activeDemandIds(entries, { homeEnvironmentId: env1, focusedEnvironmentId: null }, 2) ?? []),
    ]).toEqual([env1]);

    // Explicit focus without home -> keeps ONLY env-20 (size 1, no arbitrary Socket #2 refill).
    expect([
      ...(activeDemandIds(entries, { homeEnvironmentId: null, focusedEnvironmentId: env20 }, 2) ?? []),
    ]).toEqual([env20]);

    // Cap = 1 prioritizes home over focus.
    expect([
      ...(activeDemandIds(entries, { homeEnvironmentId: env1, focusedEnvironmentId: env12 }, 1) ?? []),
    ]).toEqual([env1]);
  });

  it("falls back to at most 1 eligible entry when stored home is disabled or removed", () => {
    const entries = makeCatalogEntries(5, { disabled: new Set([1]), unsupported: new Set([2]) });
    const env1 = EnvironmentId.make("pen-env-1");
    const env3 = EnvironmentId.make("pen-env-3");
    const env5 = EnvironmentId.make("pen-env-5");

    // Stored home disabled & no focus -> fallback to first eligible entry (env-3), size 1.
    expect([
      ...(activeDemandIds(entries, { homeEnvironmentId: env1, focusedEnvironmentId: null }, 2) ?? []),
    ]).toEqual([env3]);

    // Stored home removed & focus eligible -> only focused entry (env-5), size 1.
    expect([
      ...(activeDemandIds(
        entries,
        { homeEnvironmentId: EnvironmentId.make("removed-env"), focusedEnvironmentId: env5 },
        2,
      ) ?? []),
    ]).toEqual([env5]);
  });
});

describe("EnvironmentRegistry bounded maxConcurrentConnections", () => {
  it.effect(
    "bootstraps 1 Home socket across 30 environments, opens Socket #2 only on explicit focus, and never refills Socket #2 after eviction",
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
          yield* TestClock.adjust("500 millis");

          // On cold startup with 30 enabled environments and no explicit focus, only 1 Home socket connects (not 2!).
          expect(yield* Ref.get(harness.sessions)).toHaveLength(1);
          expect([...(yield* Ref.get(harness.connectedRoutes))]).toEqual(["pen:node-1"]);
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);

          // Reading state for an inactive environment (env-2 or env-15) must NOT dial it.
          const env2State = yield* registry.state(envIds[1]!);
          expect(env2State.desired).toBe(false);
          expect(env2State.phase).toBe("available");
          const env15State = yield* registry.state(envIds[14]!);
          expect(env15State.desired).toBe(false);
          expect(env15State.phase).toBe("available");
          yield* TestClock.adjust("500 millis");
          expect(yield* Ref.get(harness.sessions)).toHaveLength(1);

          // Explicit home only (home: env-1, focus: null) keeps ONLY 1 socket (env-1), zero Socket #2 dial.
          yield* registry.setActiveDemand!({
            homeEnvironmentId: envIds[0]!,
            focusedEnvironmentId: null,
          });
          yield* TestClock.adjust("500 millis");
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          expect((yield* registry.state(envIds[1]!)).phase).toBe("available");
          expect(yield* Ref.get(harness.sessions)).toHaveLength(1);

          // Focusing env-1 (same as home) keeps size 1.
          yield* registry.setActiveDemand!({
            homeEnvironmentId: envIds[0]!,
            focusedEnvironmentId: envIds[0]!,
          });
          yield* TestClock.adjust("500 millis");
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);
          expect(yield* Ref.get(harness.sessions)).toHaveLength(1);

          // Focusing env-12 (home: env-1, focus: env-12) opens Socket #2 (size === 2).
          yield* registry.setActiveDemand!({
            homeEnvironmentId: envIds[0]!,
            focusedEnvironmentId: envIds[11]!,
          });
          yield* awaitConnectionState(registry, envIds[11]!, (s) => s.phase === "connected");
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          expect((yield* registry.state(envIds[11]!)).phase).toBe("connected");
          expect((yield* registry.activeDemandIds!)?.size).toBe(2);

          // Releasing focus / Socket #2 idle or background eviction (home: env-1, focus: null)
          // disconnects env-12 and drops cleanly to 1 socket (env-1) with ZERO refill of env-2 or redial of env-12.
          yield* registry.setActiveDemand!({
            homeEnvironmentId: envIds[0]!,
            focusedEnvironmentId: null,
          });
          yield* awaitConnectionState(registry, envIds[11]!, (s) => !s.desired && s.phase === "available");
          yield* TestClock.adjust("5 seconds");
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          expect((yield* registry.state(envIds[1]!)).phase).toBe("available");
          expect((yield* registry.state(envIds[11]!)).phase).toBe("available");
          expect(yield* Ref.get(harness.sessions)).toHaveLength(2);

          // Explicit focus: env-20 with home: null keeps ONLY env-20 (size 1, no arbitrary Socket #2 refill).
          yield* registry.setActiveDemand!({
            homeEnvironmentId: null,
            focusedEnvironmentId: envIds[19]!,
          });
          yield* awaitConnectionState(registry, envIds[0]!, (s) => !s.desired && s.phase === "available");
          yield* awaitConnectionState(registry, envIds[19]!, (s) => s.phase === "connected");
          yield* TestClock.adjust("5 seconds");
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);
          expect((yield* registry.activeDemandIds!)?.has(envIds[19]!)).toBe(true);
          expect((yield* registry.state(envIds[0]!)).phase).toBe("available");
          expect((yield* registry.state(envIds[1]!)).phase).toBe("available");

          // Restore home = env-1, focus = null, then reconnect(env-25) promotes env-25 into focused demand cleanly.
          yield* registry.setActiveDemand!({
            homeEnvironmentId: envIds[0]!,
            focusedEnvironmentId: null,
          });
          yield* awaitConnectionState(registry, envIds[19]!, (s) => !s.desired && s.phase === "available");
          yield* awaitConnectionState(registry, envIds[0]!, (s) => s.phase === "connected");
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);

          yield* registry.reconnect(envIds[24]!);
          yield* awaitConnectionState(registry, envIds[24]!, (s) => s.phase === "connected");
          expect((yield* registry.activeDemandIds!)?.has(envIds[0]!)).toBe(true);
          expect((yield* registry.activeDemandIds!)?.has(envIds[24]!)).toBe(true);
          expect((yield* registry.activeDemandIds!)?.size).toBe(2);
          yield* TestClock.adjust("5 seconds");

          // Verify zero unwanted Socket #2 refills and zero redials on evicted supervisors:
          // env-1 (initial), env-12, env-20, env-1 (restored), env-25 = 5 sessions total; env-2 was NEVER dialed!
          expect(yield* Ref.get(harness.releasedSessions)).toBe(3);
          expect(yield* Ref.get(harness.sessions)).toHaveLength(5);
          const allConnectedRoutes = [...(yield* Ref.get(harness.connectedRoutes))].sort();
          expect(allConnectedRoutes).toEqual([
            "pen:node-1",
            "pen:node-1",
            "pen:node-12",
            "pen:node-20",
            "pen:node-25",
          ]);
          expect((yield* SubscriptionRef.get(registry.entries)).size).toBe(30);
        }).pipe(Effect.provide(harness.layer), Effect.scoped);
      }),
  );

  it.effect(
    "a demand change leaves machines that were already idle alone: no session is published for them again, and a machine added outside the demand set is not dialed until it is focused",
    () =>
      Effect.gen(function* () {
        const targets = Array.from({ length: 6 }, (_, idx) => makePenTarget(idx + 1));
        const envIds = targets.map((t) => t.environmentId);
        const harness = yield* makeHarness(targets, [], [], { maxConcurrentConnections: 2 });

        yield* Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
          yield* registry.start;
          yield* awaitConnectionState(registry, envIds[0]!, (s) => s.phase === "connected");

          // Every session value the idle env-2 supervisor publishes, from its current (empty) one on.
          const idleSessions = yield* Ref.make<ReadonlyArray<boolean>>([]);
          yield* registry
            .runStream(
              envIds[1]!,
              Stream.unwrap(
                EnvironmentSupervisor.pipe(
                  Effect.map((supervisor) => SubscriptionRef.changes(supervisor.session)),
                ),
              ),
            )
            .pipe(
              Stream.runForEach((session) =>
                Ref.update(idleSessions, (seen) => [...seen, Option.isSome(session)]),
              ),
              Effect.forkScoped,
            );
          yield* TestClock.adjust("500 millis");
          expect(yield* Ref.get(idleSessions)).toEqual([false]);

          // Four demand changes, each of which evicts env-2 (and env-3, env-5, env-6) again.
          for (const focused of [envIds[3]!, null, envIds[3]!, null]) {
            yield* registry.setActiveDemand!({ homeEnvironmentId: envIds[0]!, focusedEnvironmentId: focused });
            yield* TestClock.adjust("1 second");
          }
          yield* awaitConnectionState(registry, envIds[3]!, (s) => !s.desired && s.phase === "available");
          expect(yield* Ref.get(idleSessions)).toEqual([false]);
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          // env-1 once, env-4 twice: the evicted env-4 released its session each time.
          expect(yield* Ref.get(harness.sessions)).toHaveLength(3);
          expect(yield* Ref.get(harness.releasedSessions)).toBe(2);

          // A machine paired while it is outside the demand set joins the catalog without a dial.
          const added = makePenTarget(7);
          expect(yield* registry.registerPen!(added)).toBe(true);
          yield* TestClock.adjust("1 second");
          expect((yield* SubscriptionRef.get(registry.entries)).has(added.environmentId)).toBe(true);
          expect(yield* Ref.get(harness.sessions)).toHaveLength(3);
          const addedState = yield* registry.state(added.environmentId);
          expect(addedState).toMatchObject({ desired: false, phase: "available" });

          // Focusing it dials it; the home machine keeps its session.
          yield* registry.setActiveDemand!({ homeEnvironmentId: envIds[0]!, focusedEnvironmentId: added.environmentId });
          yield* awaitConnectionState(registry, added.environmentId, (s) => s.phase === "connected");
          expect((yield* registry.state(envIds[0]!)).phase).toBe("connected");
          expect([...(yield* Ref.get(harness.connectedRoutes))].at(-1)).toBe("pen:node-7");
          expect(yield* Ref.get(idleSessions)).toEqual([false]);
        }).pipe(Effect.provide(harness.layer), Effect.scoped);
      }),
  );
});
