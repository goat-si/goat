import * as Clock from "effect/Clock";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Scope from "effect/Scope";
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
/**
 * How long a resumed Pen socket may take to answer its in-band probe before a replacement
 * socket is dialed beside it. A live socket answers well inside this; a socket the OS killed
 * in background never answers, and waiting for the keepalive ping would take tens of seconds.
 */
export const RESUME_PROBE_GRACE_MS = 150;
const REPLACEMENT_OPEN_TIMEOUT = "15 seconds";

/** A replacement session that won a resume race, with the scope that owns its socket. */
export interface AdoptableReplacement {
  readonly connection: ConnectionDriver.RouteConnection;
  readonly scope: Scope.Closeable;
}

type ResumeRaceOutcome = "kept" | "replaced" | "dead" | "closing";
type ProbeResult = "answered" | "failed" | "silent";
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
  /**
   * Takes ownership of a replacement session that answered before the old socket. The next
   * connection attempt adopts it instead of dialing; whoever holds it closes its scope.
   */
  readonly adoptReplacement?: (replacement: AdoptableReplacement) => Effect.Effect<void>;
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
    adoptReplacement,
  } = input;
  const isPenTarget = target._tag === "Goat2PenConnectionTarget";
  // A primary target treats device offline as unknown (supervisor targetNetwork), so only other
  // targets park when the device goes offline under a socket that stopped answering.
  const parksWhenOffline = target._tag !== "PrimaryConnectionTarget";
  const mayReplace = (signal: SupervisorSignal) => {
    // Pen targets never open throwaway probe sockets: their resume race (below) dials one
    // replacement that becomes the session, so the socket count stays within the cap + 1.
    if (isPenTarget) return false;
    return (
      (signal._tag === "NetworkChanged" && signal.network === "online") ||
      (signal._tag === "Wakeup" &&
        (signal.reason === "network-changed" || signal.reason === "application-active-long"))
    );
  };
  const startsResumeRace = (signal: SupervisorSignal) =>
    isPenTarget &&
    ((signal._tag === "NetworkChanged" && signal.network === "online") ||
      (signal._tag === "Wakeup" && ConnectionWakeups.resetsRetryBackoff(signal.reason)));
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
  /**
   * Probes the resumed socket at once. When it has not answered within the grace, dials one
   * replacement beside it without closing it: the first to answer wins. A winning replacement
   * is handed over for adoption and the old socket closes with its lease; a losing replacement
   * closes here.
   *
   * Outcomes: "kept" the old socket answered; "replaced" a replacement is held for adoption;
   * "dead" the old socket stayed silent for the whole probe budget and no replacement answered,
   * so the lease ends and reconnects; "closing" the old socket failed its probe because it is
   * already closing, so its close event (with its close code, e.g. an over-cap backoff) decides.
   */
  const resumeRace = Effect.fnUntraced(function* (
    lease: ConnectionDriver.EnvironmentConnectionLease,
    probeTimeout: Duration.Input,
  ) {
    const settle = (result: ProbeResult): ResumeRaceOutcome =>
      result === "answered" ? "kept" : result === "failed" ? "closing" : "dead";
    const oldProbe = yield* Effect.forkChild(
      lease.session.probe.pipe(
        Effect.exit,
        Effect.timeoutOption(loopbackBudget(loopback, probeTimeout)),
        Effect.map((exit): ProbeResult =>
          Option.isNone(exit) ? "silent" : Exit.isSuccess(exit.value) ? "answered" : "failed",
        ),
      ),
    );
    const early = yield* Fiber.join(oldProbe).pipe(
      Effect.timeoutOption(Duration.millis(RESUME_PROBE_GRACE_MS)),
    );
    if (Option.isSome(early)) return settle(early.value);
    const openReplacement = lease.openReplacement;
    if (
      openReplacement === undefined ||
      adoptReplacement === undefined ||
      (yield* currentNetwork) === "offline"
    ) {
      return settle(yield* Fiber.join(oldProbe));
    }
    let handedOff = false;
    return yield* Effect.acquireUseRelease(
      Scope.make(),
      (scope) =>
        Effect.gen(function* () {
          const replacement = yield* Effect.forkChild(
            openReplacement.pipe(
              Scope.provide(scope),
              Effect.timeout(REPLACEMENT_OPEN_TIMEOUT),
              Effect.exit,
            ),
          );
          let oldResult: ProbeResult | undefined;
          for (;;) {
            const event =
              oldResult === undefined
                ? yield* Effect.raceFirst(
                    Fiber.join(oldProbe).pipe(
                      Effect.map((result) => ({ old: true as const, result })),
                    ),
                    Fiber.join(replacement).pipe(
                      Effect.map((exit) => ({ old: false as const, exit })),
                    ),
                  )
                : { old: false as const, exit: yield* Fiber.join(replacement) };
            if (event.old) {
              if (event.result !== "silent") {
                yield* Fiber.interrupt(replacement);
                return settle(event.result);
              }
              oldResult = event.result;
              continue;
            }
            if (Exit.isSuccess(event.exit)) {
              const connection = event.exit.value;
              yield* Fiber.interrupt(oldProbe);
              yield* Effect.uninterruptible(
                Effect.suspend(() => {
                  handedOff = true;
                  return adoptReplacement({ connection, scope });
                }),
              );
              return "replaced" as ResumeRaceOutcome;
            }
            return settle(oldResult ?? (yield* Fiber.join(oldProbe)));
          }
        }),
      (scope, exit) => (handedOff ? Effect.void : Scope.close(scope, exit)),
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
    const unansweredProbeTimeout: Duration.Input =
      routeKind === "loopback" || routeKind === "lan" ? "3 seconds" : "15 seconds";
    let probe: Fiber.Fiber<Exit.Exit<void, unknown>> | undefined;
    // Started by `NetworkChanged offline` and kept apart from `probe`, so a focus or resume probe
    // arriving meanwhile cannot cancel it. If the socket stays silent while the device still
    // reports offline, the lease ends instead of showing connected until the silence watchdog.
    let offlineProbe: Fiber.Fiber<ProbeResult> | undefined;
    const startOfflineProbe = Effect.gen(function* () {
      yield* Ref.set(probeUnanswered, true);
      offlineProbe = yield* Effect.forkChild(
        lease.session.probe.pipe(
          Effect.exit,
          Effect.timeoutOption(loopbackBudget(loopback, "3 seconds")),
          Effect.map((exit): ProbeResult =>
            Option.isNone(exit) ? "silent" : Exit.isSuccess(exit.value) ? "answered" : "failed",
          ),
        ),
      );
    });
    // A lease can start while the device already reports offline (an adopted replacement whose
    // race won as the network dropped, or a long resume that ignores offline): the offline
    // signal it would need was consumed before this monitor ran, so check the socket now.
    if (parksWhenOffline && (yield* currentNetwork) === "offline" && (yield* isActiveSocket)) {
      yield* startOfflineProbe;
    }
    let replacement: Fiber.Fiber<boolean> | undefined;
    let replacementFrames: number | undefined;
    let race: Fiber.Fiber<ResumeRaceOutcome> | undefined;
    for (;;) {
      const event = yield* Effect.raceAllFirst([
        takeSignal.pipe(Effect.map((signal) => ({ _tag: "Signal" as const, signal }))),
        Queue.take(requestUnanswered).pipe(Effect.as({ _tag: "RequestUnanswered" as const })),
        (probe ? Fiber.join(probe) : Effect.never).pipe(
          Effect.map((exit) => ({ _tag: "Probe" as const, exit })),
        ),
        (offlineProbe ? Fiber.join(offlineProbe) : Effect.never).pipe(
          Effect.map((result) => ({ _tag: "OfflineProbe" as const, result })),
        ),
        (replacement ? Fiber.join(replacement) : Effect.never).pipe(
          Effect.map((replace) => ({ _tag: "Replacement" as const, replace })),
        ),
        (race ? Fiber.join(race) : Effect.never).pipe(
          Effect.map((outcome) => ({ _tag: "ResumeRace" as const, outcome })),
        ),
      ]);
      if (event._tag === "ResumeRace") {
        race = undefined;
        if (event.outcome === "kept") {
          yield* Ref.set(probeUnanswered, false);
          continue;
        }
        if (event.outcome === "closing") continue;
        // Nothing answered and the device went offline meanwhile: park like the offline probe
        // does. A replacement that won is adopted without a dial, so "replaced" still resets.
        if (
          event.outcome === "dead" &&
          parksWhenOffline &&
          (yield* currentNetwork) === "offline"
        )
          return false;
        return true;
      }
      if (event._tag === "OfflineProbe") {
        offlineProbe = undefined;
        if (event.result === "answered") {
          yield* Ref.set(probeUnanswered, false);
          continue;
        }
        // A probe that failed because the socket is closing leaves the decision to its close
        // event (and close code), as in the resume race.
        if (event.result === "failed") continue;
        // Ends without resetting retry, so the supervisor shows offline and dials again only
        // once the network returns (a reset would make it ignore offline and dial at once).
        if ((yield* currentNetwork) === "offline" && (yield* isActiveSocket)) return false;
        continue;
      }
      if (event._tag === "RequestUnanswered") {
        if ((yield* currentNetwork) === "offline" || !(yield* isActiveSocket)) continue;
        if (isPenTarget) {
          // A pending request with no inbound frame: race one replacement beside the socket
          // after the 150 ms grace instead of waiting for the wire's silence watchdog.
          if (race === undefined) {
            if (probe) {
              yield* Fiber.interrupt(probe);
              probe = undefined;
            }
            yield* Ref.set(probeUnanswered, true);
            race = yield* Effect.forkChild(resumeRace(lease, unansweredProbeTimeout));
          }
          continue;
        }
        if (!isPenTarget && replacement === undefined) {
          const at = yield* Clock.monotonicTimeNanos;
          const frames = yield* lease.session.inboundFrames;
          replacementFrames = frames;
          replacement = yield* Effect.forkChild(checkReplacement(lease, { at, frames }));
        }
        if (probe === undefined) {
          yield* Ref.set(probeUnanswered, true);
          probe = yield* Effect.forkChild(
            lease.session.probe.pipe(
              Effect.timeout(loopbackBudget(loopback, unansweredProbeTimeout)),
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
      if (next._tag === "NetworkChanged" && next.network !== "offline" && offlineProbe) {
        yield* Fiber.interrupt(offlineProbe);
        offlineProbe = undefined;
      }
      if (next._tag === "NetworkChanged" && next.network === "offline" && active && parksWhenOffline) {
        if (race !== undefined) {
          // A race dialing over the network that went away: stop it. Its release closes a
          // replacement that was not handed off yet; one already handed off is adopted.
          const stopped = race;
          race = undefined;
          yield* Fiber.interrupt(stopped);
          const exit = yield* Fiber.await(stopped);
          if (Exit.isSuccess(exit) && exit.value === "replaced") return true;
        }
        if (offlineProbe === undefined) yield* startOfflineProbe;
        continue;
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
      // While the offline probe runs, a second in-band probe would only be ignored.
      const timeout =
        active && offlineProbe === undefined ? probeTimeoutFor(next, routeKind) : undefined;
      if (active && startsResumeRace(next) && (yield* currentNetwork) !== "offline") {
        if (race === undefined) {
          if (probe) {
            yield* Fiber.interrupt(probe);
            probe = undefined;
          }
          yield* Ref.set(probeUnanswered, true);
          race = yield* Effect.forkChild(resumeRace(lease, timeout ?? "15 seconds"));
        }
        continue;
      }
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
