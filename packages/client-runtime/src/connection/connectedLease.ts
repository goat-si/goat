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
 * session still busy then keeps the lease, and the probe runs again at the same schedule step.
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
}

type ResumeRaceOutcome = "kept" | "replaced" | "dead" | "closing";
type UpgradeOutcome = "upgraded" | "not-better" | "failed" | "busy";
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
  ) {
    const settle = (result: ProbeResult): ResumeRaceOutcome =>
      result === "answered" ? "kept" : result === "failed" ? "closing" : "dead";
    const startedAt = yield* Clock.monotonicTimeNanos;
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
          if (Exit.isFailure(opened)) return "failed" as UpgradeOutcome;
          const connection = opened.value;
          if ((yield* readPenPath(connection)) !== "direct") return "not-better" as UpgradeOutcome;
          // The idle check and the handover run as one step, so no request starts on the relay session between them.
          const handOverIfIdle = Effect.uninterruptible(
            Effect.gen(function* () {
              if (awaitingReply !== undefined && (yield* awaitingReply)) return false;
              handedOff = true;
              yield* adopt({ connection, scope });
              return true;
            }),
          );
          for (let waited = 0; ; waited += PEN_UPGRADE_IDLE_POLL_MS) {
            if (yield* handOverIfIdle) return "upgraded" as UpgradeOutcome;
            if (waited >= PEN_UPGRADE_IDLE_WAIT_MS) return "busy" as UpgradeOutcome;
            yield* Effect.sleep(Duration.millis(PEN_UPGRADE_IDLE_POLL_MS));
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
    /** The race in flight was started by a wake (foreground return, network change), not by an unanswered request. */
    let raceIsWake = false;
    const openUpgrade = lease.openUpgrade;
    const upgradable = penPath === "relay" && openUpgrade !== undefined && adoptReplacement !== undefined;
    const upgradeDue = yield* Queue.sliding<void>(1);
    const directCandidate = yield* Queue.sliding<void>(1);
    let upgradeStep = 0;
    /** A direct candidate arrived while an upgrade dialed: that dial may predate it, so probe again soon. */
    let candidateDuringUpgrade = false;
    let upgradeTimer: Fiber.Fiber<void> | undefined;
    let upgrade: Fiber.Fiber<UpgradeOutcome> | undefined;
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
      if (Exit.isSuccess(exit) && exit.value === "upgraded") return true;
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
          yield* scheduleUpgrade(PEN_UPGRADE_TRIGGER_DELAY_MS);
          continue;
        }
        if (event.outcome === "busy") {
          // A direct path answered; only the relay session's pending reply held the handover back: same step again.
          const delay = PEN_UPGRADE_SCHEDULE_MS[upgradeStep];
          if (delay !== undefined) yield* scheduleUpgrade(delay);
          continue;
        }
        upgradeStep += 1;
        const delay = PEN_UPGRADE_SCHEDULE_MS[upgradeStep];
        if (delay !== undefined) yield* scheduleUpgrade(delay);
        continue;
      }
      if (event._tag === "DirectCandidate") {
        upgradeStep = 0;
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
        upgrade = yield* Effect.forkChild(upgradeProbe(openUpgrade, adoptReplacement, lease.session.awaitingReply));
        continue;
      }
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
            if (yield* stopUpgrade) return true;
            if (probe) {
              yield* Fiber.interrupt(probe);
              probe = undefined;
            }
            yield* Ref.set(probeUnanswered, true);
            race = yield* Effect.forkChild(resumeRace(lease, unansweredProbeTimeout));
            raceIsWake = false;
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
      if (upgradable && upgrade === undefined) {
        if (
          (next._tag === "NetworkChanged" && next.network === "online") ||
          (next._tag === "Wakeup" && next.reason === "network-changed")
        ) {
          upgradeStep = 0;
          yield* scheduleUpgrade(PEN_UPGRADE_TRIGGER_DELAY_MS);
        } else if (next._tag === "Wakeup" && ConnectionWakeups.resetsRetryBackoff(next.reason)) {
          upgradeStep = 0;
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
        // A race already dialing may be dialing the path that just went away (a roam while the phone slept: the
        // foreground return starts the race, the network change lands a moment later), or be a request race without
        // the wake cutover. Restart it on the current path instead of waiting out its replacement's open timeout.
        const networkMoved =
          (next._tag === "NetworkChanged" && next.network === "online") ||
          (next._tag === "Wakeup" && next.reason === "network-changed");
        if (race !== undefined && (networkMoved || !raceIsWake)) {
          const stopped = race;
          race = undefined;
          yield* Fiber.interrupt(stopped);
          const exit = yield* Fiber.await(stopped);
          // A replacement already handed off is adopted; one not handed off closed with the race's scope.
          if (Exit.isSuccess(exit) && exit.value === "replaced") return true;
        }
        if (race === undefined) {
          if (yield* stopUpgrade) return true;
          if (probe) {
            yield* Fiber.interrupt(probe);
            probe = undefined;
          }
          yield* Ref.set(probeUnanswered, true);
          race = yield* Effect.forkChild(resumeRace(lease, timeout ?? "15 seconds", wakeSilentCutover));
          raceIsWake = true;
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
