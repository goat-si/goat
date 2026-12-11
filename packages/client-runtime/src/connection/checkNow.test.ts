import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import { checkSupervisorNow } from "./checkNow.ts";
import {
  AVAILABLE_CONNECTION_STATE,
  Goat2PenConnectionTarget,
  type SupervisorConnectionPhase,
  type SupervisorConnectionState,
} from "./model.ts";
import * as EnvironmentRegistry from "./registry.ts";
import { awaitConnectionState, makeHarness } from "./registry.testkit.ts";
import type * as RpcSession from "../rpc/session.ts";

const stateIn = (
  phase: SupervisorConnectionPhase,
  generation = 1,
): SupervisorConnectionState => ({
  ...AVAILABLE_CONNECTION_STATE,
  desired: true,
  network: "online",
  phase,
  generation,
});

// A session whose probe answers by the given effect on each call (the last repeats).
const fakeSession = (answers: ReadonlyArray<Effect.Effect<void>>) => {
  let calls = 0;
  const session = {
    probe: Effect.suspend(() => {
      const answer = answers[Math.min(calls, answers.length - 1)]!;
      calls += 1;
      return answer;
    }),
  } as unknown as RpcSession.RpcSession;
  return { session, calls: () => calls };
};

const makeSupervisor = Effect.fn("checkNow.test.makeSupervisor")(function* (input: {
  readonly state: SupervisorConnectionState;
  readonly session: RpcSession.RpcSession | undefined;
  readonly onRetry?: (
    refs: {
      readonly state: SubscriptionRef.SubscriptionRef<SupervisorConnectionState>;
      readonly session: SubscriptionRef.SubscriptionRef<Option.Option<RpcSession.RpcSession>>;
    },
  ) => Effect.Effect<void>;
}) {
  const state = yield* SubscriptionRef.make(input.state);
  const session = yield* SubscriptionRef.make(Option.fromNullishOr(input.session));
  const retries = yield* Ref.make(0);
  const retryNow = Ref.update(retries, (count) => count + 1).pipe(
    Effect.andThen(input.onRetry?.({ state, session }) ?? Effect.void),
  );
  return { supervisor: { state, session, retryNow }, state, session, retries };
});

describe("checkSupervisorNow", () => {
  it.effect("a connected session that answers the probe is live without a retry", () =>
    Effect.gen(function* () {
      const healthy = fakeSession([Effect.void]);
      const fake = yield* makeSupervisor({ state: stateIn("connected"), session: healthy.session });

      expect(yield* checkSupervisorNow(fake.supervisor)).toBe("live");
      expect(yield* Ref.get(fake.retries)).toBe(0);
      expect(healthy.calls()).toBe(1);
    }),
  );

  it.effect("a device without network fails at once without a retry", () =>
    Effect.gen(function* () {
      const fake = yield* makeSupervisor({
        state: { ...stateIn("offline"), network: "offline" },
        session: undefined,
      });

      expect(yield* checkSupervisorNow(fake.supervisor)).toBe("failed");
      expect(yield* Ref.get(fake.retries)).toBe(0);
    }),
  );

  it.effect("a slow first probe, then the same session answering after the retry, is live", () =>
    Effect.gen(function* () {
      const slow = fakeSession([Effect.never, Effect.void]);
      const fake = yield* makeSupervisor({ state: stateIn("connected"), session: slow.session });

      const check = yield* checkSupervisorNow(fake.supervisor).pipe(Effect.forkChild);
      yield* TestClock.adjust("5 seconds");

      expect(yield* Fiber.join(check)).toBe("live");
      expect(yield* Ref.get(fake.retries)).toBe(1);
      expect(slow.calls()).toBe(2);
    }),
  );

  it.effect("a session replaced during the check that answers is reconnected", () =>
    Effect.gen(function* () {
      const silent = fakeSession([Effect.never]);
      const replacement = fakeSession([Effect.void]);
      const fake = yield* makeSupervisor({ state: stateIn("connected"), session: silent.session });

      const check = yield* checkSupervisorNow(fake.supervisor).pipe(Effect.forkChild);
      yield* TestClock.adjust("5 seconds");
      expect(yield* Ref.get(fake.retries)).toBe(1);
      yield* TestClock.adjust("1 second");
      // The lease's own recovery replaces the silent session.
      yield* SubscriptionRef.set(fake.session, Option.some(replacement.session));
      yield* SubscriptionRef.set(fake.state, stateIn("connected", 2));

      expect(yield* Fiber.join(check)).toBe("reconnected");
      expect(replacement.calls()).toBe(1);
    }),
  );

  it.effect("a disconnected machine that connects after the retry is reconnected", () =>
    Effect.gen(function* () {
      const fresh = fakeSession([Effect.void]);
      const fake = yield* makeSupervisor({
        state: stateIn("backoff"),
        session: undefined,
        onRetry: ({ state, session }) =>
          SubscriptionRef.set(state, stateIn("connecting", 1)).pipe(
            Effect.andThen(SubscriptionRef.set(session, Option.some(fresh.session))),
            Effect.andThen(SubscriptionRef.set(state, stateIn("connected", 2))),
          ),
      });

      expect(yield* checkSupervisorNow(fake.supervisor)).toBe("reconnected");
    }),
  );

  it.effect("offline after the retry fails", () =>
    Effect.gen(function* () {
      const fake = yield* makeSupervisor({
        state: stateIn("offline"),
        session: undefined,
        onRetry: ({ state }) =>
          SubscriptionRef.set(state, stateIn("connecting")).pipe(
            Effect.andThen(SubscriptionRef.set(state, stateIn("offline"))),
          ),
      });

      expect(yield* checkSupervisorNow(fake.supervisor)).toBe("failed");
      expect(yield* Ref.get(fake.retries)).toBe(1);
    }),
  );

  it.effect("the offline state from before the retry is not yet a failure", () =>
    Effect.gen(function* () {
      const fresh = fakeSession([Effect.void]);
      const fake = yield* makeSupervisor({ state: stateIn("offline"), session: undefined });

      const check = yield* checkSupervisorNow(fake.supervisor).pipe(Effect.forkChild);
      yield* TestClock.adjust("1 second");
      yield* SubscriptionRef.set(fake.session, Option.some(fresh.session));
      yield* SubscriptionRef.set(fake.state, stateIn("connected", 2));

      expect(yield* Fiber.join(check)).toBe("reconnected");
    }),
  );

  it.effect("blocked after the retry fails", () =>
    Effect.gen(function* () {
      const fake = yield* makeSupervisor({
        state: stateIn("blocked"),
        session: undefined,
        onRetry: ({ state }) => SubscriptionRef.set(state, stateIn("blocked", 2)),
      });

      expect(yield* checkSupervisorNow(fake.supervisor)).toBe("failed");
    }),
  );

  it.effect("a check still connecting when the budget ends times out", () =>
    Effect.gen(function* () {
      const fake = yield* makeSupervisor({ state: stateIn("connecting"), session: undefined });

      const check = yield* checkSupervisorNow(fake.supervisor).pipe(Effect.forkChild);
      yield* TestClock.adjust("9 seconds");
      expect(check.pollUnsafe()).toBeUndefined();
      yield* TestClock.adjust("1 second");

      expect(yield* Fiber.join(check)).toBe("timeout");
    }),
  );

  it.effect("a budget that ends in backoff fails", () =>
    Effect.gen(function* () {
      const fake = yield* makeSupervisor({
        state: stateIn("connecting"),
        session: undefined,
        onRetry: ({ state }) => SubscriptionRef.set(state, stateIn("backoff", 2)),
      });

      const check = yield* checkSupervisorNow(fake.supervisor, { budget: "3 seconds" }).pipe(
        Effect.forkChild,
      );
      yield* TestClock.adjust("3 seconds");

      expect(yield* Fiber.join(check)).toBe("failed");
    }),
  );

  it.effect("interrupting the check stops it", () =>
    Effect.gen(function* () {
      const fake = yield* makeSupervisor({ state: stateIn("connecting"), session: undefined });

      const check = yield* checkSupervisorNow(fake.supervisor).pipe(Effect.forkChild);
      yield* TestClock.adjust("1 second");
      yield* Fiber.interrupt(check);
      const exit = yield* Fiber.await(check);

      expect(exit._tag).toBe("Failure");
    }),
  );
});

describe("EnvironmentRegistry.checkNow", () => {
  const penTarget = (index: number) =>
    new Goat2PenConnectionTarget({
      environmentId: EnvironmentId.make(`check-env-${index}`),
      label: `Machine ${index}`,
      connectionId: `pen:check-node-${index}`,
      nodeId: `check-node-${index}`,
      noisePub: "pub",
      relays: ["wss://relay.example"],
      phoneKeyRef: `check-key-${index}`,
    });

  it.effect("checks the machine in demand and skips a sleeping one without dialing it", () =>
    Effect.gen(function* () {
      const targets = [penTarget(1), penTarget(2)];
      const harness = yield* makeHarness(targets, [], [], { maxConcurrentConnections: 2 });

      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* awaitConnectionState(registry, targets[0]!.environmentId, (s) => s.phase === "connected");

        expect(yield* registry.checkNow!(targets[0]!.environmentId)).toBe("live");
        expect(yield* registry.checkNow!(targets[1]!.environmentId)).toBe("skipped");
        expect(yield* registry.checkNow!(EnvironmentId.make("check-env-missing"))).toBe("skipped");
        yield* TestClock.adjust("1 second");
        expect(yield* Ref.get(harness.sessions)).toHaveLength(1);
      }).pipe(Effect.provide(harness.layer), Effect.scoped);
    }),
  );

  it.effect("fails for a registered machine without a running supervisor", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness([penTarget(3)]);

      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        expect(yield* registry.checkNow!(EnvironmentId.make("check-env-missing"))).toBe("failed");
      }).pipe(Effect.provide(harness.layer), Effect.scoped);
    }),
  );
});
