import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { Connectivity } from "../connection/connectivity.ts";
import { presentConnectionDiagnosis } from "../connection/diagnosis.ts";
import { ConnectionDriver } from "../connection/driver.ts";
import { AVAILABLE_CONNECTION_STATE, Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { make as makeEnvironmentSupervisor } from "../connection/supervisor.ts";
import { ConnectionWakeups } from "../connection/wakeups.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

// GOAT 1 #3584 (P1-03.4): Pen's 4401 (ERR_PEN_REFUSED at dial) means either that the machine no longer lists this phone
// (pair again) or that GOAT on it has no Pen registration right now (quit, crashed, updating, restarting). The phone
// cannot tell them apart, so it says both and keeps rechecking slowly; a registration that comes back needs no pairing.
const prepared = (): PreparedConnection => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Studio",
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

const refused = {
  _tag: "ConnectionTransientError",
  reason: "transport",
  hop: "server",
  retryAfterMillis: 30_000,
};
const bothCauses =
  "GOAT on Studio is not running, or Studio no longer lists this phone (it was removed or replaced there). If GOAT is running on Studio, pair this phone with it again.";

it("a 4401 names both causes and keeps rechecking, never a block only pairing would leave", async () => {
  // 1. Refused at dial (the native bridge's ERR_PEN_REFUSED for a 4401).
  const dialHost = makeHostDouble({ hello: undefined });
  const dialSocket = Object.assign(dialHost.socket, {
    failure: Object.assign(
      new Error("ERR_PEN_REFUSED: the node refused this phone (4401): this phone is not listed"),
      { code: "ERR_PEN_REFUSED" },
    ),
  });
  const dialError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared(), dialSocket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        dialHost.drop(1006, "");
        return yield* Effect.flip(session.ready);
      }),
    ),
  );
  expect(dialError).toMatchObject({ ...refused, detail: bothCauses });

  // 2. A live stream Pen ends with 4401 (GOAT's registration ended, or the phone was dropped from its list). The phone
  // redials soon: the node's explained answer at that dial (Pen contract v1.8/v1.15) says which cause it was.
  const liveHost = makeHostDouble();
  const liveError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared(), liveHost.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        liveHost.drop(4401, "not admitted");
        return yield* Effect.flip(session.closed);
      }),
    ),
  );
  expect(liveError).toMatchObject({
    _tag: "ConnectionTransientError",
    reason: "transport",
    hop: "server",
    retryAfterMillis: 3_000,
    detail: "Studio ended this connection (GOAT there may be restarting). Reconnecting.",
  });

  // The diagnosis of a plain 4401 at dial carries the pairing hint beside the usual steps for a machine that did not
  // answer.
  if (dialError._tag !== "ConnectionTransientError") throw new Error("expected a transient failure");
  const diagnosis = presentConnectionDiagnosis({
    hostLabel: "Studio",
    state: { ...AVAILABLE_CONNECTION_STATE, phase: "backoff", lastFailure: dialError },
    via: "relay",
  });
  expect(diagnosis?.facts).toContainEqual(["Error", bothCauses]);

  // Other closes are unchanged.
  const otherHost = makeHostDouble();
  const otherError = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared(), otherHost.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        otherHost.drop(1006, "");
        return yield* Effect.flip(session.closed);
      }),
    ),
  );
  expect(otherError).toMatchObject({ _tag: "ConnectionTransientError", reason: "transport" });
  expect(otherError._tag === "ConnectionTransientError" ? otherError.retryAfterMillis : "wrong").toBeUndefined();
});

it.effect("a 4401 from a registration that ended recovers on its own once GOAT registers again", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const target = prepared();
      let attempts = 0;
      const driver = ConnectionDriver.of({
        connect: () =>
          Effect.gen(function* () {
            attempts += 1;
            const host = makeHostDouble();
            const session = yield* makeGoat2RpcSession(target, host.socket, {
              recordIdentity: false,
              subscribeProvidersOnConnect: false,
            });
            yield* session.ready;
            // GOAT restarts its Pen run: Pen ends the phone's session with 4401.
            if (attempts === 1) host.drop(4401, "not admitted");
            return {
              prepared: target,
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
        { target: target.target, profile: Option.none(), enabled: true },
        { useFullJitterReconnectBackoff: true },
      ).pipe(
        Effect.provideService(ConnectionDriver, driver),
        Effect.provideService(Connectivity, { status: Effect.succeed("online" as const), changes: Stream.empty }),
        Effect.provideService(ConnectionWakeups, { changes: Stream.empty }),
      );
      yield* supervisor.connect;
      for (let i = 0; i < 40; i++) {
        if ((yield* SubscriptionRef.get(supervisor.state)).phase === "backoff") break;
        yield* Effect.yieldNow;
      }
      const backoff = yield* SubscriptionRef.get(supervisor.state);
      expect(backoff.phase).toBe("backoff");
      // A live 4401 redials soon (its dial's explained answer, Pen contract v1.8/v1.15, settles the cause).
      expect(backoff.retryAt ?? 0).toBeGreaterThanOrEqual(3_000);
      expect(backoff.retryAt ?? Infinity).toBeLessThan(30_000);
      // No pairing: the next recheck connects.
      yield* TestClock.adjust("4 seconds");
      for (let i = 0; i < 60; i++) {
        if (attempts >= 2 && (yield* SubscriptionRef.get(supervisor.state)).phase === "connected") break;
        yield* Effect.yieldNow;
      }
      expect(attempts).toBe(2);
      expect((yield* SubscriptionRef.get(supervisor.state)).phase).toBe("connected");
    }),
  ),
);

// GOAT 1 #3472/#3473 (P1-01.5): a Pen node of contract v1.8 answers a phone its GOAT no longer lists with a definite
// "unlisted" (the native bridge's ERR_PEN_REFUSED: ERR_PEN_UNLISTED: ..., crates/goat2-client-ffi/src/pen_pairing_ffi_errors.rs).
// That one is the refusal GOAT 1 shows ("GOAT on Studio did not accept this device"): blocked, so the phone hides what
// it kept from Studio until Studio accepts it again. A plain 4401 keeps the transient recheck above.
it("the node's unlisted answer at dial blocks as a refusal by GOAT on that machine; a plain 4401 does not", async () => {
  const dialWith = async (message: string) => {
    const host = makeHostDouble({ hello: undefined });
    const socket = Object.assign(host.socket, {
      failure: Object.assign(new Error(message), { code: "ERR_PEN_REFUSED" }),
    });
    return Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(prepared(), socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          host.drop(1006, "");
          return yield* Effect.flip(session.ready);
        }),
      ),
    );
  };
  const unlisted = await dialWith(
    "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: the node refused this phone (4401): GOAT there no longer lists this phone (it was removed or replaced there)",
  );
  expect(unlisted).toMatchObject({
    _tag: "ConnectionBlockedError",
    reason: "permission",
    hop: "server",
    detail: "Studio no longer lists this phone (it was removed or replaced there). Pair this phone with Studio again.",
  });
  if (unlisted._tag !== "ConnectionBlockedError") throw new Error("expected a blocked failure");
  const diagnosis = presentConnectionDiagnosis({
    hostLabel: "Studio",
    state: { ...AVAILABLE_CONNECTION_STATE, phase: "blocked", lastFailure: unlisted },
    via: "relay",
  });
  expect(diagnosis?.headline).toBe("GOAT on Studio did not accept this device");

  const plain = await dialWith("ERR_PEN_REFUSED: the node refused this phone (4401): this phone is not listed");
  expect(plain).toMatchObject({ ...refused, detail: bothCauses });

  // Pen contract v1.15: a node with no goat2 registration right now (GOAT there quit, crashed, is updating or
  // restarting) says so. That is never the refusal: the phone shows GOAT restarting, rechecks soon, and never asks to
  // pair again.
  const unregistered = await dialWith(
    "ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: the node refused this phone (4401): GOAT there is not running right now (it quit, crashed, or is updating or restarting)",
  );
  expect(unregistered).toMatchObject({
    _tag: "ConnectionTransientError",
    reason: "transport",
    hop: "server",
    retryAfterMillis: 5_000,
    detail: "GOAT on Studio is not running right now (it quit, or is updating or restarting). Reconnecting when it is back.",
  });
  if (unregistered._tag !== "ConnectionTransientError") throw new Error("expected a transient failure");
  expect(unregistered.detail).not.toMatch(/pair/i);
});
