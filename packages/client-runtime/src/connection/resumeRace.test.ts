import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import { RESUME_PROBE_GRACE_MS, RESUME_SILENT_CUTOVER_MS } from "./connectedLease.ts";
import { Goat2PenConnectionTarget, type ConnectionAttemptError } from "./model.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import { PREPARED_CONNECTION, awaitState, makeHarness, transient } from "./supervisorTestSupport.ts";
import type * as ConnectionWakeups from "./wakeups.ts";

const PEN_TARGET = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("environment-1"),
  label: "Studio",
  connectionId: "pen:node-1",
  nodeId: "node-1",
  noisePub: "pub",
  relays: ["wss://relay.example"],
  phoneKeyRef: "ref",
});
const PEN_PREPARED = { ...PREPARED_CONNECTION, target: PEN_TARGET };
const penEntry = { target: PEN_TARGET, profile: Option.none(), enabled: true };

const connectedPen = Effect.fn("ResumeRaceTest.connectedPen")(function* (
  options: Parameters<typeof makeHarness>[0],
) {
  const harness = yield* makeHarness({
    ...options,
    prepare: () => Effect.succeed(PEN_PREPARED),
  });
  const supervisor = yield* EnvironmentSupervisor.make(penEntry, { initiallyDesired: true }).pipe(
    Effect.provide(harness.dependencies),
  );
  yield* awaitState(supervisor.state, (state) => state.phase === "connected");
  return { ...harness, supervisor };
});

const openSessions = (h: { sessionCount: Ref.Ref<number>; releaseCount: Ref.Ref<number> }) =>
  Effect.gen(function* () {
    return (yield* Ref.get(h.sessionCount)) - (yield* Ref.get(h.releaseCount));
  });

describe("Pen resume race", () => {
  it.effect(
    "a dead socket on resume is replaced and live within the probe grace plus the replacement connect time",
    () =>
      Effect.gen(function* () {
        const h = yield* connectedPen({
          // Session 1 is the socket the OS killed in background: its probe never answers.
          probe: (session) => (session === 1 ? Effect.never : Effect.void),
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          replacement: () => Effect.sleep("400 millis"),
        });
        yield* h.wake("application-active-long");
        yield* TestClock.adjust("149 millis");
        expect(yield* Ref.get(h.replacementCount)).toBe(0);
        yield* TestClock.adjust("1 millis");
        // The replacement opens at 150 ms while the old socket stays open.
        expect(yield* Ref.get(h.replacementCount)).toBe(1);
        expect(yield* Ref.get(h.releaseCount)).toBe(0);
        yield* TestClock.adjust("399 millis");
        expect((yield* SubscriptionRef.get(h.supervisor.state)).generation).toBe(1);
        yield* TestClock.adjust("1 millis");
        const live = yield* SubscriptionRef.get(h.supervisor.state);
        expect(live).toMatchObject({ phase: "connected", generation: 2 });
        // The replacement session itself is live: no third dial, and the dead one closed.
        expect(yield* Ref.get(h.sessionCount)).toBe(2);
        expect(yield* Ref.get(h.prepareCount)).toBe(1);
        expect(yield* Ref.get(h.releaseCount)).toBe(1);
        expect(yield* openSessions(h)).toBe(1);
        expect(yield* Ref.get(h.maxOpenSessions)).toBe(2);
        expect(RESUME_PROBE_GRACE_MS).toBe(150);
      }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a healthy socket answering in 100 ms is kept and no replacement opens", () =>
    Effect.gen(function* () {
      const probes = yield* Queue.unbounded<void>();
      const h = yield* connectedPen({
        probe: (session) =>
          session === 1
            // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
            ? Queue.offer(probes, undefined).pipe(Effect.andThen(Effect.sleep("100 millis")))
            : Effect.void,
        replacement: () => Effect.void,
      });
      for (const reason of ["application-active-long", "application-active-probe", "network-changed"] as const) {
        yield* h.wake(reason);
        yield* Queue.take(probes);
        yield* TestClock.adjust("100 millis");
        yield* TestClock.adjust("10 seconds");
        expect(yield* Ref.get(h.replacementCount), reason).toBe(0);
      }
      expect(yield* Ref.get(h.replacementCount)).toBe(0);
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({
        phase: "connected",
        generation: 1,
      });
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("an old socket that answers before the replacement wins and the replacement closes", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        probe: (session) => (session === 1 ? Effect.sleep("300 millis") : Effect.void),
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        replacement: () => Effect.sleep("1 second"),
      });
      yield* h.wake("application-active-long");
      yield* TestClock.adjust("200 millis");
      expect(yield* openSessions(h)).toBe(2);
      yield* TestClock.adjust("2 seconds");
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({
        phase: "connected",
        generation: 1,
      });
      expect(yield* Ref.get(h.releaseCount)).toBe(1);
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a refused replacement falls back to the old probe and keeps a socket that answers late", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        probe: (session) => (session === 1 ? Effect.sleep("1 second") : Effect.void),
        replacement: () => Effect.fail(transient("Socket limit reached.")),
      });
      yield* h.wake("network-changed");
      yield* TestClock.adjust("2 seconds");
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({
        phase: "connected",
        generation: 1,
      });
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  // ResumeFreeze-L2: iOS kills sockets in suspension without a close event. When the replacement dial fails right
  // after the wake (radio still attaching, socket limit), the race used to wait out the old socket's whole probe
  // budget (15 s on a relay path) before the lease ended and the supervisor redialed: a 15 s dead screen.
  it.effect.each(["application-active-probe", "application-active-long", "network-changed"] as const)(
    "a dead socket whose replacement fails on %s redials within the silent cutover, not the 15 s relay budget",
    (reason) =>
      Effect.gen(function* () {
        const h = yield* connectedPen({
          probe: (session) => (session === 1 ? Effect.never : Effect.void),
          replacement: () => Effect.fail(transient("network is not ready yet")),
        });
        yield* h.wake(reason);
        yield* TestClock.adjust(`${RESUME_SILENT_CUTOVER_MS - 1} millis`);
        expect(yield* Ref.get(h.replacementCount)).toBe(1);
        expect((yield* SubscriptionRef.get(h.supervisor.state)).generation).toBe(1);
        yield* TestClock.adjust("1 millis");
        // The lease ended: the supervisor dials a fresh session at once (the wake reset its retry ladder).
        yield* TestClock.adjust("1 second");
        expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
        expect(yield* openSessions(h)).toBe(1);
        expect(RESUME_SILENT_CUTOVER_MS).toBeLessThanOrEqual(2_000);
      }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a live but slow socket still wins a wake race while the replacement is still dialing", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        // discipline-allow: test-fixed-sleep a delay on Effect's virtual TestClock (a slow socket's answer time)
        probe: (session) => (session === 1 ? Effect.sleep("2500 millis") : Effect.void),
        // discipline-allow: test-fixed-sleep a delay on Effect's virtual TestClock (the replacement's connect time)
        replacement: () => Effect.sleep("5 seconds"),
      });
      yield* h.wake("application-active-probe");
      yield* TestClock.adjust("10 seconds");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  // ResumeFreeze-L2 review: a roam while the phone slept. The foreground return starts the race and its replacement
  // dials the path that went away (it hangs); the network change a moment later used to be dropped, so the lease sat on
  // the dead socket until that dial's 15 s open timeout.
  it.effect("a network change during a wake race restarts the race on the new path instead of waiting 15 s", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        probe: (session) => (session === 1 ? Effect.never : Effect.void),
        // discipline-allow: test-fixed-sleep a delay on Effect's virtual TestClock (the replacement's connect time)
        replacement: (n) => (n === 1 ? Effect.never : Effect.sleep("300 millis")),
      });
      yield* h.wake("application-active-long");
      yield* TestClock.adjust("1 second");
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      yield* h.wake("network-changed");
      yield* TestClock.adjust("1 second");
      expect(yield* Ref.get(h.replacementCount)).toBe(2);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      expect(yield* openSessions(h)).toBe(1);
      expect(yield* Ref.get(h.maxOpenSessions)).toBeLessThanOrEqual(2);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a pending unanswered request keeps the route's full probe budget (no wake cutover)", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        // discipline-allow: test-fixed-sleep a delay on Effect's virtual TestClock (a fake socket's answer time)
        probe: (session) => (session === 1 ? Effect.sleep("5 seconds") : Effect.void),
        replacement: () => Effect.fail(transient("Socket limit reached.")),
        awaitingReply: Effect.succeed(true),
        inboundFrames: Effect.succeed(0),
      });
      yield* TestClock.adjust("20 seconds");
      // The unanswered request did start a race (its replacement was refused), and the socket kept its full budget.
      expect(yield* Ref.get(h.replacementCount)).toBeGreaterThanOrEqual(1);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("never holds more than two sessions and leaks none over 1,000 seeded resume races", () =>
    Effect.gen(function* () {
      let seed = 0x5eed;
      const random = () => {
        seed = (seed + 0x6d2b79f5) | 0;
        let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
        t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
      };
      const pick = <A>(items: ReadonlyArray<A>): A => items[Math.floor(random() * items.length)]!;
      type Plan = (ms: number) => Effect.Effect<void, ConnectionAttemptError>;
      // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
      const answer: Plan = (ms) => Effect.sleep(`${ms} millis`);
      // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
      const fail: Plan = (ms) => Effect.sleep(`${ms} millis`).pipe(Effect.andThen(Effect.fail(transient())));
      const never: Plan = () => Effect.never;
      let probePlan: Effect.Effect<void, ConnectionAttemptError> = Effect.void;
      let replacementPlan: Effect.Effect<void, ConnectionAttemptError> = Effect.void;
      const h = yield* connectedPen({
        probe: () => Effect.suspend(() => probePlan),
        replacement: () => Effect.suspend(() => replacementPlan),
      });
      const check = Effect.gen(function* () {
        expect(yield* openSessions(h)).toBeLessThanOrEqual(2);
      });
      const reasons: ReadonlyArray<ConnectionWakeups.ConnectionWakeup> = [
        "application-active-long",
        "application-active-probe",
        "network-changed",
      ];
      for (let cycle = 0; cycle < 1_000; cycle++) {
        probePlan = pick([answer, fail, never])(Math.floor(random() * 400));
        replacementPlan = pick([answer, answer, fail, never])(Math.floor(random() * 600));
        yield* h.wake(pick(reasons));
        const steps = 1 + Math.floor(random() * 6);
        for (let step = 0; step < steps; step++) {
          yield* TestClock.adjust(`${Math.floor(random() * 300)} millis`);
          yield* check;
          const interference = random();
          if (interference < 0.05) yield* h.closeLatestSession();
          else if (interference < 0.08) yield* h.wake(pick(reasons));
          else if (interference < 0.1) {
            yield* h.setNetworkStatus("offline");
            yield* TestClock.adjust("50 millis");
            yield* h.setNetworkStatus("online");
          } else if (interference < 0.12) {
            yield* h.supervisor.disconnect;
            yield* TestClock.adjust("10 millis");
            yield* check;
            yield* h.supervisor.connect;
          }
          yield* check;
        }
        // Let every race, probe timeout and retry settle, then require exactly one live session.
        probePlan = Effect.void;
        replacementPlan = Effect.void;
        yield* TestClock.adjust("20 seconds");
        yield* check;
        yield* TestClock.adjust("40 seconds");
        const state = yield* SubscriptionRef.get(h.supervisor.state);
        expect(state.phase, `cycle ${cycle}`).toBe("connected");
        expect(yield* openSessions(h), `cycle ${cycle}`).toBe(1);
      }
      expect(yield* Ref.get(h.maxOpenSessions)).toBe(2);
      expect(yield* Ref.get(h.replacementCount)).toBeGreaterThan(300);
      yield* h.supervisor.disconnect;
      yield* TestClock.adjust("1 second");
      expect(yield* openSessions(h)).toBe(0);
    }).pipe(Effect.provide(TestClock.layer())),
    120_000,
  );
});
