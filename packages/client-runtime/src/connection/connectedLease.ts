import * as Clock from "effect/Clock";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Random from "effect/Random";
import * as Ref from "effect/Ref";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import type { ConnectionRoute } from "./catalog.ts";
import type * as ConnectionDriver from "./driver.ts";
import type { ConnectionBlockedError, ConnectionTarget, NetworkStatus } from "./model.ts";
import { isHostCredentialRefusal } from "./errors.ts";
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
/**
 * A wake race waits for the old socket's answer at least RESUME_PROBE_GRACE_MS, and longer on a path whose sockets
 * answered slower before: twice the last answer time this machine measured on the same kind of path (direct or
 * relay), at most this long. A relay socket answering in 220 ms (more behind a streamed answer) no longer gets a
 * replacement dialed beside it on every wake; GOAT 1 waited an RTT-based quiet period the same way.
 */
export const RESUME_PROBE_GRACE_MAX_MS = 1_000;
/**
 * How long a resumed Pen socket may stay silent on a wake (a return to the foreground, a network change) before it
 * counts as dead. iOS and Android kill sockets in suspension without a close event; a live socket answers its
 * in-band probe within a round trip. Without this cap a race whose replacement dial failed waited out the route's
 * whole probe budget (15 s on a relay path) before the lease ended and the supervisor redialed.
 */
export const RESUME_SILENT_CUTOVER_MS = 2_000;
const REPLACEMENT_OPEN_TIMEOUT = "15 seconds";
/**
 * The Pen upgrade probe. A live Pen session a relay carries dials one more session beside it, with the
 * machine's direct candidates given their head start, and moves to it only once it authenticated on a
 * direct path; otherwise that session closes and the relay one stays. It runs this long after the lease
 * connects, then each later step after the previous probe, then not again until a reset: a network
 * change or a new direct candidate (probe after PEN_UPGRADE_TRIGGER_DELAY_MS) or a return to the
 * foreground (the schedule starts over). One probe at a time, never beside a resume race.
 */
export const PEN_UPGRADE_SCHEDULE_MS = [30_000, 300_000] as const;
export const PEN_UPGRADE_TRIGGER_DELAY_MS = 2_000;
/**
 * Moving to the direct session ends the relay one, and a request still waiting for its reply there fails although the
 * host may have run it (a command reads as not sent). A probe whose direct session is ready therefore hands over only
 * while the relay session waits for no reply, checked every PEN_UPGRADE_IDLE_POLL_MS for up to this long; a relay
 * session still busy then keeps the lease, and the probe runs again at the same schedule step. Busy twice in a row at
 * one step moves on to the next step: a session that is never idle (a subscription still waiting for its first frame
 * counts as a pending reply) otherwise dialed a second session and polled its idleness every half minute for good.
 */
export const PEN_UPGRADE_IDLE_WAIT_MS = 10_000;
const PEN_UPGRADE_IDLE_POLL_MS = 100;
/**
 * Each probe delay moves by up to this share either way, so the leases of several machines (and many phones after one
 * network event) do not dial in step and keep the radio awake longer than one dial needs.
 */
export const PEN_UPGRADE_JITTER = 0.2;
/** How long a session's path may take to read; a path still unknown counts as neither direct nor relay. */
const PEN_PATH_READ_TIMEOUT = "2 seconds";

/** A replacement session that won a resume race, with the scope that owns its socket. */
export interface AdoptableReplacement {
  readonly connection: ConnectionDriver.RouteConnection;
  readonly scope: Scope.Closeable;
  /** The supervisor's path-event count this socket was proven fresh against (it dialed or answered after it). */
  readonly confirmedPathEvents?: number;
}

type ResumeRaceOutcome = "kept" | "replaced" | "dead" | "closing";
type UpgradeOutcome = "upgraded" | "not-better" | "failed" | "busy";
type ProbeResult = "answered" | "failed" | "silent";
/**
 * Set inside the uninterruptible handover itself. An interrupt that lands right after it ends the race or upgrade as
 * interrupted although its socket was handed over; whoever stopped it reads this instead of the lost result.
 */
interface Handoff {
  handedOff: boolean;
}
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
  Lease extends ConnectionDriver.EnvironmentConnectionLease & { readonly confirmedPathEvents?: number },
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
  /**
   * Path events (network back online, the network-changed wakeup) the supervisor counted as they were signalled, so a
   * count survives the queue between one lease and the next.
   */
  readonly pathEvents?: Effect.Effect<number>;
  /** Last wake-probe answer time (ms) by path kind, kept by the supervisor across leases. */
  readonly probeAnswerTimes?: Ref.Ref<ReadonlyMap<string, number>>;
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
    probeAnswerTimes,
    pathEvents,
  } = input;
  const isPenTarget = target._tag === "Goat2PenConnectionTarget";
  const readPenPath = (connection: ConnectionDriver.RouteConnection) =>
    connection.penPath === undefined
      ? Effect.succeed(null)
      : connection.penPath.pipe(
          Effect.timeoutOption(PEN_PATH_READ_TIMEOUT),
          Effect.map((path) => Option.getOrNull(path)),
        );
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
  /**
   * A wake race (foreground return, network change) waits for a silent old socket on its own at most
   * RESUME_SILENT_CUTOVER_MS from the race's start: after a suspension it is usually dead, and a replacement that
   * failed (or could not be dialed) must not leave the lease waiting out the route's probe budget. While a
   * replacement still dials, the old socket keeps its full budget, so a live but slow one can still win.
   */
  const wakeSilentCutover = Duration.millis(RESUME_SILENT_CUTOVER_MS);
  /** Notes a candidate session's close from now on (its ready stays a success after it closed). */
  const watchClose = (connection: ConnectionDriver.RouteConnection, scope: Scope.Scope) =>
    Effect.gen(function* () {
      const closed = yield* Ref.make(false);
      yield* Effect.forkIn(connection.session.closed.pipe(Effect.exit, Effect.andThen(Ref.set(closed, true))), scope);
      // Let the watcher run once: a session that closed already is seen as closed at once.
      yield* Effect.yieldNow;
      return closed;
    });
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
    silentCutover?: Duration.Duration,
    networkSignals?: Effect.Effect<number>,
    pathKind?: string,
    handoff: Handoff = { handedOff: false },
  ) {
    const settle = (result: ProbeResult): ResumeRaceOutcome =>
      result === "answered" ? "kept" : result === "failed" ? "closing" : "dead";
    const startedAt = yield* Clock.monotonicTimeNanos;
    const framesAtStart = silentCutover === undefined ? undefined : yield* lease.session.inboundFrames;
    const learned =
      silentCutover === undefined || pathKind === undefined || probeAnswerTimes === undefined
        ? undefined
        : (yield* Ref.get(probeAnswerTimes)).get(pathKind);
    const oldProbe = yield* Effect.forkChild(
      lease.session.probe.pipe(
        Effect.exit,
        Effect.timeoutOption(loopbackBudget(loopback, probeTimeout)),
        Effect.flatMap((exit) =>
          Effect.gen(function* () {
            if (Option.isNone(exit)) return "silent" as ProbeResult;
            if (Exit.isFailure(exit.value)) return "failed" as ProbeResult;
            if (pathKind !== undefined && probeAnswerTimes !== undefined) {
              const answeredMs = Number((yield* Clock.monotonicTimeNanos) - startedAt) / 1_000_000;
              yield* Ref.update(probeAnswerTimes, (times) => new Map(times).set(pathKind, answeredMs));
            }
            return "answered" as ProbeResult;
          }),
        ),
      ),
    );
    const grace = Duration.millis(
      Math.min(RESUME_PROBE_GRACE_MAX_MS, Math.max(RESUME_PROBE_GRACE_MS, Math.ceil(2 * (learned ?? 0)))),
    );
    let early = yield* Fiber.join(oldProbe).pipe(Effect.timeoutOption(grace));
    // A wake race: frames the old socket received since the race began show its receive path works (a streamed
    // answer queues the probe's reply behind its frames). While they keep arriving the dial waits one grace step at a
    // time, never past the wake cutover from the race's start; the probe still decides, on its own deadline.
    if (framesAtStart !== undefined && silentCutover !== undefined) {
      const cutoverNanos = Duration.toNanosUnsafe(silentCutover);
      const graceNanos = Duration.toNanosUnsafe(grace);
      let seen = framesAtStart;
      while (Option.isNone(early)) {
        const frames = yield* lease.session.inboundFrames;
        const elapsed = (yield* Clock.monotonicTimeNanos) - startedAt;
        if (frames === seen || elapsed + graceNanos > cutoverNanos) break;
        seen = frames;
        early = yield* Fiber.join(oldProbe).pipe(Effect.timeoutOption(grace));
      }
    }
    if (Option.isSome(early)) return settle(early.value);
    /** The old probe's result, waited for no longer than the wake cutover (counted from the race's start). */
    const joinOldAlone = Effect.gen(function* () {
      if (silentCutover === undefined) return yield* Fiber.join(oldProbe);
      const elapsed = Duration.nanos((yield* Clock.monotonicTimeNanos) - startedAt);
      const remaining = Duration.max(Duration.subtract(silentCutover, elapsed), Duration.zero);
      const result = yield* Fiber.join(oldProbe).pipe(Effect.timeoutOption(remaining));
      return Option.getOrElse(result, (): ProbeResult => "silent");
    });
    const openReplacement = lease.openReplacement;
    if (
      openReplacement === undefined ||
      adoptReplacement === undefined ||
      (yield* currentNetwork) === "offline"
    ) {
      return settle(yield* joinOldAlone);
    }
    let handedOff = false;
    return yield* Effect.acquireUseRelease(
      Scope.make(),
      (scope) =>
        Effect.gen(function* () {
          const dialSignals = networkSignals === undefined ? undefined : yield* networkSignals;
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
              const closed = yield* watchClose(connection, scope);
              // A path event after this dial began: its socket may ride the path that moved (or a tunnel the move
              // evicted). It takes over only once it answers a probe sent after the latest path event; a later event
              // during that probe needs another one, all within one cutover from the first confirmation.
              let confirmedAt = dialSignals;
              if (networkSignals !== undefined && confirmedAt !== undefined) {
                const confirmBy =
                  (yield* Clock.monotonicTimeNanos) +
                  Duration.toNanosUnsafe(loopbackBudget(loopback, silentCutover ?? probeTimeout));
                for (;;) {
                  const sentAt = yield* networkSignals;
                  if (sentAt === confirmedAt) break;
                  const remaining = confirmBy - (yield* Clock.monotonicTimeNanos);
                  const fresh =
                    remaining <= 0n
                      ? Option.none()
                      : yield* connection.session.probe.pipe(Effect.exit, Effect.timeoutOption(Duration.nanos(remaining)));
                  if (Option.isNone(fresh) || Exit.isFailure(fresh.value)) {
                    return settle(oldResult ?? (yield* joinOldAlone));
                  }
                  confirmedAt = sentAt;
                }
              }
              if (yield* Ref.get(closed)) return settle(oldResult ?? (yield* joinOldAlone));
              yield* Fiber.interrupt(oldProbe);
              const handed = yield* Effect.uninterruptible(
                Effect.gen(function* () {
                  // A path event while the old probe stopped makes the confirmation stale; a close makes the socket useless.
                  if (yield* Ref.get(closed)) return false;
                  if (networkSignals !== undefined && confirmedAt !== undefined && (yield* networkSignals) !== confirmedAt) {
                    return false;
                  }
                  handedOff = true;
                  handoff.handedOff = true;
                  yield* adoptReplacement({
                    connection,
                    scope,
                    ...(confirmedAt === undefined ? {} : { confirmedPathEvents: confirmedAt }),
                  });
                  return true;
                }),
              );
              if (!handed) return "dead" as ResumeRaceOutcome;
              return "replaced" as ResumeRaceOutcome;
            }
            // The same machine and phone identity back both sockets. An explicit refusal on
            // the new path ends the old lease too. A timeout or a restart proves no such thing.
            const failure = Option.getOrUndefined(Exit.findErrorOption(event.exit));
            if (isPenTarget && failure?._tag === "ConnectionBlockedError" && isHostCredentialRefusal(failure)) {
              return yield* Effect.fail(failure);
            }
            return settle(oldResult ?? (yield* joinOldAlone));
          }
        }),
      (scope, exit) => (handedOff ? Effect.void : Scope.close(scope, exit)),
    );
  });
  /**
   * One upgrade dial beside the relay session. "upgraded": the new session authenticated on a direct
   * path and is handed over for adoption (the relay session closes with its lease); "not-better" or
   * "failed": the new session, if any, closed here; "busy": it was direct, but the relay session kept
   * waiting for a reply (PEN_UPGRADE_IDLE_WAIT_MS), so it closed here too.
   */
  const upgradeProbe = Effect.fnUntraced(function* (
    openUpgrade: NonNullable<ConnectionDriver.RouteConnection["openUpgrade"]>,
    adopt: NonNullable<typeof adoptReplacement>,
    awaitingReply: Effect.Effect<boolean> | undefined,
    handoff: Handoff,
    networkSignals: Effect.Effect<number>,
  ) {
    let handedOff = false;
    return yield* Effect.acquireUseRelease(
      Scope.make(),
      (scope) =>
        Effect.gen(function* () {
          const opened = yield* openUpgrade.pipe(
            Scope.provide(scope),
            Effect.timeout(REPLACEMENT_OPEN_TIMEOUT),
            Effect.exit,
          );
          if (Exit.isFailure(opened)) {
            const failure = Option.getOrUndefined(Exit.findErrorOption(opened));
            if (isPenTarget && failure?._tag === "ConnectionBlockedError" && isHostCredentialRefusal(failure)) {
              return yield* Effect.fail(failure);
            }
            return "failed" as UpgradeOutcome;
          }
          const connection = opened.value;
          // The upgrade dial is fresh against the path events counted when it connected.
          const dialSignals = yield* networkSignals;
          const path = yield* readPenPath(connection);
          // Only a path read as relay says this network offers no direct route; an unknown one is a failed probe.
          if (path !== "direct") return (path === "relay" ? "not-better" : "failed") as UpgradeOutcome;
          const closed = yield* watchClose(connection, scope);
          // The idle check and the handover run as one step, so no request starts on the relay session between them.
          const handOverIfIdle = Effect.uninterruptible(
            Effect.gen(function* () {
              if (yield* Ref.get(closed)) return false;
              if (awaitingReply !== undefined && (yield* awaitingReply)) return false;
              handedOff = true;
              handoff.handedOff = true;
              yield* adopt({ connection, scope, confirmedPathEvents: dialSignals });
              return true;
            }),
          );
          const waitForIdle = Effect.gen(function* () {
            for (let waited = 0; ; waited += PEN_UPGRADE_IDLE_POLL_MS) {
              if (yield* handOverIfIdle) return "upgraded" as UpgradeOutcome;
              if (yield* Ref.get(closed)) return "failed" as UpgradeOutcome;
              if (waited >= PEN_UPGRADE_IDLE_WAIT_MS) return "busy" as UpgradeOutcome;
              yield* Effect.sleep(Duration.millis(PEN_UPGRADE_IDLE_POLL_MS));
            }
          });
          // The direct session can close while it waits for the relay one to go idle (its ready stays a success):
          // one that closed is never handed over.
          const outcome = yield* Effect.raceFirst(
            waitForIdle,
            connection.session.closed.pipe(Effect.exit, Effect.as("failed" as UpgradeOutcome)),
          );
          // A close that lands as the handover runs loses to it: the session was handed over, and its own close
          // event ends the lease that adopts it.
          return handedOff ? ("upgraded" as UpgradeOutcome) : outcome;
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
        Stream.runForEach(() =>
          Effect.flatMap(isActiveSocket, (active) => (active ? requestBetterRouteCheck(lease) : Effect.void)),
        ),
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
            // In the background (not active) nothing is checked: the foreground wakeup probes the socket itself.
            if (!(yield* awaitingReply) || !(yield* isActiveSocket)) {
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
    const penPath = isPenTarget ? yield* readPenPath(lease) : null;
    // A Pen session the platform reports direct is a LAN (or tailnet) path: a silent one is given up
    // as fast as on any LAN route instead of after the relay's 15 s.
    const routeKind: ConnectionRouteKind | undefined =
      penPath === "direct" ? "lan" : route === undefined ? undefined : connectionRouteKind(route);
    const unansweredProbeTimeout: Duration.Input =
      routeKind === "loopback" || routeKind === "lan" ? "3 seconds" : "15 seconds";
    let probe: Fiber.Fiber<Exit.Exit<void, unknown>> | undefined;
    // Started by `NetworkChanged offline` and kept apart from `probe`, so a focus or resume probe
    // arriving meanwhile cannot cancel it. If the socket stays silent while the device still
    // reports offline, the lease ends instead of showing connected until the silence watchdog.
    let offlineProbe: Fiber.Fiber<ProbeResult> | undefined;
    let retryOnOfflineSilence = false;
    const startOfflineProbe = Effect.gen(function* () {
      retryOnOfflineSilence = false;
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
    let race: Fiber.Fiber<ResumeRaceOutcome, ConnectionBlockedError> | undefined;
    /** The race in flight was started by a wake (foreground return, network change), not by an unanswered request. */
    let raceIsWake = false;
    /** The race in flight was started by a path event (network back online, or the network-changed wakeup). */
    let raceFromNetwork = false;
    /** The probe budget of the race in flight, for a race restarted in its place. */
    let raceTimeout: Duration.Input = "15 seconds";
    /**
     * Path events this lease has seen. A race remembers the count it started at: a later event means its evidence
     * (an answer, a dial) may predate the latest move.
     */
    let localSignals = 0;
    let raceStartSignals = 0;
    const readNetworkSignals = pathEvents ?? Effect.sync(() => localSignals);
    /** Armed by the first path event a path-started race outlives; never moved by later ones. */
    let raceRestart: Fiber.Fiber<void> | undefined;
    let raceHandoff: Handoff = { handedOff: false };
    let upgradeHandoff: Handoff = { handedOff: false };
    const stopRaceRestart = Effect.gen(function* () {
      if (raceRestart === undefined) return;
      yield* Fiber.interrupt(raceRestart);
      raceRestart = undefined;
    });
    /** Stops the race in flight. True when it had already handed its replacement over: the lease ends. */
    const stopRace = Effect.gen(function* () {
      yield* stopRaceRestart;
      if (race === undefined) return false;
      const stopped = race;
      race = undefined;
      yield* Fiber.interrupt(stopped);
      const exit = yield* Fiber.await(stopped);
      // A replacement already handed off is adopted; one not handed off closed with the race's scope.
      return raceHandoff.handedOff || (Exit.isSuccess(exit) && exit.value === "replaced");
    });
    const openUpgrade = lease.openUpgrade;
    const upgradable = penPath === "relay" && openUpgrade !== undefined && adoptReplacement !== undefined;
    const upgradeDue = yield* Queue.sliding<void>(1);
    const directCandidate = yield* Queue.sliding<void>(1);
    let upgradeStep = 0;
    /** The step whose last probe ended busy; a second busy probe there moves on to the next step. */
    let busyAtStep: number | undefined;
    /**
     * An upgrade probe landed on a relay again since the last path event or direct candidate: this path offers no
     * direct route, so a return to the foreground does not start the schedule over (a move sends its own path event).
     */
    let relayConfirmedOnPath = false;
    /** A direct candidate arrived while an upgrade dialed: that dial may predate it, so probe again soon. */
    let candidateDuringUpgrade = false;
    let upgradeTimer: Fiber.Fiber<void> | undefined;
    let upgrade: Fiber.Fiber<UpgradeOutcome, ConnectionBlockedError> | undefined;
    const scheduleUpgrade = (delayMs: number) =>
      Effect.gen(function* () {
        if (!upgradable) return;
        if (upgradeTimer !== undefined) yield* Fiber.interrupt(upgradeTimer);
        const jittered = Math.round(delayMs * (1 + PEN_UPGRADE_JITTER * (2 * (yield* Random.next) - 1)));
        upgradeTimer = yield* Effect.forkChild(
          Effect.sleep(Duration.millis(jittered)).pipe(Effect.andThen(Queue.offer(upgradeDue, undefined)), Effect.asVoid),
        );
      });
    /**
     * Stops the upgrade in flight before a resume race dials (one extra session at a time) or the
     * network drops. True when it had already handed its direct session over: the lease ends.
     */
    const stopUpgrade = Effect.gen(function* () {
      if (upgrade === undefined) return false;
      const stopped = upgrade;
      upgrade = undefined;
      yield* Fiber.interrupt(stopped);
      const exit = yield* Fiber.await(stopped);
      if (upgradeHandoff.handedOff || (Exit.isSuccess(exit) && exit.value === "upgraded")) return true;
      yield* scheduleUpgrade(PEN_UPGRADE_TRIGGER_DELAY_MS);
      return false;
    });
    if (upgradable) {
      yield* scheduleUpgrade(PEN_UPGRADE_SCHEDULE_MS[0]);
      if (lease.directCandidates !== undefined) {
        yield* lease.directCandidates.pipe(
          Stream.runForEach(() => Queue.offer(directCandidate, undefined)),
          Effect.forkScoped,
        );
      }
    }
    /** Starts a wake race on the current path. True when stopping an upgrade first ended the lease. */
    const startWakeRace = (timeout: Duration.Input, fromNetwork: boolean) =>
      Effect.gen(function* () {
        if (yield* stopUpgrade) return true;
        if (probe) {
          yield* Fiber.interrupt(probe);
          probe = undefined;
        }
        yield* Ref.set(probeUnanswered, true);
        raceHandoff = { handedOff: false };
        race = yield* Effect.forkChild(
          resumeRace(lease, timeout, wakeSilentCutover, readNetworkSignals, penPath ?? routeKind ?? "unknown", raceHandoff),
        );
        raceIsWake = true;
        raceFromNetwork = fromNetwork;
        raceTimeout = timeout;
        raceStartSignals = yield* readNetworkSignals;
        return false;
      });
    // A replacement adopted after a path event it was not confirmed against (the event landed during the handover,
    // between the last lease's final check and this monitor): check it on the current path now.
    if (
      isPenTarget &&
      lease.confirmedPathEvents !== undefined &&
      (yield* readNetworkSignals) !== lease.confirmedPathEvents &&
      (yield* isActiveSocket) &&
      (yield* currentNetwork) !== "offline"
    ) {
      const timeout = probeTimeoutFor({ _tag: "Wakeup", reason: "network-changed" }, routeKind) ?? "15 seconds";
      if (yield* startWakeRace(timeout, true)) return true;
    }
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
        (raceRestart ? Fiber.join(raceRestart) : Effect.never).pipe(Effect.as({ _tag: "RaceRestartDue" as const })),
        Queue.take(upgradeDue).pipe(Effect.as({ _tag: "UpgradeDue" as const })),
        Queue.take(directCandidate).pipe(Effect.as({ _tag: "DirectCandidate" as const })),
        (upgrade ? Fiber.join(upgrade) : Effect.never).pipe(
          Effect.map((outcome) => ({ _tag: "Upgrade" as const, outcome })),
        ),
      ]);
      if (event._tag === "Upgrade") {
        upgrade = undefined;
        // The direct session waits for the next attempt, which adopts it without a dial.
        if (event.outcome === "upgraded") return true;
        if (candidateDuringUpgrade) {
          candidateDuringUpgrade = false;
          upgradeStep = 0;
          busyAtStep = undefined;
          yield* scheduleUpgrade(PEN_UPGRADE_TRIGGER_DELAY_MS);
          continue;
        }
        if (event.outcome === "busy") {
          // A direct path answered; only the relay session's pending reply held the handover back: same step again,
          // once. Busy again there: the next step (the last one repeats), so a never-idle session stops dialing often.
          if (busyAtStep === upgradeStep) upgradeStep = Math.min(upgradeStep + 1, PEN_UPGRADE_SCHEDULE_MS.length - 1);
          busyAtStep = upgradeStep;
          const delay = PEN_UPGRADE_SCHEDULE_MS[upgradeStep];
          if (delay !== undefined) yield* scheduleUpgrade(delay);
          continue;
        }
        busyAtStep = undefined;
        upgradeStep += 1;
        if (event.outcome === "not-better") relayConfirmedOnPath = true;
        const delay = PEN_UPGRADE_SCHEDULE_MS[upgradeStep];
        if (delay !== undefined) yield* scheduleUpgrade(delay);
        continue;
      }
      if (event._tag === "DirectCandidate") {
        upgradeStep = 0;
        busyAtStep = undefined;
        relayConfirmedOnPath = false;
        if (upgrade === undefined) yield* scheduleUpgrade(PEN_UPGRADE_TRIGGER_DELAY_MS);
        else candidateDuringUpgrade = true;
        continue;
      }
      if (event._tag === "UpgradeDue") {
        upgradeTimer = undefined;
        if (upgrade !== undefined || openUpgrade === undefined || adoptReplacement === undefined) continue;
        // Offline: the network's return schedules it again. Not active: a return to the foreground does.
        if ((yield* currentNetwork) === "offline" || !(yield* isActiveSocket)) continue;
        if (race !== undefined) {
          yield* scheduleUpgrade(PEN_UPGRADE_TRIGGER_DELAY_MS);
          continue;
        }
        upgradeHandoff = { handedOff: false };
        upgrade = yield* Effect.forkChild(
          upgradeProbe(openUpgrade, adoptReplacement, lease.session.awaitingReply, upgradeHandoff, readNetworkSignals),
        );
        continue;
      }
      if (event._tag === "RaceRestartDue") {
        raceRestart = undefined;
        if (race === undefined || (yield* readNetworkSignals) === raceStartSignals) continue;
        if ((yield* currentNetwork) === "offline") continue;
        // A path-started race still unsettled the cutover after a later path event: its dial may hang on the path that
        // moved. Restart it on the current one.
        if (yield* stopRace) return true;
        if (yield* startWakeRace(raceTimeout, true)) return true;
        continue;
      }
      if (event._tag === "ResumeRace") {
        race = undefined;
        yield* stopRaceRestart;
        const moved = raceIsWake && (yield* readNetworkSignals) !== raceStartSignals;
        if (event.outcome === "kept") {
          // The answer may predate the latest path event: confirm with a probe sent now (the new race dials only if
          // the socket stays silent past the grace).
          if (moved && (yield* currentNetwork) !== "offline" && (yield* isActiveSocket)) {
            if (yield* startWakeRace(raceTimeout, true)) return true;
            continue;
          }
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
        // Only a long return that this probe consumed can override the offline report.
        // The next lease starts with a fresh probe and no such override.
        if ((yield* currentNetwork) === "offline" && (yield* isActiveSocket)) return retryOnOfflineSilence;
        continue;
      }
      if (event._tag === "RequestUnanswered") {
        if ((yield* currentNetwork) === "offline" || !(yield* isActiveSocket)) continue;
        if (isPenTarget) {
          // A pending request with no inbound frame: race one replacement beside the socket
          // after the 150 ms grace instead of waiting for the wire's silence watchdog.
          if (race === undefined) {
            if (yield* stopUpgrade) return true;
            if (probe) {
              yield* Fiber.interrupt(probe);
              probe = undefined;
            }
            yield* Ref.set(probeUnanswered, true);
            raceHandoff = { handedOff: false };
            race = yield* Effect.forkChild(
              resumeRace(lease, unansweredProbeTimeout, undefined, readNetworkSignals, undefined, raceHandoff),
            );
            raceIsWake = false;
            raceFromNetwork = false;
            raceStartSignals = yield* readNetworkSignals;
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
      const pathEvent =
        (next._tag === "NetworkChanged" && next.network === "online") ||
        (next._tag === "Wakeup" && next.reason === "network-changed");
      if (pathEvent && pathEvents === undefined) localSignals += 1;
      const active = yield* isActiveSocket;
      if (pathEvent) relayConfirmedOnPath = false;
      if (upgradable && upgrade === undefined) {
        if (
          (next._tag === "NetworkChanged" && next.network === "online") ||
          (next._tag === "Wakeup" && next.reason === "network-changed")
        ) {
          upgradeStep = 0;
          busyAtStep = undefined;
          yield* scheduleUpgrade(PEN_UPGRADE_TRIGGER_DELAY_MS);
        } else if (
          next._tag === "Wakeup" &&
          ConnectionWakeups.resetsRetryBackoff(next.reason) &&
          !relayConfirmedOnPath
        ) {
          upgradeStep = 0;
          busyAtStep = undefined;
          yield* scheduleUpgrade(PEN_UPGRADE_SCHEDULE_MS[0]);
        }
      }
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
        if (yield* stopUpgrade) return true;
        // A race dialing over the network that went away: stop it. Its release closes a
        // replacement that was not handed off yet; one already handed off is adopted.
        if (yield* stopRace) return true;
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
      // The platform may deliver this wake after tunnel eviction, while the offline check
      // is already running. Preserve its deadline and let an answering socket stay live.
      if (
        active && isPenTarget && next._tag === "Wakeup" &&
        next.reason === "application-active-long" && (yield* currentNetwork) === "offline"
      ) {
        if (offlineProbe === undefined) yield* startOfflineProbe;
        retryOnOfflineSilence = true;
        continue;
      }
      // While the offline probe runs, a second in-band probe would only be ignored.
      const timeout =
        active && offlineProbe === undefined ? probeTimeoutFor(next, routeKind) : undefined;
      if (active && startsResumeRace(next) && (yield* currentNetwork) !== "offline") {
        const networkMoved = pathEvent;
        if (race !== undefined && networkMoved && raceIsWake && raceFromNetwork) {
          // A further path event during a race a path event started: the same move reported again (network back
          // online, then the wakeup sent once the tunnel eviction settled; a debounced re-read), or a second move.
          // Keep the race's dial; arm one restart for a race still unsettled RESUME_SILENT_CUTOVER_MS after the
          // first such event (later events never move it). An answer or a dial older than the newest event must
          // prove itself with a fresh probe before it settles the race.
          if (raceRestart === undefined) {
            raceRestart = yield* Effect.forkChild(Effect.sleep(wakeSilentCutover));
          }
          continue;
        }
        // A race already dialing may be dialing the path that just went away (a roam while the phone slept: the
        // foreground return starts the race, the network change lands a moment later), or be a request race without
        // the wake cutover. Restart it on the current path instead of waiting out its replacement's open timeout.
        if (race !== undefined && (networkMoved || !raceIsWake)) {
          if (yield* stopRace) return true;
        }
        if (race === undefined && (yield* startWakeRace(timeout ?? "15 seconds", networkMoved))) return true;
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
