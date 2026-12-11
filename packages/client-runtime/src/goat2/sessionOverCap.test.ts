import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Random from "effect/Random";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { vi } from "vite-plus/test";
import { Connectivity } from "../connection/connectivity.ts";
import { ConnectionDriver } from "../connection/driver.ts";
import {
  Goat2PenConnectionTarget,
  type PreparedConnection,
  type SupervisorConnectionState,
} from "../connection/model.ts";
import { make as makeEnvironmentSupervisor } from "../connection/supervisor.ts";
import { ConnectionWakeups, type ConnectionWakeup } from "../connection/wakeups.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

/** Deterministic Random matching supervisorTestSupport so Full Jitter never samples 0ms in tests. */
const DETERMINISTIC_RANDOM = {
  nextDoubleUnsafe: () => 0.5,
  nextIntUnsafe: () => 0,
};

const awaitState = (
  state: SubscriptionRef.SubscriptionRef<SupervisorConnectionState>,
  predicate: (value: SupervisorConnectionState) => boolean,
) =>
  SubscriptionRef.changes(state).pipe(
    Stream.filter(predicate),
    Stream.runHead,
    Effect.map(Option.getOrThrow),
  );

const awaitCount = (
  count: SubscriptionRef.SubscriptionRef<number>,
  target: number,
) =>
  SubscriptionRef.changes(count).pipe(
    Stream.filter((value) => value >= target),
    Stream.runHead,
    Effect.map(Option.getOrThrow),
  );

const makePrepared = (): PreparedConnection => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: ["wss://relay.example"],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
};

it("propagates retryAfterMillis >= 60_000 on 4430 / ERR_PEN_OVER_CAP close and dial failure (CORE-P9-OVERCAP-BACKOFF-KT)", async () => {
  const prepared = makePrepared();

  // 1. Live socket closes with relay OverCap code 4430 (even without getReconnectDelayMs on socket).
  const closeHost = makeHostDouble();
  const closeError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, closeHost.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        closeHost.drop(4430, "ERR_PEN_OVER_CAP");
        return yield* Effect.flip(session.closed);
      }),
    ),
  );
  expect(closeError).toMatchObject({
    _tag: "ConnectionTransientError",
    reason: "transport",
    retryAfterMillis: 60_000,
  });

  // 2. Socket with getReconnectDelayMs() and ERR_PEN_OVER_CAP dial failure carries retryAfterMillis.
  const dialHost = makeHostDouble({ hello: undefined });
  const penLikeSocket = Object.assign(dialHost.socket, {
    failure: Object.assign(new Error("ERR_PEN_OVER_CAP: relay metered allowance reached (4430)"), {
      code: "ERR_PEN_OVER_CAP",
    }),
    getReconnectDelayMs: () => 64_500,
  });
  const dialError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, penLikeSocket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        dialHost.drop(1006, "");
        return yield* Effect.flip(session.ready);
      }),
    ),
  );
  expect(dialError).toMatchObject({
    _tag: "ConnectionTransientError",
    reason: "transport",
    retryAfterMillis: 64_500,
  });
});

it.effect("wires 4430 OverCap backoff floor into the live EnvironmentSupervisor reconnect loop", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const prepared = makePrepared();
      let attempts = 0;
      const driver = ConnectionDriver.of({
        connect: () =>
          Effect.gen(function* () {
            attempts += 1;
            const host = makeHostDouble();
            const session = yield* makeGoat2RpcSession(prepared, host.socket, {
              recordIdentity: false,
              subscribeProvidersOnConnect: false,
            });
            yield* session.ready;
            // Immediately close with OverCap 4430 on the first live session.
            if (attempts === 1) {
              host.drop(4430, "ERR_PEN_OVER_CAP");
            }
            return {
              prepared,
              session,
              refusedRouteIds: [],
              openProbeSocket: Effect.succeed({ probe: Effect.void, drainIo: Effect.void }),
            };
          }),
        checkRoute: () => Effect.succeed("unchecked"),
        checkHost: () => Effect.succeed("unchecked"),
        preflight: () => Effect.succeed("ready"),
      });

      const supervisor = yield* makeEnvironmentSupervisor(
        { target: prepared.target, profile: Option.none(), enabled: true },
        { useFullJitterReconnectBackoff: true },
      ).pipe(
        Effect.provideService(Random.Random, DETERMINISTIC_RANDOM),
        Effect.provideService(ConnectionDriver, driver),
        Effect.provideService(Connectivity, {
          status: Effect.succeed("online" as const),
          changes: Stream.empty,
        }),
        Effect.provideService(ConnectionWakeups, { changes: Stream.empty }),
      );

      yield* supervisor.connect;
      const backoffState = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "backoff",
      );
      expect(backoffState.phase).toBe("backoff");
      expect(backoffState.retryAt).not.toBeNull();
      expect(backoffState.retryAt ?? 0).toBeGreaterThanOrEqual(60_000);
      expect(attempts).toBe(1);

      // Advancing 59s must NOT reconnect yet.
      yield* TestClock.adjust("59 seconds");
      expect(attempts).toBe(1);

      // Advancing past 60s reconnects cleanly.
      yield* TestClock.adjust("2 seconds");
      const reconnected = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "connected" && state.generation >= 2,
      );
      expect(reconnected.phase).toBe("connected");
      expect(attempts).toBe(2);
    }),
  ),
);

it("does not attach retryAfterMillis or inspect socket backoff on non-OverCap close, dial failure, or probe failure", async () => {
  const prepared = makePrepared();

  // 1. Non-OverCap closes (1006, 1001, 1000) never attach retryAfterMillis or call socket backoff getters.
  for (const [code, reason] of [
    [1006, ""],
    [1001, "going away"],
    [1000, "normal"],
  ] as const) {
    const host = makeHostDouble();
    const peekReconnectDelayMs = vi.fn(() => 25_000);
    const getReconnectDelayMs = vi.fn(() => 25_000);
    const penLikeSocket = Object.assign(host.socket, {
      isOverCap: false,
      peekReconnectDelayMs,
      getReconnectDelayMs,
    });
    const error = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(prepared, penLikeSocket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          host.drop(code, reason);
          return yield* Effect.flip(session.closed);
        }),
      ),
    );
    expect(error).toMatchObject({
      _tag: "ConnectionTransientError",
      reason: "transport",
    });
    expect(error._tag === "ConnectionTransientError" ? error.retryAfterMillis : "wrong").toBeUndefined();
    expect(peekReconnectDelayMs).not.toHaveBeenCalled();
    expect(getReconnectDelayMs).not.toHaveBeenCalled();
  }

  // 2. Non-OverCap dial failure never attaches retryAfterMillis or calls socket backoff getters.
  const dialHost = makeHostDouble({ hello: undefined });
  const dialPeek = vi.fn(() => 25_000);
  const dialGet = vi.fn(() => 25_000);
  const dialSocket = Object.assign(dialHost.socket, {
    isOverCap: false,
    failure: Object.assign(new Error("ERR_PEN_UNREACHABLE: dial failed"), {
      code: "ERR_PEN_UNREACHABLE",
    }),
    peekReconnectDelayMs: dialPeek,
    getReconnectDelayMs: dialGet,
  });
  const dialError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, dialSocket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        dialHost.drop(1006, "");
        return yield* Effect.flip(session.ready);
      }),
    ),
  );
  expect(dialError).toMatchObject({
    _tag: "ConnectionTransientError",
    reason: "transport",
  });
  expect(dialError._tag === "ConnectionTransientError" ? dialError.retryAfterMillis : "wrong").toBeUndefined();
  expect(dialPeek).not.toHaveBeenCalled();
  expect(dialGet).not.toHaveBeenCalled();

  // 3. Probe after a non-OverCap close carries no retryAfterMillis; probe after 4430 OverCap carries >= 60_000.
  const nonCapProbeHost = makeHostDouble();
  const probePeek = vi.fn(() => 25_000);
  const probeGet = vi.fn(() => 25_000);
  const nonCapProbeSocket = Object.assign(nonCapProbeHost.socket, {
    isOverCap: false,
    peekReconnectDelayMs: probePeek,
    getReconnectDelayMs: probeGet,
  });
  const nonCapProbeError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, nonCapProbeSocket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        nonCapProbeHost.drop(1006, "");
        return yield* Effect.flip(session.probe);
      }),
    ),
  );
  expect(nonCapProbeError).toMatchObject({
    _tag: "ConnectionTransientError",
    reason: "transport",
  });
  expect(
    nonCapProbeError._tag === "ConnectionTransientError" ? nonCapProbeError.retryAfterMillis : "wrong",
  ).toBeUndefined();
  expect(probePeek).not.toHaveBeenCalled();
  expect(probeGet).not.toHaveBeenCalled();

  const overCapProbeHost = makeHostDouble();
  const overCapProbeSocket = Object.assign(overCapProbeHost.socket, {
    isOverCap: true,
    peekReconnectDelayMs: () => 62_500,
  });
  const overCapProbeError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, overCapProbeSocket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        overCapProbeHost.drop(4430, "ERR_PEN_OVER_CAP");
        return yield* Effect.flip(session.probe);
      }),
    ),
  );
  expect(overCapProbeError).toMatchObject({
    _tag: "ConnectionTransientError",
    reason: "transport",
    retryAfterMillis: 62_500,
  });
});

it.effect("reconnects immediately on non-OverCap failedProbe while still backing off 60s on OverCap 4430 failedProbe", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const prepared = makePrepared();
      const wakeupsQueue = yield* Queue.unbounded<ConnectionWakeup>();
      const probesSettled = yield* SubscriptionRef.make(0);
      const peekSpy = vi.fn(() => 25_000);
      const getSpy = vi.fn(() => 25_000);
      let attempts = 0;
      const hosts: Array<{
        readonly host: ReturnType<typeof makeHostDouble>;
        markClosing: () => void;
      }> = [];
      const phases: Array<string> = [];

      const driver = ConnectionDriver.of({
        connect: () =>
          Effect.gen(function* () {
            attempts += 1;
            const host = makeHostDouble();
            let closing = false;
            hosts.push({ host, markClosing: () => { closing = true; } });
            const penSocket = Object.create(host.socket, {
              readyState: {
                get: () => (closing ? 2 : host.socket.readyState),
                enumerable: true,
              },
              isOverCap: { value: false, enumerable: true },
              peekReconnectDelayMs: { value: peekSpy, enumerable: true },
              getReconnectDelayMs: { value: getSpy, enumerable: true },
            });
            const rawSession = yield* makeGoat2RpcSession(prepared, penSocket, {
              recordIdentity: false,
              subscribeProvidersOnConnect: false,
            });
            yield* rawSession.ready;
            const session = {
              ...rawSession,
              probe: rawSession.probe.pipe(
                Effect.ensuring(SubscriptionRef.update(probesSettled, (n) => n + 1)),
              ),
            };
            return {
              prepared,
              session,
              refusedRouteIds: [],
              openProbeSocket: Effect.succeed({ probe: Effect.void, drainIo: Effect.void }),
            };
          }),
        checkRoute: () => Effect.succeed("unchecked"),
        checkHost: () => Effect.succeed("unchecked"),
        preflight: () => Effect.succeed("ready"),
      });

      const supervisor = yield* makeEnvironmentSupervisor(
        { target: prepared.target, profile: Option.none(), enabled: true },
        { useFullJitterReconnectBackoff: true },
      ).pipe(
        Effect.provideService(Random.Random, DETERMINISTIC_RANDOM),
        Effect.provideService(ConnectionDriver, driver),
        Effect.provideService(Connectivity, {
          status: Effect.succeed("online" as const),
          changes: Stream.empty,
        }),
        Effect.provideService(ConnectionWakeups, {
          changes: Stream.fromQueue(wakeupsQueue),
        }),
      );

      yield* SubscriptionRef.changes(supervisor.state).pipe(
        Stream.runForEach((s) => Effect.sync(() => phases.push(s.phase))),
        Effect.forkScoped,
      );

      yield* supervisor.connect;
      const firstConnected = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "connected" && state.generation >= 1,
      );
      expect(firstConnected.phase).toBe("connected");
      expect(attempts).toBe(1);

      // Simulate a half-closed socket discovered during wakeup probe so session.probe fails and leaves probeUnanswered = true.
      hosts[0]!.markClosing();
      yield* Queue.offer(wakeupsQueue, "application-active-probe");
      yield* awaitCount(probesSettled, 1);
      yield* TestClock.adjust(0);

      // Drop socket with non-OverCap 1006: must reconnect IMMEDIATELY without entering backoff or advancing TestClock.
      phases.length = 0;
      hosts[0]!.host.drop(1006, "");
      const secondConnected = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "connected" && state.generation >= 2,
      );
      yield* TestClock.adjust(0);
      expect(attempts).toBe(2);
      expect(secondConnected.phase).toBe("connected");
      expect(phases).not.toContain("backoff");
      expect(peekSpy).not.toHaveBeenCalled();
      expect(getSpy).not.toHaveBeenCalled();

      // Now verify the exact same failedProbe path with OverCap 4430 still enforces >= 60s backoff.
      hosts[1]!.markClosing();
      yield* Queue.offer(wakeupsQueue, "application-active-probe");
      yield* awaitCount(probesSettled, 2);
      yield* TestClock.adjust(0);
      const nowBeforeOverCap = yield* Clock.currentTimeMillis;
      hosts[1]!.host.drop(4430, "ERR_PEN_OVER_CAP");
      const overCapState = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "backoff" && state.generation >= 2,
      );
      expect(overCapState.phase).toBe("backoff");
      expect((overCapState.retryAt ?? 0) - nowBeforeOverCap).toBeGreaterThanOrEqual(60_000);
      expect(attempts).toBe(2);
    }),
  ),
);

it.effect("preserves 2s wake-window retry, single supervisor Full-Jitter backoff, and immediate retryNow on non-OverCap disconnects", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const prepared = makePrepared();
      const wakeupsQueue = yield* Queue.unbounded<ConnectionWakeup>();
      const probesSettled = yield* SubscriptionRef.make(0);
      const peekSpy = vi.fn(() => 25_000);
      const getSpy = vi.fn(() => 25_000);
      let attempts = 0;
      let latestHost: ReturnType<typeof makeHostDouble> | undefined;

      const driver = ConnectionDriver.of({
        connect: () =>
          Effect.gen(function* () {
            attempts += 1;
            const host = makeHostDouble();
            latestHost = host;
            const penSocket = Object.assign(host.socket, {
              isOverCap: false,
              peekReconnectDelayMs: peekSpy,
              getReconnectDelayMs: getSpy,
            });
            const rawSession = yield* makeGoat2RpcSession(prepared, penSocket, {
              recordIdentity: false,
              subscribeProvidersOnConnect: false,
            });
            yield* rawSession.ready;
            const session = {
              ...rawSession,
              probe: rawSession.probe.pipe(
                Effect.ensuring(SubscriptionRef.update(probesSettled, (n) => n + 1)),
              ),
            };
            return {
              prepared,
              session,
              refusedRouteIds: [],
              openProbeSocket: Effect.succeed({ probe: Effect.void, drainIo: Effect.void }),
            };
          }),
        checkRoute: () => Effect.succeed("unchecked"),
        checkHost: () => Effect.succeed("unchecked"),
        preflight: () => Effect.succeed("ready"),
      });

      const supervisor = yield* makeEnvironmentSupervisor(
        { target: prepared.target, profile: Option.none(), enabled: true },
        { useFullJitterReconnectBackoff: true },
      ).pipe(
        Effect.provideService(Random.Random, DETERMINISTIC_RANDOM),
        Effect.provideService(ConnectionDriver, driver),
        Effect.provideService(Connectivity, {
          status: Effect.succeed("online" as const),
          changes: Stream.empty,
        }),
        Effect.provideService(ConnectionWakeups, {
          changes: Stream.fromQueue(wakeupsQueue),
        }),
      );

      yield* supervisor.connect;
      yield* awaitState(
        supervisor.state,
        (state) => state.phase === "connected" && state.generation >= 1,
      );
      expect(attempts).toBe(1);

      // 1. Trigger application-active-long wake window; wait until the resume-race probe settles
      //    so wakeRetryUntil is armed and probeUnanswered is cleared before dropping attempt 1.
      yield* Queue.offer(wakeupsQueue, "application-active-long");
      yield* awaitCount(probesSettled, 1);
      yield* TestClock.adjust(0);

      const wakeDropNow = yield* Clock.currentTimeMillis;
      latestHost?.drop(1006, "");
      const wakeBackoffState = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "backoff" && state.generation >= 1,
      );
      expect(attempts).toBe(1);
      expect(wakeBackoffState.phase).toBe("backoff");
      expect((wakeBackoffState.retryAt ?? 0) - wakeDropNow).toBe(2_000);
      expect(peekSpy).not.toHaveBeenCalled();
      expect(getSpy).not.toHaveBeenCalled();

      // Advancing 2 seconds connects attempt 2 cleanly (and clears the wake window).
      yield* TestClock.adjust("2 seconds");
      const secondConnected = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "connected" && state.generation >= 2,
      );
      expect(attempts).toBe(2);
      expect(secondConnected.phase).toBe("connected");

      // 2. Normal non-OverCap disconnect uses ONLY supervisor's single Full-Jitter sample
      //    (floor(0.5 * 300) = 150ms <= 300ms ceiling at attempt 0, never 0ms or socket's 25,000ms),
      //    and retryNow reconnects immediately.
      const normalDropNow = yield* Clock.currentTimeMillis;
      latestHost!.drop(1006, "");
      const normalBackoffState = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "backoff" && state.generation >= 2,
      );
      expect(normalBackoffState.phase).toBe("backoff");
      const delayMs = (normalBackoffState.retryAt ?? 0) - normalDropNow;
      expect(delayMs).toBe(150);
      expect(delayMs).toBeGreaterThan(0);
      expect(delayMs).toBeLessThanOrEqual(300);
      expect(peekSpy).not.toHaveBeenCalled();
      expect(getSpy).not.toHaveBeenCalled();

      // retryNow reconnects immediately without waiting out backoff.
      yield* supervisor.retryNow;
      const thirdConnected = yield* awaitState(
        supervisor.state,
        (state) => state.phase === "connected" && state.generation >= 3,
      );
      expect(attempts).toBe(3);
      expect(thirdConnected.phase).toBe("connected");
    }),
  ),
);
