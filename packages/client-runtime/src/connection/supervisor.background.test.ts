import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import type { ConnectionCatalogEntry } from "./catalog.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import { TARGET, awaitState, makeHarness, transient } from "./supervisorTestSupport.ts";

const TARGET_ENTRY: ConnectionCatalogEntry = { target: TARGET, profile: Option.none(), enabled: true };

it.effect("a failing connection dials no more while the app is in the background, and at once on its return", () =>
  Effect.gen(function* () {
    const harness = yield* makeHarness({ random: 0.25, prepare: () => Effect.fail(transient()) });
    const supervisor = yield* EnvironmentSupervisor.make(TARGET_ENTRY, { initiallyDesired: true }).pipe(
      Effect.provide(harness.dependencies),
    );
    yield* awaitState(supervisor.state, (state) => state.phase === "backoff");
    const before = yield* Ref.get(harness.prepareCount);

    yield* harness.wake("background");
    yield* TestClock.adjust(0);
    // A network change in the background redials no more than the backoff does.
    yield* harness.wake("network-changed");
    for (let minute = 0; minute < 10; minute += 1) yield* TestClock.adjust("1 minute");
    // Before: the backoff kept dialing (1.25 s, 2.5 s, ... up to its cap) for the whole 10 minutes.
    expect(yield* Ref.get(harness.prepareCount)).toBe(before);
    expect(yield* SubscriptionRef.get(supervisor.state)).toMatchObject({ phase: "backoff", retryAt: null });

    yield* harness.wake("application-active-probe");
    yield* TestClock.adjust(0);
    expect(yield* Ref.get(harness.prepareCount)).toBe(before + 1);
  }).pipe(Effect.provide(TestClock.layer())),
);

it.effect("a connected socket stays open in the background", () =>
  Effect.gen(function* () {
    const harness = yield* makeHarness({ random: 0.25 });
    const supervisor = yield* EnvironmentSupervisor.make(TARGET_ENTRY, { initiallyDesired: true }).pipe(
      Effect.provide(harness.dependencies),
    );
    yield* awaitState(supervisor.state, (state) => state.phase === "connected");
    yield* harness.wake("background");
    for (let minute = 0; minute < 5; minute += 1) yield* TestClock.adjust("1 minute");
    expect(yield* SubscriptionRef.get(supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
    expect(yield* Ref.get(harness.sessionCount)).toBe(1);
    yield* harness.wake("application-active-probe");
    yield* TestClock.adjust("1 minute");
    expect(yield* SubscriptionRef.get(supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
  }).pipe(Effect.provide(TestClock.layer())),
);
