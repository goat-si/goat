import * as Clock from "effect/Clock";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import type { ConnectionRoute } from "./catalog.ts";
import type * as ConnectionDriver from "./driver.ts";
import type { ConnectionTarget, NetworkStatus } from "./model.ts";
import { loopbackBudget } from "./loopbackHost.ts";
import { connectionRouteId, connectionRouteKind, type ConnectionRouteKind } from "./routes.ts";
import type { SupervisorSignal } from "./supervisor.ts";
import * as ConnectionWakeups from "./wakeups.ts";

import { QUIET_RESUME_MS } from "./wakeups.ts";

export { QUIET_RESUME_MS };

type QueuedSignal = SupervisorSignal & { readonly attemptSequence: number };
const BETTER_ROUTE_CHECK_INTERVAL = "60 seconds";
const QUIET_RESUME_NANOS = BigInt(QUIET_RESUME_MS) * 1_000_000n;
// Two silent ticks (3.5s–7.0s at the default 5s ping cadence, 7s–14s at a 10s ping cadence,
// or 31.5s–63s at mobile's 45s cadence) exceed one ping interval, so healthy slow unary RPCs
// receive a Pong before triggering a probe while dead sockets still recover cleanly.
const DEFAULT_PING_INTERVAL_MS = 5_000;
const UNANSWERED_REQUEST_CHECK_MIN_MS = 3_500;

export function unansweredRequestCheckInterval(
  pingInterval: Duration.Input | undefined,
): Duration.Duration {
  const pingMs =
    pingInterval === undefined
      ? DEFAULT_PING_INTERVAL_MS
      : Duration.toMillis(Duration.fromInputUnsafe(pingInterval));
  return Duration.millis(Math.max(UNANSWERED_REQUEST_CHECK_MIN_MS, Math.ceil(pingMs * 0.7)));
}

export function makeConnectedLeaseMonitor<
  Lease extends ConnectionDriver.EnvironmentConnectionLease,
>(input: {
  readonly target: ConnectionTarget;
  readonly loopback: boolean;
  readonly currentRoutes: Effect.Effect<ReadonlyArray<ConnectionRoute>>;
  readonly currentNetwork: Effect.Effect<NetworkStatus>;
  readonly signals: Queue.Queue<QueuedSignal>;
  readonly resetRetryState: Ref.Ref<boolean>;
  readonly probeUnanswered: Ref.Ref<boolean>;
  readonly driver: ConnectionDriver.ConnectionDriver["Service"];
  readonly connectedLeaseEnd: (
    signal: SupervisorSignal,
    lease: ConnectionDriver.EnvironmentConnectionLease,
  ) => Effect.Effect<"end" | "reset" | undefined>;
  readonly requestBetterRouteCheck: (lease: Lease) => Effect.Effect<void>;
  readonly isActiveSocket?: Effect.Effect<boolean>;
}) {
  const {
    target,
    loopback,
    currentRoutes,
    currentNetwork,
    signals,
    resetRetryState,
    probeUnanswered,
    connectedLeaseEnd,
    requestBetterRouteCheck,
    isActiveSocket = Effect.succeed(true),
  } = input;
  const isPenTarget = target._tag === "Goat2PenConnectionTarget";
  const mayReplace = (signal: SupervisorSignal) => {
    // Pen 2 mobile sockets enforce active_mobile_sockets <= 2 and must not dial parallel
    // replacement probe sockets on background resumes; in-band probe + cursor resume handles them.
    if (isPenTarget) return false;
    return (
      (signal._tag === "NetworkChanged" && signal.network === "online") ||
      (signal._tag === "Wakeup" &&
        (signal.reason === "network-changed" || signal.reason === "application-active-long"))
    );
  };
  const probeTimeoutFor = (
    signal: SupervisorSignal,
    route: ConnectionRouteKind | undefined,
  ): Duration.Input | undefined => {
    if (
      signal._tag === "RetryRequested" ||
      (signal._tag === "NetworkChanged" && signal.network === "offline")
    )
      return "3 seconds";
    if (signal._tag !== "Wakeup") return undefined;
    if (signal.reason === "application-active") return "15 seconds";
    if (signal.reason === "application-active-long") return "3 seconds";
    if (signal.reason !== "application-active-probe" && signal.reason !== "network-changed")
      return undefined;
    return route === "loopback" || route === "lan" ? "3 seconds" : "15 seconds";
  };
  const checkReplacement = Effect.fn("EnvironmentSupervisor.checkReplacement")(function* (
    lease: ConnectionDriver.EnvironmentConnectionLease,
    event: { readonly at: bigint; readonly frames: number },
  ) {
    return yield* Effect.scoped(
      Effect.gen(function* () {
        const opened = yield* Effect.exit(lease.openProbeSocket.pipe(Effect.timeout("15 seconds")));
        if (Exit.isFailure(opened)) return false;
        const sentAt = yield* Clock.monotonicTimeNanos;
        const answered = yield* Effect.exit(opened.value.probe.pipe(Effect.timeout("15 seconds")));
        if (Exit.isFailure(answered)) return false;
        const rtt = (yield* Clock.monotonicTimeNanos) - sentAt;
        const quiet = rtt * 2n > QUIET_RESUME_NANOS ? rtt * 2n : QUIET_RESUME_NANOS;
        const remaining = event.at + quiet - (yield* Clock.monotonicTimeNanos);
        if (remaining > 0n) yield* Effect.sleep(Duration.nanos(remaining));
        yield* opened.value.drainIo;
        return (
          (yield* currentNetwork) !== "offline" &&
          (yield* lease.session.inboundFrames) === event.frames
        );
      }),
    );
  });
  return Effect.fnUntraced(function* (lease: Lease) {
    const takeSignal = Queue.take(signals).pipe(
      Effect.tap((next) =>
        next._tag === "RetryRequested" ? Ref.set(resetRetryState, false) : Effect.void,
      ),
    );
    const routes = yield* currentRoutes;
    // Never run periodic 60s better-route polling loops on Pen targets or single-route targets.
    if (!isPenTarget && routes.length > 1) {
      yield* Stream.tick(BETTER_ROUTE_CHECK_INTERVAL).pipe(
        Stream.drop(1),
        Stream.runForEach(() => requestBetterRouteCheck(lease)),
        Effect.forkScoped,
      );
    }
    const requestUnanswered = yield* Queue.sliding<void>(1);
    if (lease.session.awaitingReply !== undefined) {
      const awaitingReply = lease.session.awaitingReply;
      let observedFrames: number | undefined;
      yield* Stream.tick(unansweredRequestCheckInterval(lease.session.pingInterval)).pipe(
        Stream.drop(1),
        Stream.runForEach(() =>
          Effect.gen(function* () {
            if (!(yield* awaitingReply)) {
              observedFrames = undefined;
              return;
            }
            const frames = yield* lease.session.inboundFrames;
            if (observedFrames !== frames) {
              observedFrames = frames;
              return;
            }
            observedFrames = undefined;
            yield* Queue.offer(requestUnanswered, undefined);
          }),
        ),
        Effect.forkScoped,
      );
    }
    const route = routes.find(
      (candidate) =>
        connectionRouteId(candidate.target) === connectionRouteId(lease.prepared.target),
    );
    const routeKind = route === undefined ? undefined : connectionRouteKind(route);
    let probe: Fiber.Fiber<Exit.Exit<void, unknown>> | undefined;
    let replacement: Fiber.Fiber<boolean> | undefined;
    let replacementFrames: number | undefined;
    for (;;) {
      const event = yield* Effect.raceAllFirst([
        takeSignal.pipe(Effect.map((signal) => ({ _tag: "Signal" as const, signal }))),
        Queue.take(requestUnanswered).pipe(Effect.as({ _tag: "RequestUnanswered" as const })),
        (probe ? Fiber.join(probe) : Effect.never).pipe(
          Effect.map((exit) => ({ _tag: "Probe" as const, exit })),
        ),
        (replacement ? Fiber.join(replacement) : Effect.never).pipe(
          Effect.map((replace) => ({ _tag: "Replacement" as const, replace })),
        ),
      ]);
      if (event._tag === "RequestUnanswered") {
        if ((yield* currentNetwork) === "offline" || !(yield* isActiveSocket)) continue;
        if (!isPenTarget && replacement === undefined) {
          const at = yield* Clock.monotonicTimeNanos;
          const frames = yield* lease.session.inboundFrames;
          replacementFrames = frames;
          replacement = yield* Effect.forkChild(checkReplacement(lease, { at, frames }));
        }
        if (probe === undefined) {
          yield* Ref.set(probeUnanswered, true);
          const timeout: Duration.Input =
            routeKind === "loopback" || routeKind === "lan" ? "3 seconds" : "15 seconds";
          probe = yield* Effect.forkChild(
            lease.session.probe.pipe(
              Effect.timeout(loopbackBudget(loopback, timeout)),
              Effect.exit,
            ),
          );
        }
        continue;
      }
      if (event._tag === "Probe") {
        probe = undefined;
        if (Exit.isSuccess(event.exit)) {
          yield* Ref.set(probeUnanswered, false);
          if (
            replacement !== undefined &&
            replacementFrames !== undefined &&
            (yield* lease.session.inboundFrames) !== replacementFrames
          ) {
            yield* Fiber.interrupt(replacement);
            replacement = undefined;
            replacementFrames = undefined;
          }
        }
        continue;
      }
      if (event._tag === "Replacement") {
        replacement = undefined;
        replacementFrames = undefined;
        if (event.replace && (yield* currentNetwork) !== "offline") return true;
        continue;
      }
      const next = event.signal;
      const end = yield* connectedLeaseEnd(next, lease);
      if (end !== undefined) return end === "reset";
      const active = yield* isActiveSocket;
      if (
        active &&
        !isPenTarget &&
        routes.length > 1 &&
        ((next._tag === "NetworkChanged" && next.network !== "offline") ||
          (next._tag === "Wakeup" && ConnectionWakeups.resetsRetryBackoff(next.reason)))
      )
        yield* requestBetterRouteCheck(lease);
      if (next._tag === "NetworkChanged" && next.network === "offline" && replacement) {
        yield* Fiber.interrupt(replacement);
        replacement = undefined;
        replacementFrames = undefined;
      }
      if (active && mayReplace(next) && (yield* currentNetwork) !== "offline") {
        if (replacement) yield* Fiber.interrupt(replacement);
        const at = yield* Clock.monotonicTimeNanos;
        const frames = yield* lease.session.inboundFrames;
        replacementFrames = frames;
        replacement = yield* Effect.forkChild(
          checkReplacement(lease, {
            at,
            frames,
          }),
        );
      }
      const timeout = active ? probeTimeoutFor(next, routeKind) : undefined;
      if (timeout !== undefined) {
        if (probe) yield* Fiber.interrupt(probe);
        yield* Ref.set(probeUnanswered, true);
        probe = yield* Effect.forkChild(
          lease.session.probe.pipe(Effect.timeout(loopbackBudget(loopback, timeout)), Effect.exit),
        );
      }
    }
  });
}
