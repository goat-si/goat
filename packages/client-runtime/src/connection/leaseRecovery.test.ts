import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import type * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import { RESUME_PROBE_GRACE_MS } from "./connectedLease.ts";
import { Goat2PenConnectionTarget, type ConnectionAttemptError } from "./model.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import {
  PREPARED_CONNECTION,
  TARGET,
  awaitState,
  makeHarness,
  transient,
} from "./supervisorTestSupport.ts";
import type * as ConnectionWakeups from "./wakeups.ts";

// W4-2: a lease whose device went offline while the app is in the foreground, and a Pen socket that
// stops answering a pending request, both recover without waiting for the wire's silence watchdog.

// discipline-allow: test-fixed-sleep a delay on Effect's virtual TestClock (a fake socket's answer time); no child process or wall-clock deadline
const virtualDelay = (duration: Duration.Input) => Effect.sleep(duration);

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

const connected = Effect.fn("LeaseRecoveryTest.connected")(function* (
  options: Parameters<typeof makeHarness>[0] & { readonly primary?: boolean },
) {
  const harness = yield* makeHarness({
    ...options,
    ...(options?.primary === true ? {} : { prepare: () => Effect.succeed(PEN_PREPARED) }),
  });
  const target = options?.primary === true ? TARGET : PEN_TARGET;
  const supervisor = yield* EnvironmentSupervisor.make(
    { target, profile: Option.none(), enabled: true },
    { initiallyDesired: true },
  ).pipe(Effect.provide(harness.dependencies));
  yield* awaitState(supervisor.state, (state) => state.phase === "connected");
  return { ...harness, supervisor };
});

const openSessions = (h: { sessionCount: Ref.Ref<number>; releaseCount: Ref.Ref<number> }) =>
  Effect.gen(function* () {
    return (yield* Ref.get(h.sessionCount)) - (yield* Ref.get(h.releaseCount));
  });

const phase = (h: { supervisor: EnvironmentSupervisor.EnvironmentSupervisor["Service"] }) =>
  SubscriptionRef.get(h.supervisor.state).pipe(Effect.map((state) => state.phase));

describe("connected lease while the device is offline in the foreground", () => {
  it.effect("a Pen lease whose socket stops answering leaves connected within 3 s and parks without dialing", () =>
    Effect.gen(function* () {
      const h = yield* connected({
        // Session 1 rides the network that went away: its in-band probe never answers.
        probe: (session) => (session === 1 ? Effect.never : Effect.void),
      });
      yield* h.setNetworkStatus("offline");
      yield* TestClock.adjust("2999 millis");
      expect(yield* phase(h)).toBe("connected");
      yield* TestClock.adjust("1 millis");
      // Before W4-2 the lease stayed connected until the 90 s (Pen) or 300 s (rpc) silence timeout.
      expect(yield* phase(h)).toBe("offline");
      expect(yield* openSessions(h)).toBe(0);
      expect(Option.isNone(yield* SubscriptionRef.get(h.supervisor.session))).toBe(true);
      // While the device stays offline nothing is dialed.
      yield* TestClock.adjust("5 minutes");
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
      expect(yield* phase(h)).toBe("offline");
      // The network comes back: one dial, live again.
      yield* h.setNetworkStatus("online");
      yield* awaitState(h.supervisor.state, (state) => state.phase === "connected");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a later focus probe does not cancel the offline check", () =>
    Effect.gen(function* () {
      const h = yield* connected({ probe: (session) => (session === 1 ? Effect.never : Effect.void) });
      yield* h.setNetworkStatus("offline");
      yield* TestClock.adjust("1 second");
      yield* h.wake("application-active-probe");
      yield* TestClock.adjust("2 seconds");
      expect(yield* phase(h)).toBe("offline");
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a socket that still answers keeps the lease when the device reports offline", () =>
    Effect.gen(function* () {
      const h = yield* connected({ probe: () => virtualDelay("200 millis") });
      yield* h.setNetworkStatus("offline");
      yield* TestClock.adjust("1 minute");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("the network returning before the probe gives up keeps a lease the resume race confirms", () =>
    Effect.gen(function* () {
      let dead = true;
      const h = yield* connected({
        probe: (session) => (session === 1 ? Effect.suspend(() => (dead ? Effect.never : Effect.void)) : Effect.void),
        replacement: () => Effect.never,
      });
      yield* h.setNetworkStatus("offline");
      yield* TestClock.adjust("1 second");
      dead = false;
      yield* h.setNetworkStatus("online");
      yield* TestClock.adjust("1 minute");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("duplicate long wakes during one offline check allow only one attempt into a real outage", () =>
    Effect.gen(function* () {
      const h = yield* connected({ probe: () => Effect.never });
      yield* h.setNetworkStatus("offline");
      yield* TestClock.adjust("500 millis");
      yield* h.wake("application-active-long");
      yield* h.wake("application-active-long");
      yield* TestClock.adjust("2500 millis");
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
      yield* TestClock.adjust("3 seconds");
      expect(yield* phase(h)).toBe("offline");
      expect(yield* openSessions(h)).toBe(0);
      yield* TestClock.adjust("1 minute");
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("an answering offline probe consumes a long wake without replacing a healthy socket", () =>
    Effect.gen(function* () {
      const h = yield* connected({ probe: () => virtualDelay("1 second") });
      yield* h.setNetworkStatus("offline");
      yield* TestClock.adjust("500 millis");
      yield* h.wake("application-active-long");
      yield* TestClock.adjust("1 minute");
      expect(yield* phase(h)).toBe("connected");
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a primary target keeps today's behaviour: device offline is unknown for it", () =>
    Effect.gen(function* () {
      const h = yield* connected({ primary: true, probe: () => Effect.never });
      yield* h.setNetworkStatus("offline");
      yield* TestClock.adjust("1 minute");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a resume race still dialing when the device goes offline stops, parks offline and holds nothing", () =>
    Effect.gen(function* () {
      const h = yield* connected({
        probe: (session) => (session === 1 ? Effect.never : Effect.void),
        replacement: () => virtualDelay("2 seconds"),
      });
      yield* h.wake("application-active-long");
      yield* TestClock.adjust(`${RESUME_PROBE_GRACE_MS} millis`);
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      expect(yield* openSessions(h)).toBe(2);
      yield* TestClock.adjust("150 millis");
      yield* h.setNetworkStatus("offline");
      // The opening replacement closes at once; the silent old socket ends at the 3 s offline probe.
      yield* TestClock.adjust("0 millis");
      expect(yield* openSessions(h)).toBe(1);
      yield* TestClock.adjust("3 seconds");
      expect(yield* phase(h)).toBe("offline");
      expect(yield* openSessions(h)).toBe(0);
      yield* TestClock.adjust("5 minutes");
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      expect(yield* phase(h)).toBe("offline");
      yield* h.setNetworkStatus("online");
      yield* awaitState(h.supervisor.state, (state) => state.phase === "connected");
      expect(yield* Ref.get(h.sessionCount)).toBe(3);
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a lease that starts while the device reports offline is checked at once and parks when silent", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness({
        networkStatus: "offline",
        prepare: () => Effect.succeed(PEN_PREPARED),
        probe: (session) => (session === 1 ? Effect.never : Effect.void),
      });
      const supervisor = yield* EnvironmentSupervisor.make(
        { target: PEN_TARGET, profile: Option.none(), enabled: true },
        { initiallyDesired: true },
      ).pipe(Effect.provide(harness.dependencies));
      const h = { ...harness, supervisor };
      yield* TestClock.adjust("1 second");
      expect(yield* phase(h)).toBe("offline");
      expect(yield* Ref.get(h.sessionCount)).toBe(0);
      // A long resume ignores the offline report and dials (an adopted race winner starts the same way).
      yield* h.wake("application-active-long");
      yield* awaitState(supervisor.state, (state) => state.phase === "connected");
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
      // No offline signal reaches this lease, yet its silent socket ends at the 3 s check.
      yield* TestClock.adjust("3 seconds");
      expect(yield* phase(h)).toBe("offline");
      expect(yield* openSessions(h)).toBe(0);
      yield* TestClock.adjust("5 minutes");
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );
});

describe("Pen stale-request suspicion starts the 150 ms speculative race", () => {
  it.effect("a faster replacement takes the silent socket's place with no gap, and the silent socket closes right after", () =>
    Effect.gen(function* () {
      const h = yield* connected({
        awaitingReply: Effect.succeed(true),
        probe: (session) => (session === 1 ? Effect.never : Effect.void),
        replacement: () => virtualDelay("400 millis"),
      });
      // Every publication records the session (by number, none as 0) and how many sessions were already released.
      const published = yield* Ref.make<ReadonlyArray<readonly [session: number, released: number]>>([]);
      yield* SubscriptionRef.changes(h.supervisor.session).pipe(
        Stream.runForEach((session) =>
          Ref.get(h.releaseCount).pipe(
            Effect.flatMap((released) =>
              Ref.update(published, (all) => [
                ...all,
                [Option.isSome(session) ? (h.sessionNumber(session.value) ?? -1) : 0, released] as const,
              ]),
            ),
          ),
        ),
        Effect.forkScoped,
      );
      // Two 3.5 s check ticks without an inbound frame: suspicion at 7 s.
      yield* TestClock.adjust("7 seconds");
      expect(yield* Ref.get(h.replacementCount)).toBe(0);
      yield* TestClock.adjust(`${RESUME_PROBE_GRACE_MS - 1} millis`);
      expect(yield* Ref.get(h.replacementCount)).toBe(0);
      yield* TestClock.adjust("1 millis");
      // The replacement dials at the 150 ms grace beside the old socket.
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      expect(yield* openSessions(h)).toBe(2);
      yield* TestClock.adjust("400 millis");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      // The replacement itself is live: no third dial, the old socket closed, never more than two open.
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
      expect(yield* Ref.get(h.prepareCount)).toBe(1);
      expect(yield* Ref.get(h.releaseCount)).toBe(1);
      expect(yield* Ref.get(h.maxOpenSessions)).toBe(2);
      // Subscribers move from the silent session straight to the replacement, never through none: the replacement is
      // published while the silent socket is still open (so a subscription can still unsubscribe there), and that
      // socket closes right after, at the same instant.
      expect(yield* Ref.get(published)).toEqual([
        [1, 0],
        [2, 0],
      ]);
    }).pipe(Effect.scoped, Effect.provide(TestClock.layer())),
  );

  it.effect("an old socket that answers first keeps the lease and the replacement closes", () =>
    Effect.gen(function* () {
      const h = yield* connected({
        awaitingReply: Effect.succeed(true),
        probe: (session) => (session === 1 ? virtualDelay("300 millis") : Effect.void),
        replacement: () => virtualDelay("1 second"),
      });
      yield* TestClock.adjust("7200 millis");
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      yield* TestClock.adjust("2 seconds");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* openSessions(h)).toBe(1);
      expect(yield* Ref.get(h.releaseCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a silent socket with no replacement ends after the probe budget and reconnects", () =>
    Effect.gen(function* () {
      const h = yield* connected({
        awaitingReply: Effect.succeed(true),
        probe: (session) => (session === 1 ? Effect.never : Effect.void),
        replacement: () => Effect.fail(transient("Socket limit reached.")),
      });
      yield* TestClock.adjust("7 seconds");
      yield* TestClock.adjust("15 seconds");
      yield* awaitState(h.supervisor.state, (state) => state.phase === "connected" && state.generation === 2);
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("an idle Pen socket is never raced", () =>
    Effect.gen(function* () {
      const h = yield* connected({
        awaitingReply: Effect.succeed(false),
        probe: () => Effect.never,
        replacement: () => Effect.void,
      });
      yield* TestClock.adjust("5 minutes");
      expect(yield* Ref.get(h.replacementCount)).toBe(0);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
    }).pipe(Effect.provide(TestClock.layer())),
  );
});

describe("rapid foreground, background and network flaps", () => {
  it.effect("never hold more than two sessions, leak none, park offline and recover online over 400 seeded cycles", () =>
    Effect.gen(function* () {
      let seed = 0x4a2;
      const random = () => {
        seed = (seed + 0x6d2b79f5) | 0;
        let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
        t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
      };
      const pick = <A>(items: ReadonlyArray<A>): A => items[Math.floor(random() * items.length)]!;
      type Plan = (ms: number) => Effect.Effect<void, ConnectionAttemptError>;
      const answer: Plan = (ms) => virtualDelay(`${ms} millis`);
      const fail: Plan = (ms) => virtualDelay(`${ms} millis`).pipe(Effect.andThen(Effect.fail(transient())));
      const never: Plan = () => Effect.never;
      let probePlan: Effect.Effect<void, ConnectionAttemptError> = Effect.void;
      let replacementPlan: Effect.Effect<void, ConnectionAttemptError> = Effect.void;
      let awaiting = false;
      const h = yield* connected({
        probe: () => Effect.suspend(() => probePlan),
        replacement: () => Effect.suspend(() => replacementPlan),
        awaitingReply: Effect.sync(() => awaiting),
      });
      const check = Effect.gen(function* () {
        expect(yield* openSessions(h)).toBeLessThanOrEqual(2);
      });
      const wakes: ReadonlyArray<ConnectionWakeups.ConnectionWakeup> = [
        "suspend",
        "application-active",
        "application-active-probe",
        "application-active-long",
        "network-changed",
      ];
      for (let cycle = 0; cycle < 400; cycle++) {
        const steps = 2 + Math.floor(random() * 8);
        for (let step = 0; step < steps; step++) {
          probePlan = pick([answer, fail, never])(Math.floor(random() * 400));
          replacementPlan = pick([answer, answer, fail, never])(Math.floor(random() * 600));
          awaiting = random() < 0.3;
          const event = random();
          if (event < 0.45) yield* h.wake(pick(wakes));
          else if (event < 0.65) yield* h.setNetworkStatus("offline");
          else if (event < 0.85) yield* h.setNetworkStatus("online");
          else if (event < 0.92) yield* h.closeLatestSession();
          else {
            yield* h.supervisor.disconnect;
            yield* TestClock.adjust("10 millis");
            yield* h.supervisor.connect;
          }
          yield* TestClock.adjust(`${Math.floor(random() * 4_000)} millis`);
          yield* check;
        }
        // Foreground and online with a healthy host: exactly one live session.
        probePlan = Effect.void;
        replacementPlan = Effect.void;
        awaiting = false;
        yield* h.wake("application-active");
        yield* h.setNetworkStatus("online");
        yield* TestClock.adjust("1 minute");
        expect(yield* phase(h), `cycle ${cycle} online`).toBe("connected");
        expect(yield* openSessions(h), `cycle ${cycle} online`).toBe(1);
        // The network goes away in the foreground: the lease ends within 3 s and nothing dials while offline.
        probePlan = Effect.never;
        replacementPlan = Effect.never;
        yield* h.setNetworkStatus("offline");
        yield* TestClock.adjust("3 seconds");
        expect(yield* phase(h), `cycle ${cycle} offline`).toBe("offline");
        expect(yield* openSessions(h), `cycle ${cycle} offline`).toBe(0);
        const dials = yield* Ref.get(h.sessionCount);
        yield* TestClock.adjust("2 minutes");
        expect(yield* Ref.get(h.sessionCount), `cycle ${cycle} parked`).toBe(dials);
      }
      expect(yield* Ref.get(h.maxOpenSessions)).toBe(2);
      expect(yield* Ref.get(h.replacementCount)).toBeGreaterThan(50);
      yield* h.supervisor.disconnect;
      yield* TestClock.adjust("1 second");
      expect(yield* openSessions(h)).toBe(0);
    }).pipe(Effect.provide(TestClock.layer())),
    120_000,
  );
});

