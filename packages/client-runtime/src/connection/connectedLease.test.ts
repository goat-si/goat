import { expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import * as Connectivity from "./connectivity.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import type { ConnectionAttemptError, NetworkStatus } from "./model.ts";
import { TARGET, awaitState, makeHarness, transient } from "./supervisorTestSupport.ts";

const entry = { target: TARGET, profile: Option.none(), enabled: true };
const opened = (probe: Effect.Effect<void, ConnectionAttemptError> = Effect.void) =>
  Effect.succeed({ probe, drainIo: Effect.void });
const connected = Effect.fn("TestConnectedLease.connected")(function* (
  options?: Parameters<typeof makeHarness>[0],
) {
  const harness = yield* makeHarness(options);
  const supervisor = yield* EnvironmentSupervisor.make(entry, { initiallyDesired: true }).pipe(
    Effect.provide(harness.dependencies),
  );
  yield* awaitState(supervisor.state, (state) => state.phase === "connected");
  return { ...harness, supervisor };
});

it.effect("focus probe timeout keeps lease", () =>
  Effect.gen(function* () {
    const h = yield* connected({ probe: () => Effect.never });
    yield* h.wake("application-active-probe");
    yield* TestClock.adjust("20 seconds");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
    expect((yield* SubscriptionRef.get(h.supervisor.state)).phase).toBe("connected");
  }),
);

it.effect("focus probe RPC failure keeps lease", () =>
  Effect.gen(function* () {
    const h = yield* connected({ probe: () => Effect.fail(transient()) });
    yield* h.wake("application-active-probe");
    yield* TestClock.adjust("1 second");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
    expect((yield* SubscriptionRef.get(h.supervisor.state)).phase).toBe("connected");
  }),
);

it.effect(
  "network change + identity ok + fresh socket answers + old silent -> one replacement",
  () =>
    Effect.gen(function* () {
      const h = yield* connected({ openProbeSocket: opened() });
      yield* h.wake("network-changed");
      yield* TestClock.adjust("4999 millis");
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
      yield* TestClock.adjust("1 millis");
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
      expect(yield* Ref.get(h.releaseCount)).toBe(1);
    }),
);

it.effect("network change + old socket frame arrives -> kept", () =>
  Effect.gen(function* () {
    const frames = yield* Ref.make(0);
    const started = yield* Deferred.make<void>();
    const h = yield* connected({
      inboundFrames: Ref.get(frames),
      openProbeSocket: Deferred.succeed(started, undefined).pipe(Effect.andThen(opened())),
    });
    yield* h.wake("network-changed");
    yield* TestClock.adjust("2 seconds");
    expect(yield* Deferred.isDone(started)).toBe(true);
    yield* Ref.update(frames, (n) => n + 1);
    yield* TestClock.adjust("8 seconds");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
  }),
);

it.effect("offline signal -> no replacement", () =>
  Effect.gen(function* () {
    const h = yield* connected({ openProbeSocket: opened(), probe: () => Effect.never });
    yield* h.setNetworkStatus("offline");
    yield* h.wake("application-active-long");
    yield* TestClock.adjust("10 seconds");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
  }),
);

it.effect("a responsive replacement shortens the quiet window after a long resume", () =>
  Effect.gen(function* () {
    const h = yield* connected({ openProbeSocket: opened() });
    yield* h.wake("application-active-long");
    yield* TestClock.adjust("1500 millis");
    expect(yield* Ref.get(h.sessionCount)).toBe(2);
  }),
);

it.effect("retries the first lost live session promptly", () =>
  Effect.gen(function* () {
    const h = yield* connected();
    yield* h.closeLatestSession();
    yield* TestClock.adjust("250 millis");
    expect(yield* Ref.get(h.sessionCount)).toBe(2);
  }),
);

it.effect("offline arrives during a running check -> kept", () =>
  Effect.gen(function* () {
    const started = yield* Deferred.make<void>();
    const answer = yield* Deferred.make<void>();
    const h = yield* connected({
      openProbeSocket: opened(
        Deferred.succeed(started, undefined).pipe(Effect.andThen(Deferred.await(answer))),
      ),
    });
    yield* h.wake("network-changed");
    yield* TestClock.adjust(0);
    expect(yield* Deferred.isDone(started)).toBe(true);
    yield* h.setNetworkStatus("offline");
    yield* Deferred.succeed(answer, undefined);
    yield* TestClock.adjust("10 seconds");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
  }),
);

it.effect("long resume, rtt 3 s, first old frame at 7 s -> one replacement", () =>
  Effect.gen(function* () {
    const frames = yield* Ref.make(0);
    const h = yield* connected({
      inboundFrames: Ref.get(frames),
      openProbeSocket: opened(Effect.sleep("3 seconds")),
    });
    yield* h.wake("application-active-long");
    yield* TestClock.adjust("6 seconds");
    expect(yield* Ref.get(h.sessionCount)).toBe(2);
    yield* TestClock.adjust("1 second");
    yield* Ref.update(frames, (n) => n + 1);
    expect(yield* Ref.get(h.releaseCount)).toBe(1);
  }),
);

it.effect("probe socket open fails -> kept", () =>
  Effect.gen(function* () {
    const started = yield* Deferred.make<void>();
    const h = yield* connected({
      openProbeSocket: Deferred.succeed(started, undefined).pipe(
        Effect.andThen(Effect.fail(transient())),
      ),
    });
    yield* h.wake("network-changed");
    yield* TestClock.adjust("10 seconds");
    expect(yield* Deferred.isDone(started)).toBe(true);
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
  }),
);

it.effect("newer event restarts window", () =>
  Effect.gen(function* () {
    const h = yield* connected({ openProbeSocket: opened() });
    yield* h.wake("network-changed");
    yield* TestClock.adjust("4 seconds");
    yield* h.wake("network-changed");
    yield* TestClock.adjust("4 seconds");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
    yield* TestClock.adjust("1 second");
    expect(yield* Ref.get(h.sessionCount)).toBe(2);
  }),
);

it.effect("fresh probe RPC failure keeps the old socket", () =>
  Effect.gen(function* () {
    const started = yield* Deferred.make<void>();
    const h = yield* connected({
      openProbeSocket: opened(
        Deferred.succeed(started, undefined).pipe(Effect.andThen(Effect.fail(transient()))),
      ),
    });
    yield* h.wake("network-changed");
    yield* TestClock.adjust("10 seconds");
    expect(yield* Deferred.isDone(started)).toBe(true);
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
  }),
);

it.effect("a held network status lookup cannot stall disconnect or offline handling", () =>
  Effect.gen(function* () {
    const harness = yield* makeHarness({ openProbeSocket: opened() });
    const network = yield* SubscriptionRef.make<NetworkStatus>("online");
    const held = yield* Deferred.make<NetworkStatus>();
    let lookups = 0;
    const supervisor = yield* EnvironmentSupervisor.make(entry, { initiallyDesired: true }).pipe(
      Effect.provideService(Connectivity.Connectivity, {
        // Mobile asks the OS for network state; a lookup after startup never answers here.
        status: Effect.suspend(() =>
          lookups++ === 0 ? Effect.succeed("online" as const) : Deferred.await(held),
        ),
        changes: SubscriptionRef.changes(network).pipe(Stream.drop(1)),
      }),
      Effect.provide(harness.dependencies),
    );
    yield* awaitState(supervisor.state, (state) => state.phase === "connected");
    yield* harness.wake("network-changed");
    yield* SubscriptionRef.set(network, "offline");
    yield* TestClock.adjust("10 seconds");
    expect(yield* Ref.get(harness.sessionCount)).toBe(1);
    yield* supervisor.disconnect;
    yield* TestClock.adjust("1 second");
    expect(yield* Ref.get(harness.releaseCount)).toBe(1);
    expect(yield* SubscriptionRef.get(supervisor.state)).toMatchObject({
      desired: false,
      network: "unknown",
    });
    expect(lookups).toBe(1);
  }),
);

it.effect(
  "interrupts an in-flight replacement check immediately when the live probe answers over the wire",
  () =>
    Effect.gen(function* () {
      const frames = yield* Ref.make(0);
      const replacementStarted = yield* Deferred.make<void>();
      const replacementInterrupted = yield* Deferred.make<void>();
      const releaseLiveProbe = yield* Deferred.make<void>();
      const h = yield* connected({
        inboundFrames: Ref.get(frames),
        probe: () =>
          Deferred.await(releaseLiveProbe).pipe(Effect.andThen(Ref.update(frames, (n) => n + 1))),
        openProbeSocket: Deferred.succeed(replacementStarted, undefined).pipe(
          Effect.andThen(Effect.never),
          Effect.onInterrupt(() => Deferred.succeed(replacementInterrupted, undefined)),
        ),
      });
      yield* h.wake("application-active-long");
      yield* Deferred.await(replacementStarted);
      yield* Deferred.succeed(releaseLiveProbe, undefined);
      yield* Deferred.await(replacementInterrupted);
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }),
);

it.effect(
  "aborts the replacement probe socket without sleeping when an inbound frame arrives during checkReplacement",
  () =>
    Effect.gen(function* () {
      const frames = yield* Ref.make(0);
      const probeStarted = yield* Deferred.make<void>();
      const releaseProbe = yield* Deferred.make<void>();
      const socketClosed = yield* Deferred.make<void>();
      const h = yield* connected({
        inboundFrames: Ref.get(frames),
        probe: () => Effect.never,
        openProbeSocket: Effect.acquireRelease(
          Effect.succeed({
            probe: Deferred.succeed(probeStarted, undefined).pipe(
              Effect.andThen(Deferred.await(releaseProbe)),
            ),
            drainIo: Effect.void,
          }),
          () => Deferred.succeed(socketClosed, undefined).pipe(Effect.asVoid),
        ),
      });
      yield* h.wake("network-changed");
      yield* Deferred.await(probeStarted);
      yield* Ref.update(frames, (n) => n + 1);
      yield* Deferred.succeed(releaseProbe, undefined);
      // Closes immediately without waiting for the 5-second quiet window.
      yield* Deferred.await(socketClosed);
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }),
);

it.effect(
  "triggers probe and replaces a silent socket when a request goes unanswered, while leaving idle sockets unprobed",
  () =>
    Effect.gen(function* () {
      const awaiting = yield* Ref.make(false);
      const probes = yield* Ref.make(0);
      const probeSocketOpens = yield* Ref.make(0);
      const h = yield* connected({
        awaitingReply: Ref.get(awaiting),
        probe: () => Ref.update(probes, (n) => n + 1).pipe(Effect.andThen(Effect.never)),
        openProbeSocket: Ref.update(probeSocketOpens, (n) => n + 1).pipe(Effect.andThen(opened())),
      });

      // Idle socket (awaitingReply === false) must never be probed or replaced.
      yield* TestClock.adjust("20 seconds");
      expect(yield* Ref.get(probes)).toBe(0);
      expect(yield* Ref.get(probeSocketOpens)).toBe(0);
      expect(yield* Ref.get(h.sessionCount)).toBe(1);

      // Once a request is awaiting a reply with zero inbound frames across two 3500ms ticks,
      // RequestUnanswered fires, probing and replacing the silent socket.
      yield* Ref.set(awaiting, true);
      yield* TestClock.adjust("3500 millis");
      expect(yield* Ref.get(probes)).toBe(0);
      yield* TestClock.adjust("3500 millis");
      expect(yield* Ref.get(probes)).toBe(1);
      expect(yield* Ref.get(probeSocketOpens)).toBe(1);

      // Replacement finishes after the 1500ms quiet window while old socket stays silent.
      yield* TestClock.adjust("1500 millis");
      expect(yield* Ref.get(h.sessionCount)).toBe(2);
      expect(yield* Ref.get(h.releaseCount)).toBe(1);
    }),
);

it.effect(
  "keeps the socket when inbound frames arrive between unanswered-request check ticks",
  () =>
    Effect.gen(function* () {
      const frames = yield* Ref.make(0);
      const probes = yield* Ref.make(0);
      const h = yield* connected({
        awaitingReply: Effect.succeed(true),
        inboundFrames: Ref.get(frames),
        probe: () => Ref.update(probes, (n) => n + 1),
        openProbeSocket: opened(),
      });

      yield* TestClock.adjust("3500 millis");
      expect(yield* Ref.get(probes)).toBe(0);
      yield* Ref.update(frames, (n) => n + 1);
      yield* TestClock.adjust("3500 millis");
      expect(yield* Ref.get(probes)).toBe(0);
      expect(yield* Ref.get(h.sessionCount)).toBe(1);
    }),
);

it.effect(
  "scales the unanswered-request watchdog to a longer mobile pingInterval so slow RPCs do not trigger false probes",
  () =>
    Effect.gen(function* () {
      const probes = yield* Ref.make(0);
      const probeSocketOpens = yield* Ref.make(0);
      yield* connected({
        awaitingReply: Effect.succeed(true),
        pingInterval: "10 seconds",
        probe: () => Ref.update(probes, (n) => n + 1).pipe(Effect.andThen(Effect.never)),
        openProbeSocket: Ref.update(probeSocketOpens, (n) => n + 1).pipe(Effect.andThen(opened())),
      });

      // With a 10s pingInterval, 7s (two 3.5s desktop ticks) must NOT trigger a premature probe.
      yield* TestClock.adjust("7 seconds");
      expect(yield* Ref.get(probes)).toBe(0);
      expect(yield* Ref.get(probeSocketOpens)).toBe(0);

      // After two scaled 7s ticks (14s > 10s ping cadence) with zero frames, the silent socket is probed.
      yield* TestClock.adjust("7 seconds");
      expect(yield* Ref.get(probes)).toBe(1);
      expect(yield* Ref.get(probeSocketOpens)).toBe(1);
    }),
);
