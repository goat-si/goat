import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import {
  PEN_UPGRADE_IDLE_WAIT_MS,
  PEN_UPGRADE_JITTER,
  PEN_UPGRADE_SCHEDULE_MS,
  PEN_UPGRADE_TRIGGER_DELAY_MS,
} from "./connectedLease.ts";
import { Goat2PenConnectionTarget } from "./model.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import { PREPARED_CONNECTION, awaitState, makeHarness, transient } from "./supervisorTestSupport.ts";

// The Pen upgrade probe: a live Pen session on a relay dials one more session that gives the machine's direct
// candidates their head start, and swaps to it only once it authenticated on a direct path.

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

const connectedPen = Effect.fn("PenUpgradeTest.connectedPen")(function* (
  options: Parameters<typeof makeHarness>[0],
) {
  // random 0.5: no jitter on the probe delays (PEN_UPGRADE_JITTER), so the steps land on their nominal times.
  const harness = yield* makeHarness({ random: 0.5, ...options, prepare: () => Effect.succeed(PEN_PREPARED) });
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

const ms = (value: number) => `${value} millis` as const;

describe("Pen upgrade probe", () => {
  it.effect("a relay session upgrades to a direct one once it authenticates, and the relay session closes", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        penPath: (session) => (session === 1 ? "relay" : "direct"),
        replacement: () => Effect.void,
        // discipline-allow: test-fixed-sleep TestClock virtual time stands for the dial's connect time; no real wait
        upgrade: () => Effect.sleep("300 millis"),
      });
      yield* TestClock.adjust(ms(PEN_UPGRADE_SCHEDULE_MS[0] - 1));
      expect(yield* Ref.get(h.upgradeCount)).toBe(0);
      yield* TestClock.adjust("1 millis");
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
      // The relay session stays live while the upgrade dials beside it.
      expect(yield* openSessions(h)).toBe(2);
      expect((yield* SubscriptionRef.get(h.supervisor.state)).generation).toBe(1);
      yield* TestClock.adjust("300 millis");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      // Adopted, not redialed: two sessions in all, the relay one closed.
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
      expect(yield* Ref.get(h.prepareCount)).toBe(1);
      expect(yield* openSessions(h)).toBe(1);
      expect(yield* Ref.get(h.maxOpenSessions)).toBe(2);
      // A direct session never probes again.
      yield* TestClock.adjust("1 hour");
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("an upgrade that lands on a relay again closes, backs off, stops, and a network change restarts it", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        penPath: () => "relay",
        replacement: () => Effect.void,
        // discipline-allow: test-fixed-sleep TestClock virtual time stands for the dial's connect time; no real wait
        upgrade: () => Effect.sleep("100 millis"),
      });
      let elapsed = 0;
      for (const [step, delay] of PEN_UPGRADE_SCHEDULE_MS.entries()) {
        yield* TestClock.adjust(ms(delay - 1));
        expect(yield* Ref.get(h.upgradeCount)).toBe(step);
        yield* TestClock.adjust(ms(101));
        expect(yield* Ref.get(h.upgradeCount)).toBe(step + 1);
        // Not strictly better: the upgrade session closes and the relay session stays.
        expect(yield* openSessions(h)).toBe(1);
        elapsed += delay + 100;
      }
      expect(elapsed).toBeGreaterThan(0);
      yield* TestClock.adjust("2 hours");
      expect(yield* Ref.get(h.upgradeCount)).toBe(PEN_UPGRADE_SCHEDULE_MS.length);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });

      // The relay session answers its resume probe (kept), and the probe runs again soon after the change.
      yield* h.wake("network-changed");
      yield* TestClock.adjust(ms(PEN_UPGRADE_TRIGGER_DELAY_MS + 200));
      expect(yield* Ref.get(h.upgradeCount)).toBe(PEN_UPGRADE_SCHEDULE_MS.length + 1);
      expect(yield* openSessions(h)).toBe(1);
      expect(yield* Ref.get(h.maxOpenSessions)).toBe(2);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a new direct candidate runs the probe soon, and a failed dial keeps the relay session", () =>
    Effect.gen(function* () {
      const candidates = yield* Queue.unbounded<void>();
      let fail = true;
      const h = yield* connectedPen({
        penPath: (session) => (session === 1 ? "relay" : "direct"),
        replacement: () => Effect.void,
        upgrade: () => (fail ? Effect.fail(transient("no direct path answered")) : Effect.void),
        directCandidates: Stream.fromQueue(candidates),
      });
      yield* Queue.offer(candidates, undefined);
      yield* TestClock.adjust("1 millis");
      yield* TestClock.adjust(ms(PEN_UPGRADE_TRIGGER_DELAY_MS));
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* openSessions(h)).toBe(1);
      fail = false;
      yield* Queue.offer(candidates, undefined);
      yield* TestClock.adjust("1 millis");
      yield* TestClock.adjust(ms(PEN_UPGRADE_TRIGGER_DELAY_MS));
      expect(yield* Ref.get(h.upgradeCount)).toBe(2);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a candidate that arrives during an upgrade landing on a relay probes again soon", () =>
    Effect.gen(function* () {
      const candidates = yield* Queue.unbounded<void>();
      const h = yield* connectedPen({
        penPath: () => "relay",
        replacement: () => Effect.void,
        // discipline-allow: test-fixed-sleep TestClock virtual time stands for the dial's connect time; no real wait
        upgrade: () => Effect.sleep("1 second"),
        directCandidates: Stream.fromQueue(candidates),
      });
      yield* TestClock.adjust(ms(PEN_UPGRADE_SCHEDULE_MS[0]));
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
      yield* Queue.offer(candidates, undefined);
      yield* TestClock.adjust("1 second");
      // The dial that started before the candidate landed on a relay: the next probe follows the candidate, not 300 s.
      yield* TestClock.adjust(ms(PEN_UPGRADE_TRIGGER_DELAY_MS + 10));
      expect(yield* Ref.get(h.upgradeCount)).toBe(2);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a resume race stops an upgrade in flight, so the machine never holds more than two sessions", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({
        penPath: () => "relay",
        // Session 1 went silent in the background; the race's replacement answers.
        probe: (session) => (session === 1 ? Effect.never : Effect.void),
        // discipline-allow: test-fixed-sleep TestClock virtual time stands for the dial's connect time; no real wait
        replacement: () => Effect.sleep("400 millis"),
        // discipline-allow: test-fixed-sleep TestClock virtual time: an upgrade dial that is still connecting
        upgrade: () => Effect.sleep("1 hour"),
      });
      yield* TestClock.adjust(ms(PEN_UPGRADE_SCHEDULE_MS[0]));
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
      expect(yield* openSessions(h)).toBe(2);
      yield* h.wake("application-active-long");
      yield* TestClock.adjust("150 millis");
      expect(yield* Ref.get(h.replacementCount)).toBe(1);
      expect(yield* openSessions(h)).toBe(2);
      yield* TestClock.adjust("400 millis");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      expect(yield* openSessions(h)).toBe(1);
      expect(yield* Ref.get(h.maxOpenSessions)).toBe(2);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("probe delays are jittered within PEN_UPGRADE_JITTER", () =>
    Effect.gen(function* () {
      const h = yield* connectedPen({ random: 1 - Number.EPSILON, penPath: () => "relay", replacement: () => Effect.void, upgrade: () => Effect.void });
      const latest = Math.round(PEN_UPGRADE_SCHEDULE_MS[0] * (1 + PEN_UPGRADE_JITTER));
      yield* TestClock.adjust(ms(PEN_UPGRADE_SCHEDULE_MS[0]));
      expect(yield* Ref.get(h.upgradeCount)).toBe(0);
      yield* TestClock.adjust(ms(latest - PEN_UPGRADE_SCHEDULE_MS[0]));
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  // ResumeFreeze-L2: a wake caps the old socket's silence at RESUME_SILENT_CUTOVER_MS on every path. A relay socket
  // used to keep its 15 s budget here, which left a dead resumed socket on screen for 15 s when the replacement failed.
  it.effect("a silent socket on a wake is given up within the cutover on direct and relay paths, not after 15 s", () =>
    Effect.gen(function* () {
      const run = (path: "direct" | "relay") =>
        Effect.gen(function* () {
          const h = yield* connectedPen({
            penPath: () => path,
            probe: (session) => (session === 1 ? Effect.never : Effect.void),
            replacement: () => Effect.fail(transient("Socket limit reached.")),
          });
          yield* h.wake("application-active-probe");
          yield* TestClock.adjust("1 millis");
          yield* TestClock.adjust("3200 millis");
          return (yield* SubscriptionRef.get(h.supervisor.state)).generation;
        });
      expect(yield* run("direct")).toBeGreaterThan(1);
      expect(yield* run("relay")).toBeGreaterThan(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a direct session counts as a LAN route: a silent socket under a pending request is given up after 3 s, not 15 s", () =>
    Effect.gen(function* () {
      const run = (path: "direct" | "relay") =>
        Effect.gen(function* () {
          const h = yield* connectedPen({
            penPath: () => path,
            probe: (session) => (session === 1 ? Effect.never : Effect.void),
            replacement: () => Effect.fail(transient("Socket limit reached.")),
            awaitingReply: Effect.succeed(true),
            inboundFrames: Effect.succeed(0),
          });
          // Two silent checks (3.5 s apart) start the race at 7 s; its old-socket budget is 3 s (LAN) or 15 s (relay).
          yield* TestClock.adjust("12 seconds");
          return (yield* SubscriptionRef.get(h.supervisor.state)).generation;
        });
      expect(yield* run("direct")).toBeGreaterThan(1);
      expect(yield* run("relay")).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  // Adopting the direct session ends the relay one, and a request still waiting for its reply there fails although the
  // host may have run it (a command reads as not sent). The upgrade hands over only while nothing waits.
  const busyRelay = (awaiting: Ref.Ref<boolean>) => {
    // Frames keep arriving, so a pending request is a slow answer and not an unanswered socket.
    let frames = 0;
    return {
      penPath: (session: number) => (session === 1 ? "relay" as const : "direct" as const),
      replacement: () => Effect.void,
      // discipline-allow: test-fixed-sleep TestClock virtual time stands for the dial's connect time; no real wait
      upgrade: () => Effect.sleep("300 millis"),
      awaitingReply: Ref.get(awaiting),
      inboundFrames: Effect.sync(() => ++frames),
    };
  };

  it.effect("an upgrade waits for the relay session's pending replies before it takes over", () =>
    Effect.gen(function* () {
      const awaiting = yield* Ref.make(true);
      const h = yield* connectedPen(busyRelay(awaiting));
      yield* TestClock.adjust(ms(PEN_UPGRADE_SCHEDULE_MS[0] + 300));
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
      yield* TestClock.adjust("1 second");
      // The direct session is ready, but a reply is still due on the relay session: both stay open.
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* openSessions(h)).toBe(2);
      yield* Ref.set(awaiting, false);
      yield* TestClock.adjust("200 millis");
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      expect(yield* openSessions(h)).toBe(1);
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("a relay session that never goes idle backs its upgrade probes off to the longest step", () =>
    Effect.gen(function* () {
      const awaiting = yield* Ref.make(true);
      const h = yield* connectedPen(busyRelay(awaiting));
      for (let minute = 0; minute < 30; minute += 1) yield* TestClock.adjust("1 minute");
      // Before: a dial and 100 idle checks every 24-36 s plus the 10 s wait, at least 38 dials in 30 minutes.
      // Now: busy twice at the first step, then once per longest step.
      expect(yield* Ref.get(h.upgradeCount)).toBeLessThanOrEqual(10);
      expect(yield* Ref.get(h.upgradeCount)).toBeGreaterThanOrEqual(3);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );

  it.effect("an upgrade whose relay session stays busy gives its direct session up and probes again later", () =>
    Effect.gen(function* () {
      const awaiting = yield* Ref.make(true);
      const h = yield* connectedPen(busyRelay(awaiting));
      yield* TestClock.adjust(ms(PEN_UPGRADE_SCHEDULE_MS[0] + 300 + PEN_UPGRADE_IDLE_WAIT_MS + 200));
      expect(yield* Ref.get(h.upgradeCount)).toBe(1);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 1 });
      expect(yield* openSessions(h)).toBe(1);
      // Busy is not "no direct path": the next probe comes at the same step, not the longer back-off.
      yield* Ref.set(awaiting, false);
      yield* TestClock.adjust(ms(PEN_UPGRADE_SCHEDULE_MS[0] + 300));
      expect(yield* Ref.get(h.upgradeCount)).toBe(2);
      expect(yield* SubscriptionRef.get(h.supervisor.state)).toMatchObject({ phase: "connected", generation: 2 });
      expect(yield* openSessions(h)).toBe(1);
    }).pipe(Effect.provide(TestClock.layer())),
  );
});
