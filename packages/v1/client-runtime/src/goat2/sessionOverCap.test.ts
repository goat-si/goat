import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { Connectivity } from "../connection/connectivity.ts";
import { ConnectionDriver } from "../connection/driver.ts";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { make as makeEnvironmentSupervisor } from "../connection/supervisor.ts";
import { ConnectionWakeups } from "../connection/wakeups.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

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
        Effect.provideService(ConnectionDriver, driver),
        Effect.provideService(Connectivity, {
          status: Effect.succeed("online" as const),
          changes: Stream.empty,
        }),
        Effect.provideService(ConnectionWakeups, { changes: Stream.empty }),
      );

      yield* supervisor.connect;
      // Wait for attempt 1 to connect, drop with 4430, and enter backoff.
      for (let i = 0; i < 40; i++) {
        const state = yield* SubscriptionRef.get(supervisor.state);
        if (state.phase === "backoff") break;
        yield* Effect.yieldNow;
      }
      const backoffState = yield* SubscriptionRef.get(supervisor.state);
      expect(backoffState.phase).toBe("backoff");
      expect(backoffState.retryAt).not.toBeNull();
      expect(backoffState.retryAt ?? 0).toBeGreaterThanOrEqual(60_000);
      expect(attempts).toBe(1);

      // Advancing 59s must NOT reconnect yet.
      yield* TestClock.adjust("59 seconds");
      yield* Effect.yieldNow;
      expect(attempts).toBe(1);

      // Advancing past 60s reconnects cleanly.
      yield* TestClock.adjust("2 seconds");
      for (let i = 0; i < 40; i++) {
        if (attempts >= 2) break;
        yield* Effect.yieldNow;
      }
      expect(attempts).toBe(2);
    }),
  ),
);
