import { expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import * as Connectivity from "./connectivity.ts";
import { QUIET_RESUME_MS, makeConnectedLeaseMonitor } from "./connectedLease.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import { Goat2PenConnectionTarget, type ConnectionAttemptError, type NetworkStatus } from "./model.ts";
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

it.effect("enforces the QUIET_RESUME_MS (5 s) hold even after a long resume", () =>
  Effect.gen(function* () {
    expect(QUIET_RESUME_MS).toBe(5_000);
    const h = yield* connected({ openProbeSocket: opened() });
    yield* h.wake("application-active-long");
    yield* TestClock.adjust("1500 millis");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
    yield* TestClock.adjust("3499 millis");
    expect(yield* Ref.get(h.sessionCount)).toBe(1);
    yield* TestClock.adjust("1 millis");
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
      // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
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

it.effect("Pen targets skip parallel probe sockets and 60s better-route loops, and inactive sockets skip probing", () =>
  Effect.gen(function* () {
    const penTarget = new Goat2PenConnectionTarget({
      environmentId: TARGET.environmentId,
      label: "Mac Studio",
      connectionId: "pen:node-1",
      nodeId: "node-1",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      phoneKeyRef: "ref",
    });
    const signals = yield* Queue.unbounded<Parameters<Parameters<typeof makeConnectedLeaseMonitor>[0]["connectedLeaseEnd"]>[0] & { readonly attemptSequence: number }>();
    const resetRetryState = yield* Ref.make(false);
    const probeUnanswered = yield* Ref.make(false);
    const activeRef = yield* Ref.make(true);
    let betterRouteChecks = 0;
    let probeSocketOpens = 0;
    let inBandProbes = 0;

    const monitor = makeConnectedLeaseMonitor({
      target: penTarget,
      loopback: false,
      currentRoutes: Effect.succeed([{ target: penTarget, priority: 0 } as never]),
      currentNetwork: Effect.succeed("online"),
      signals,
      resetRetryState,
      probeUnanswered,
      driver: {} as never,
      connectedLeaseEnd: () => Effect.succeed(undefined),
      requestBetterRouteCheck: () => Effect.sync(() => { betterRouteChecks += 1; }),
      isActiveSocket: Ref.get(activeRef),
    });

    const lease = {
      prepared: {
        environmentId: penTarget.environmentId,
        label: penTarget.label,
        target: penTarget,
        httpBaseUrl: "http://pen.invalid",
        socketUrl: "ws://pen.invalid/ws",
        httpAuthorization: null,
      },
      session: {
        probe: Effect.sync(() => { inBandProbes += 1; }),
        inboundFrames: Effect.succeed(0),
      },
      openProbeSocket: Effect.sync(() => {
        probeSocketOpens += 1;
        return { probe: Effect.void, drainIo: Effect.void };
      }),
    } as never;

    const fiber = yield* Effect.forkChild(monitor(lease));
    yield* TestClock.adjust("180 seconds");
    expect(betterRouteChecks).toBe(0);

    // Active Pen socket probes in-band only, with zero parallel probe sockets.
    yield* Queue.offer(signals, { _tag: "Wakeup", reason: "application-active-probe", attemptSequence: 1 });
    yield* TestClock.adjust("10 seconds");
    expect(inBandProbes).toBe(1);
    expect(probeSocketOpens).toBe(0);

    // Inactive socket skips probing completely (both application-active-probe and application-active-long).
    yield* Ref.set(activeRef, false);
    yield* Queue.offer(signals, { _tag: "Wakeup", reason: "application-active-probe", attemptSequence: 2 });
    yield* Queue.offer(signals, { _tag: "Wakeup", reason: "application-active-long", attemptSequence: 3 });
    yield* TestClock.adjust("10 seconds");
    expect(inBandProbes).toBe(1);
    expect(probeSocketOpens).toBe(0);

    yield* Fiber.interrupt(fiber);
  }),
);

it.effect("undesired supervisor never dials or probes on application-active-probe or application-active-long", () =>
  Effect.gen(function* () {
    const probes = yield* Ref.make(0);
    const harness = yield* makeHarness({
      probe: () => Ref.update(probes, (n) => n + 1),
      openProbeSocket: opened(),
    });
    const supervisor = yield* EnvironmentSupervisor.make(entry, { initiallyDesired: false }).pipe(
      Effect.provide(harness.dependencies),
    );
    yield* TestClock.adjust("500 millis");
    yield* harness.wake("application-active-probe");
    yield* harness.wake("application-active-long");
    yield* TestClock.adjust("20 seconds");
    expect(yield* Ref.get(harness.sessionCount)).toBe(0);
    expect(yield* Ref.get(probes)).toBe(0);
    expect((yield* SubscriptionRef.get(supervisor.state)).phase).toBe("available");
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

      // Replacement finishes after the quiet-resume hold while old socket stays silent.
      yield* TestClock.adjust(`${QUIET_RESUME_MS} millis`);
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
