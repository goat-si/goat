import {
  availableState,
  offlineState,
  connectingState,
  mergeRefusedRoutes,
  supervisorStatesEqual,
  type SupervisorIntent,
} from "./supervisorState.ts";
import { exitUnlessInterrupted } from "./exitUnlessInterrupted.ts";
import type { EstablishmentProgress, SetupPreparation } from "./establishmentProgress.ts";
import { makeConnectedLeaseMonitor, type AdoptableReplacement } from "./connectedLease.ts";
import type { DesktopSshPreparationProgress } from "@goat2/contracts";
import { withLocalTracing, withRelayClientTracing } from "@goat2/shared/relayTracing";
import * as Cause from "effect/Cause";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Random from "effect/Random";
import * as Ref from "effect/Ref";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as Tracer from "effect/Tracer";

import type { ConnectionCatalogEntry, ConnectionRoute } from "./catalog.ts";
import * as Connectivity from "./connectivity.ts";
import * as ConnectionDriver from "./driver.ts";
import { isHostCredentialRefusal } from "./errors.ts";
import {
  type ConnectionAttemptError,
  type ConnectionFailure,
  type ConnectionFailureOrigin,
  type ConnectionSshPreparation,
  type ConnectionSshRuntimeReady,
  type ConnectionTarget,
  ConnectionTransientError,
  type NetworkStatus,
  NO_REFUSED_ROUTES,
  type PreparedConnection,
  type SupervisorConnectionState,
} from "./model.ts";
import * as RpcSession from "../rpc/session.ts";
import { applyPenSession, retirePenSession } from "../goat2/session.ts";
import { safeErrorLogAttributes } from "../errors/safeLog.ts";
import { NETWORK_BLOCKING_HINT } from "../errors/network.ts";
import * as ConnectionWakeups from "./wakeups.ts";
import { isLoopbackEntry, loopbackBudgetMs, retryDelayMs } from "./loopbackHost.ts";
import { fullJitterBackoffMs } from "./reconnectBackoff.ts";
import { admitAtOnce, type EstablishmentSlot } from "./establishmentGate.ts";
import { SYNCHRONIZATION_TIMEOUT } from "./synchronization.ts";
import {
  connectionRouteId,
  connectionRouteKind,
  connectionRoutes,
  entryWithRoutes,
  insertRoute,
  usableRoutes,
  type ReportedEndpoint,
} from "./routes.ts";

export { observePenSocket, type PenSessionObserver } from "../goat2/session.ts";

let supervisorInstanceSequence = 0;

const SETUP_TIMEOUT_FLOOR_MS = 15_000;
const SETUP_TIMEOUT_CAP_MS = 45_000;
const SSH_PREPARATION_TIMEOUT_MS = 900_000;
const SETUP_SAMPLE_COUNT = 5;
const SETUP_HEADROOM = 1.5;
const BACKOFF_RESET_AFTER_MS = 30_000;
const WAKE_RETRY_WINDOW_MS = 30_000;
const WAKE_RETRY_DELAY_MS = 2_000;
const LOCAL_PROXY_RECHECK_MS = 60_000;
// A better route that answered the check but then failed to connect is not
// tried again for this long, so a flaky LAN cannot bounce the connection.
const BETTER_ROUTE_COOLDOWN_MS = 300_000;

type ConnectedLease = ConnectionDriver.EnvironmentConnectionLease & {
  readonly activeRoute: ConnectionRoute | undefined;
  readonly generation: number;
  /** An adopted replacement: the path-event count it was proven fresh against. */
  readonly confirmedPathEvents?: number;
};

export type SupervisorSignal =
  | { readonly _tag: "ConnectRequested" }
  | { readonly _tag: "DisconnectRequested" }
  | { readonly _tag: "RetryRequested" }
  | { readonly _tag: "NetworkChanged"; readonly network: NetworkStatus }
  | { readonly _tag: "Wakeup"; readonly reason: ConnectionWakeups.ConnectionWakeup }
  | { readonly _tag: "BetterRouteAvailable"; readonly routeId: string };

type QueuedSupervisorSignal = SupervisorSignal & { readonly attemptSequence: number };

interface PendingRetryTrace {
  readonly previousAttempt: Tracer.Span;
  readonly failureCount: number;
  readonly delayMs: number;
  readonly reason: ConnectionFailure["reason"];
}

interface TracedAttemptFailure {
  readonly error: ConnectionAttemptError;
  readonly attemptSpan: Option.Option<Tracer.Span>;
}

type AttemptOutcome =
  | {
      readonly _tag: "Interrupted";
      readonly established: boolean;
      readonly stable: boolean;
      readonly resetRetry: boolean;
    }
  | {
      readonly _tag: "Failure";
      readonly established: boolean;
      readonly stable: boolean;
      readonly failure: TracedAttemptFailure & { readonly error: ConnectionFailure };
      readonly slowSetupTimeout?: SetupPreparation;
      readonly failureOrigin?: ConnectionFailureOrigin;
    };

type EstablishmentEvent =
  | {
      readonly _tag: "Completed";
      readonly exit: Exit.Exit<
        {
          readonly attemptSpan: Option.Option<Tracer.Span>;
          readonly lease: ConnectionDriver.EnvironmentConnectionLease;
        },
        TracedAttemptFailure
      >;
    }
  | { readonly _tag: "Interrupted"; readonly resetRetry: boolean }
  | { readonly _tag: "TimedOut"; readonly sshPreparationTimedOut: boolean };

export interface EnvironmentSupervisorOptions {
  readonly initiallyDesired?: boolean;
  /** Queues each connection setup for a shared slot; without one, setups start at once. */
  readonly establishmentSlot?: EstablishmentSlot | undefined;
  /** Uses Full Jitter reconnect backoff (`random(0, min(30_000, 300 * 2^n))`) for remote targets. */
  readonly useFullJitterReconnectBackoff?: boolean;
  readonly learnRoutes?: (input: {
    readonly activeRoute: ConnectionRoute;
    readonly reported: ReadonlyArray<ReportedEndpoint>;
  }) => Effect.Effect<Option.Option<ConnectionCatalogEntry>>;
}

export { retryDelayMs };

function annotateTarget(target: ConnectionTarget) {
  return Effect.annotateCurrentSpan({
    "environment.id": target.environmentId,
    "environment.label": target.label,
    "environment.target.kind": target._tag,
  });
}

function failureFromExit<A>(
  target: ConnectionTarget,
  exit: Exit.Exit<A, TracedAttemptFailure>,
  established: boolean,
  stable: boolean,
): AttemptOutcome {
  if (Exit.isSuccess(exit) || Cause.hasInterruptsOnly(exit.cause)) {
    return { _tag: "Interrupted", established, stable, resetRetry: false };
  }
  const typedFailure = exit.cause.reasons.find(Cause.isFailReason);
  if (typedFailure) {
    if (typedFailure.error.error._tag === "ConnectionAttemptSuperseded") {
      return { _tag: "Interrupted", established, stable, resetRetry: false };
    }
    return {
      _tag: "Failure",
      established,
      stable,
      failure: { ...typedFailure.error, error: typedFailure.error.error },
    };
  }
  return {
    _tag: "Failure",
    established,
    stable,
    failure: {
      error: new ConnectionTransientError({
        reason: "transport",
        detail: `${target.label} connection failed unexpectedly.`,
      }),
      attemptSpan: Option.none(),
    },
  };
}

export class EnvironmentSupervisor extends Context.Service<
  EnvironmentSupervisor,
  {
    readonly target: ConnectionTarget;
    readonly state: SubscriptionRef.SubscriptionRef<SupervisorConnectionState>;
    readonly session: SubscriptionRef.SubscriptionRef<Option.Option<RpcSession.RpcSession>>;
    readonly prepared: SubscriptionRef.SubscriptionRef<Option.Option<PreparedConnection>>;
    readonly connect: Effect.Effect<void>;
    readonly disconnect: Effect.Effect<void>;
    readonly retryNow: Effect.Effect<void>;
    /** Updates the supervisor's route entry in-place without tearing down an active connection. */
    readonly updateEntry?: (entry: ConnectionCatalogEntry) => Effect.Effect<void>;
  }
>()("@goat/client-runtime/connection/supervisor/EnvironmentSupervisor") {}

export const make = Effect.fn("EnvironmentSupervisor.make")(function* (
  entry: ConnectionCatalogEntry,
  options?: EnvironmentSupervisorOptions,
): Effect.fn.Return<
  EnvironmentSupervisor["Service"],
  never,
  | Connectivity.Connectivity
  | ConnectionDriver.ConnectionDriver
  | Scope.Scope
  | ConnectionWakeups.ConnectionWakeups
> {
  const target = entry.target;
  const loopback = isLoopbackEntry(entry);
  const usesRelay = connectionRoutes(entry).some(
    (route) => route.target._tag === "RelayConnectionTarget",
  );
  const setupTimeoutDetail = `${target.label} did not respond during connection setup.${
    usesRelay ? ` ${NETWORK_BLOCKING_HINT}` : ""
  }`;
  yield* annotateTarget(target);

  const connectivity = yield* Connectivity.Connectivity;
  const driver = yield* ConnectionDriver.ConnectionDriver;
  const wakeups = yield* ConnectionWakeups.ConnectionWakeups;
  const targetNetwork = (network: NetworkStatus): NetworkStatus =>
    network === "offline" && target._tag === "PrimaryConnectionTarget" ? "unknown" : network;
  const initialNetwork = yield* connectivity.status;
  const observedNetwork = yield* Ref.make(initialNetwork);
  const initialIntent: SupervisorIntent = {
    desired: options?.initiallyDesired ?? false,
    network: targetNetwork(initialNetwork),
  };
  const intent = yield* Ref.make(initialIntent);
  const attemptSequence = yield* Ref.make(0);
  const supervisorId = `${yield* Random.nextInt}:${yield* Random.nextInt}:${++supervisorInstanceSequence}`;
  const evidence = yield* Ref.make<{
    readonly failureOrigin?: ConnectionFailureOrigin;
    readonly sshPreparation?: ConnectionSshPreparation;
    readonly sshRuntimeReady?: ConnectionSshRuntimeReady;
  }>({});
  // Rejoining or retrying the same native operation cannot renew its lifetime.
  const preparations = new Map<
    string,
    { readonly operationId: string; readonly deadline?: bigint; readonly ended: boolean }
  >();
  const signals = yield* Queue.unbounded<QueuedSupervisorSignal>();
  const resetRetryState = yield* Ref.make(false);
  const probeUnanswered = yield* Ref.make(false);
  // Cancellation consumes its signal; suspension must still gate later queued requests.
  const suspended = yield* Ref.make(false);
  /** In the background (a "background" wakeup) until a foreground wakeup, connect or retry: no timer redials. */
  const backgrounded = yield* Ref.make(false);
  const wakeRetryUntil = yield* Ref.make(0n);
  const state = yield* SubscriptionRef.make<SupervisorConnectionState>(
    !initialIntent.desired
      ? availableState(initialIntent, 0)
      : initialIntent.network === "offline"
        ? offlineState(initialIntent, 0, 0, null)
        : connectingState(initialIntent, 0, 1, null),
  );
  const session = yield* SubscriptionRef.make<Option.Option<RpcSession.RpcSession>>(Option.none());
  const prepared = yield* SubscriptionRef.make<Option.Option<PreparedConnection>>(Option.none());
  // Learned routes arrive while a session is live, so the route list is read
  // fresh by each attempt and check instead of being fixed at creation.
  const currentEntry = yield* Ref.make(entry);
  const currentRoutes = Ref.get(currentEntry).pipe(Effect.map(connectionRoutes));
  const preferredRouteId = yield* Ref.make(Option.none<string>());
  const routeCooldowns = yield* Ref.make<ReadonlyMap<string, bigint>>(new Map());
  const setupSamples = yield* Ref.make<ReadonlyArray<number>>([]);
  const refusedRoutes = yield* Ref.make(NO_REFUSED_ROUTES);

  const attemptEntry = Effect.gen(function* () {
    const latest = yield* Ref.get(currentEntry);
    const routes = connectionRoutes(latest);
    const preferred = yield* Ref.getAndSet(preferredRouteId, Option.none());
    if (Option.isNone(preferred)) return latest;
    const route = routes.find(
      (candidate) => connectionRouteId(candidate.target) === preferred.value,
    );
    return route === undefined
      ? latest
      : entryWithRoutes(latest, [route, ...routes.filter((candidate) => candidate !== route)]);
  });

  // A Pen replacement session that won a resume race waits here for the next attempt.
  /** A held replacement notes its own close: one that closed is never published or adopted. */
  type HeldReplacement = AdoptableReplacement & { readonly closed: Ref.Ref<boolean> };
  const heldReplacement = yield* Ref.make(Option.none<HeldReplacement>());
  const closeHeld = (held: Option.Option<HeldReplacement>) =>
    Option.isSome(held) ? Scope.close(held.value.scope, Exit.void) : Effect.void;
  const discardReplacement = Ref.getAndSet(heldReplacement, Option.none()).pipe(
    Effect.flatMap(closeHeld),
  );
  const adoptReplacement = (replacement: AdoptableReplacement) =>
    Effect.gen(function* () {
      const closed = yield* Ref.make(false);
      yield* Effect.forkIn(
        replacement.connection.session.closed.pipe(Effect.exit, Effect.andThen(Ref.set(closed, true))),
        replacement.scope,
      );
      yield* closeHeld(yield* Ref.getAndSet(heldReplacement, Option.some({ ...replacement, closed })));
    });
  /** A held replacement is still open and rides a route this machine can use (a route may be removed meanwhile). */
  const heldRouteUsable = (held: HeldReplacement) =>
    Effect.gen(function* () {
      // Let its close watcher run first: a socket that closed already reads as closed.
      yield* Effect.yieldNow;
      if (yield* Ref.get(held.closed)) return false;
      const routeId = connectionRouteId(held.connection.prepared.target);
      return usableRoutes(yield* Ref.get(currentEntry)).some((route) => connectionRouteId(route.target) === routeId);
    });
  /** Moves a held replacement into the attempt scope, so the attempt owns its socket from now. */
  const takeReplacement = Effect.uninterruptible(
    Effect.gen(function* () {
      const held = yield* Ref.getAndSet(heldReplacement, Option.none());
      if (Option.isNone(held)) return undefined;
      const { connection, scope } = held.value;
      if (!(yield* heldRouteUsable(held.value))) {
        yield* Scope.close(scope, Exit.void);
        return undefined;
      }
      yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
      return {
        lease: { ...connection, refusedRouteIds: [] } satisfies ConnectionDriver.EnvironmentConnectionLease,
        confirmedPathEvents: held.value.confirmedPathEvents,
      };
    }),
  );

  const learnRoutesFrom = Effect.fnUntraced(function* (
    learn: NonNullable<EnvironmentSupervisorOptions["learnRoutes"]>,
    lease: ConnectedLease,
  ) {
    const activeRoute = lease.activeRoute;
    if (activeRoute === undefined) return;
    yield* lease.session.subscribeServerConfig().pipe(
      Stream.filter((event) => event.type === "snapshot"),
      Stream.map((event) => event.config.directEndpoints),
      Stream.filter((reported) => reported !== undefined),
      Stream.changesWith((previous, next) => JSON.stringify(previous) === JSON.stringify(next)),
      Stream.runForEach((reported) =>
        Effect.gen(function* () {
          const updated = yield* learn({ activeRoute, reported });
          if (Option.isSome(updated)) {
            yield* Ref.set(currentEntry, updated.value);
            yield* requestBetterRouteCheck(lease);
          }
        }),
      ),
      Effect.ignoreCause({ log: true }),
    );
  });

  const routeIndex = (lease: ConnectedLease) =>
    currentRoutes.pipe(
      Effect.map((routes) => {
        const activeId = connectionRouteId(lease.prepared.target);
        const index = routes.findIndex((route) => connectionRouteId(route.target) === activeId);
        return index === -1 && lease.activeRoute !== undefined
          ? insertRoute(routes, lease.activeRoute).findIndex(
              (route) => connectionRouteId(route.target) === activeId,
            )
          : index;
      }),
    );

  const checkBetterRoutes = Effect.fnUntraced(function* (lease: ConnectedLease) {
    const latest = yield* Ref.get(currentEntry);
    const current = yield* routeIndex(lease);
    if (current <= 0) return;
    const now = yield* Clock.monotonicTimeNanos;
    const cooldowns = yield* Ref.get(routeCooldowns);
    const better = connectionRoutes(latest)
      .slice(0, current)
      .filter((route) => (cooldowns.get(connectionRouteId(route.target)) ?? 0n) <= now);
    const results = yield* Effect.forEach(
      better,
      (route: ConnectionRoute) => driver.preflight(latest, route),
      { concurrency: "unbounded" },
    );
    const live = yield* SubscriptionRef.get(session);
    if (Option.isNone(live) || live.value !== lease.session) return;
    const refused = better
      .filter((_route, position) => results[position] === "refused")
      .map((route) => connectionRouteId(route.target));
    if (refused.length > 0) {
      const known = yield* Ref.updateAndGet(refusedRoutes, (current) =>
        mergeRefusedRoutes(current, refused, () => true),
      );
      yield* SubscriptionRef.updateSome(state, (current) =>
        current.phase === "connected" &&
        current.generation === lease.generation &&
        current.refusedRouteIds !== known
          ? Option.some({ ...current, refusedRouteIds: known })
          : Option.none(),
      );
    }
    const index = results.findIndex((result) => result === "ready" || result === true);
    if (index === -1) return;
    yield* signal({
      _tag: "BetterRouteAvailable",
      routeId: connectionRouteId(better[index]!.target),
    });
  });

  const betterRouteChecks = yield* Queue.dropping<ConnectedLease>(1);
  const requestBetterRouteCheck = (lease: ConnectedLease) =>
    routeIndex(lease).pipe(
      Effect.flatMap((index) =>
        index > 0 ? Queue.offer(betterRouteChecks, lease).pipe(Effect.asVoid) : Effect.void,
      ),
    );

  // Publish the winner before retiring the previous observer. The old scope may
  // close later and must never clear a replacement or insert a disconnected gap.
  const publishSession = (next: RpcSession.RpcSession) =>
    SubscriptionRef.update(session, (current) => {
      if (Option.isSome(current) && current.value === next) return current;
      applyPenSession(next);
      if (Option.isSome(current)) retirePenSession(current.value);
      return Option.some(next);
    });
  // A supervisor that is not wanted, offline or suspended clears on every signal it wakes for, and a write of none
  // over none still notifies every subscriber of both refs: each ref is written only while it holds a value.
  const clearLease = Effect.gen(function* () {
    if (Option.isSome(yield* SubscriptionRef.get(session))) {
      yield* SubscriptionRef.update(session, (current) => {
        if (Option.isSome(current)) retirePenSession(current.value);
        return Option.none<RpcSession.RpcSession>();
      });
    }
    if (Option.isSome(yield* SubscriptionRef.get(prepared))) {
      yield* SubscriptionRef.set(prepared, Option.none());
    }
  });
  /** Set by an attempt whose lease ended for a held replacement: that attempt leaves its session published. */
  const handingOver = yield* Ref.make(false);
  const probeAnswerTimes = yield* Ref.make<ReadonlyMap<string, number>>(new Map());
  /**
   * Any other end of an attempt clears its session and closes a replacement still held (an old session's close that
   * beat the handover, an interruption): a held socket is adopted only through a committed handover.
   */
  const clearLeaseUnlessHandingOver = Ref.getAndSet(handingOver, false).pipe(
    Effect.flatMap((handing) => (handing ? Effect.void : Effect.andThen(discardReplacement, clearLease))),
  );

  const setState = Effect.fn("EnvironmentSupervisor.setState")(function* (
    next: SupervisorConnectionState,
  ) {
    const merged = { ...next, ...(yield* Ref.get(evidence)) };
    if (supervisorStatesEqual(yield* SubscriptionRef.get(state), merged)) return;
    yield* SubscriptionRef.set(state, merged);
  });

  /** Path events as they are signalled; the lease monitors read it, so none is lost between two leases. */
  const pathEvents = yield* Ref.make(0);
  const signal = Effect.fn("EnvironmentSupervisor.signal")(function* (next: SupervisorSignal) {
    if (
      (next._tag === "NetworkChanged" && next.network === "online") ||
      (next._tag === "Wakeup" && next.reason === "network-changed")
    ) {
      yield* Ref.update(pathEvents, (count) => count + 1);
    }
    if (
      next._tag === "ConnectRequested" ||
      next._tag === "RetryRequested" ||
      (next._tag === "NetworkChanged" && next.network === "online")
    ) {
      yield* Ref.set(suspended, false);
    }
    if (next._tag === "DisconnectRequested") {
      yield* Ref.set(wakeRetryUntil, 0n);
    }
    if (next._tag === "ConnectRequested" || next._tag === "RetryRequested") {
      yield* Ref.set(backgrounded, false);
    }
    if (next._tag === "Wakeup" && next.reason === "background") {
      yield* Ref.set(backgrounded, true);
      // Only the flag: a queued wakeup would end a retry wait and redial at once.
      return;
    }
    if (next._tag === "Wakeup" && ConnectionWakeups.resetsRetryBackoff(next.reason) && next.reason !== "network-changed") {
      yield* Ref.set(backgrounded, false);
    }
    if (next._tag === "Wakeup") {
      if (next.reason === "suspend") {
        yield* Ref.set(suspended, true);
      } else if (
        next.reason !== "credentials-changed" &&
        (next.reason !== "network-changed" || (yield* Ref.get(intent)).network === "online")
      ) {
        yield* Ref.set(suspended, false);
      }
      if (next.reason === "application-active-long" && (yield* Ref.get(intent)).desired) {
        yield* Ref.set(
          wakeRetryUntil,
          (yield* Clock.monotonicTimeNanos) + BigInt(WAKE_RETRY_WINDOW_MS) * 1_000_000n,
        );
      }
    }
    // A supervisor nobody wants has no attempt a wakeup could resume, and its loop would only clear and publish the
    // same available state again: the flags above are kept and the signal is not queued. Network changes still are,
    // since the available state shows the network.
    if (next._tag === "Wakeup" && !(yield* Ref.get(intent)).desired) return;
    // Delayed signals may target an attempt that their replacement already superseded.
    const targetedAttempt = yield* Ref.get(attemptSequence);
    yield* Queue.offer(signals, { ...next, attemptSequence: targetedAttempt });
  });

  const logManagedRelayAccountChange = Effect.logInfo(
    "Managed relay account changed; restarting the environment connection.",
  ).pipe(
    Effect.annotateLogs({
      "environment.id": target.environmentId,
      "environment.label": target.label,
    }),
  );

  const reportProgress = Effect.fn("EnvironmentSupervisor.reportProgress")(function* (
    attempt: number,
    generation: number,
    lastFailure: ConnectionFailure | null,
    attemptActive: Ref.Ref<boolean>,
    progress: ConnectionDriver.ConnectionDriverProgress,
  ) {
    if (!(yield* Ref.get(attemptActive)) || !(yield* Ref.get(intent)).desired) return;
    if ("prepared" in progress) {
      yield* SubscriptionRef.set(prepared, Option.some(progress.prepared));
    }
    const current = yield* SubscriptionRef.get(state);
    // A local dependency may still be down; a background check must not flash "connecting".
    if (
      current.phase === "blocked" &&
      current.lastFailure?._tag === "ConnectionBlockedError" &&
      current.lastFailure.localProxyUnavailable === true
    )
      return;
    yield* setState(
      connectingState(yield* Ref.get(intent), generation, attempt, lastFailure, progress.stage),
    );
  });

  const establishConnection = Effect.fnUntraced(function* (
    attempt: number,
    generation: number,
    lastFailure: ConnectionFailure | null,
    establishmentProgress: Ref.Ref<EstablishmentProgress>,
    attemptActive: Ref.Ref<boolean>,
  ) {
    const sequence = yield* Ref.get(attemptSequence);
    const terminalReports = new Map<string, DesktopSshPreparationProgress["outcome"]>();
    return yield* driver.connect(
      yield* attemptEntry,
      (progress) =>
        Effect.gen(function* () {
          if (!(yield* Ref.get(attemptActive)) || (yield* Ref.get(attemptSequence)) !== sequence)
            return;
          const now = yield* Clock.monotonicTimeNanos;
          const current = yield* Ref.get(establishmentProgress);
          const routeId =
            progress.stage === "preparing"
              ? progress.routeId
              : connectionRouteId(progress.prepared.target);
          const native = progress.stage === "preparing" ? progress.sshPreparation : undefined;
          const routeChanged = routeId !== undefined && routeId !== current.preparation.routeId;
          // Only the driver's plain route-start report can change routes. Late SSH callbacks cannot.
          if (
            routeChanged &&
            progress.stage === "preparing" &&
            (native !== undefined || progress.hostAnswered)
          )
            return;
          const recorded = routeId === undefined ? undefined : preparations.get(routeId);
          const preparation = recorded?.operationId === native?.operationId ? recorded : undefined;
          const terminal =
            native === undefined ? undefined : terminalReports.get(native.operationId);
          if (
            native !== undefined &&
            (native.phase !== null
              ? preparation?.ended === true || terminal !== undefined
              : terminal !== undefined &&
                !(
                  terminal === "ready" &&
                  recorded?.operationId === native.operationId &&
                  (native.outcome === "superseded" || native.outcome === "failed")
                ))
          )
            return;
          const identity =
            routeId === undefined ? undefined : { supervisorId, attemptId: sequence, routeId };
          let next: EstablishmentProgress = {
            ...current,
            stage: progress.stage,
            preparation: routeChanged
              ? { routeId, startedAt: current.pendingPreparations.get(routeId!) ?? now }
              : current.preparation,
            hostAnswered:
              (routeChanged ? false : current.hostAnswered) ||
              progress.stage !== "preparing" ||
              (progress.stage === "preparing" &&
                (progress.hostAnswered === true || native?.hostAnswered === true)),
            sshPreparation: routeChanged ? null : current.sshPreparation,
            synchronizedRoutes:
              current.synchronizedRoutes + (progress.stage === "synchronizing" ? 1 : 0),
          };
          const advanced =
            routeChanged ||
            (!current.hostAnswered && next.hostAnswered) ||
            (current.stage !== next.stage &&
              (next.stage === "opening" || next.stage === "synchronizing")) ||
            (next.stage === "synchronizing" &&
              routeId !== undefined &&
              !current.synchronizedRouteIds.has(routeId));
          next = {
            ...next,
            lastProgressAt: advanced ? now : current.lastProgressAt,
            synchronizedRouteIds:
              next.stage === "synchronizing" && routeId !== undefined
                ? new Set([...current.synchronizedRouteIds, routeId])
                : current.synchronizedRouteIds,
          };
          let visible = yield* Ref.get(evidence);
          if (routeChanged) {
            const { sshPreparation: _preparation, sshRuntimeReady: _ready, ...rest } = visible;
            visible = rest;
          }
          if (native !== undefined && identity !== undefined) {
            if (
              current.sshPreparation !== null &&
              current.sshPreparation.operationId !== native.operationId
            )
              return;
            if (native.phase !== null) {
              const candidate =
                now + BigInt(Math.min(SSH_PREPARATION_TIMEOUT_MS, native.remainingMs)) * 1_000_000n;
              const previous = preparation?.deadline;
              const deadline =
                previous === undefined || candidate < previous ? candidate : previous;
              preparations.set(identity.routeId, {
                operationId: native.operationId,
                deadline,
                ended: false,
              });
              next = {
                ...next,
                sshPreparation: {
                  operationId: native.operationId,
                  phase: native.phase,
                  hostAnswered: native.hostAnswered,
                  deadline,
                },
              };
              visible = {
                ...visible,
                sshPreparation: {
                  ...identity,
                  operationId: native.operationId,
                  phase: native.phase,
                  hostAnswered: native.hostAnswered,
                },
              };
            } else {
              terminalReports.set(native.operationId, native.outcome);
              preparations.set(identity.routeId, {
                ...preparation,
                operationId: native.operationId,
                ended: true,
              });
              const { sshPreparation: _preparation, sshRuntimeReady: _ready, ...rest } = visible;
              visible = rest;
              // Pairing and socket opening start with their ordinary allowance after installation ends.
              next = {
                ...next,
                sshPreparation: null,
                ...(terminal === undefined
                  ? {
                      lastProgressAt: now,
                      preparation: { routeId, startedAt: now },
                      setup: null,
                    }
                  : {}),
              };
              if (
                native.outcome === "ready" &&
                native.attachmentId !== undefined &&
                native.runtimeStatus !== undefined
              ) {
                visible = {
                  ...visible,
                  sshRuntimeReady: {
                    ...identity,
                    operationId: native.operationId,
                    attachmentId: native.attachmentId,
                    runtimeStatus: native.runtimeStatus,
                  },
                };
              }
            }
          }
          if (progress.stage !== "preparing") {
            const { sshPreparation: _preparation, ...rest } = visible;
            visible = rest;
            if (next.sshPreparation !== null) {
              if (routeId !== undefined) {
                preparations.set(routeId, {
                  operationId: next.sshPreparation.operationId,
                  deadline: next.sshPreparation.deadline,
                  ended: true,
                });
              }
              next = {
                ...next,
                sshPreparation: null,
                lastProgressAt: now,
                preparation: { routeId, startedAt: now },
              };
            }
          }
          if (progress.stage === "synchronizing") {
            next = {
              ...next,
              setup: {
                routeId: connectionRouteId(progress.prepared.target),
                elapsedMs: Number(now - next.preparation.startedAt) / 1_000_000,
              },
            };
          }
          yield* Ref.set(evidence, visible);
          yield* Ref.set(establishmentProgress, next);
          yield* Queue.offer(next.wake, undefined);
          yield* reportProgress(attempt, generation, lastFailure, attemptActive, progress);
        }),
      { supervisorId, attemptId: sequence },
    );
  });

  // Low-cardinality dimensions for time-to-connected dashboards; the error
  // detail stays in the span status, never in an attribute.
  const annotateAttemptOutcome = Effect.fnUntraced(function* (
    exit: Exit.Exit<ConnectionDriver.EnvironmentConnectionLease, ConnectionAttemptError>,
  ) {
    if (Exit.isSuccess(exit)) {
      const leaseTarget = exit.value.prepared.target;
      const route = (yield* currentRoutes).find(
        (candidate) => connectionRouteId(candidate.target) === connectionRouteId(leaseTarget),
      );
      return yield* Effect.annotateCurrentSpan({
        "connection.outcome": "connected",
        "connection.route": connectionRouteKind(
          route ?? { target: leaseTarget, profile: Option.none() },
        ),
      });
    }
    if (Cause.hasInterruptsOnly(exit.cause)) {
      return yield* Effect.annotateCurrentSpan("connection.outcome", "interrupted");
    }
    const failure = exit.cause.reasons.find(Cause.isFailReason)?.error;
    yield* Effect.annotateCurrentSpan({
      "connection.outcome": "failed",
      "connection.failure.tag": failure?._tag ?? "defect",
      "connection.failure.reason": failure?.reason ?? "defect",
    });
  });

  const traceRelayEstablishment = (
    effect: Effect.Effect<
      ConnectionDriver.EnvironmentConnectionLease,
      ConnectionAttemptError,
      Scope.Scope
    >,
    attempt: number,
    generation: number,
    pendingRetry: Option.Option<PendingRetryTrace>,
  ) => {
    // The span must end with the ConnectionAttemptError itself: the exporter
    // can only describe an Error-like failure, and a TracedAttemptFailure
    // wrapper reached it as "[object Object]". The wrapper is added outside.
    let attemptSpan = Option.none<Tracer.Span>();
    const traced = Effect.gen(function* () {
      attemptSpan = Option.some(yield* Effect.currentSpan.pipe(Effect.orDie));
      yield* Effect.annotateCurrentSpan({
        "environment.target.kind": target._tag,
        "connection.attempt": attempt,
        "connection.generation": generation,
        "connection.retry.failure_count": Option.match(pendingRetry, {
          onNone: () => 0,
          onSome: (retry) => retry.failureCount,
        }),
      });
      return yield* withLocalTracing(effect).pipe(Effect.onExit(annotateAttemptOutcome));
    }).pipe(Effect.withSpan("relay.connection.attempt", { root: true }));

    return Option.match(pendingRetry, {
      onNone: () => traced,
      onSome: (retry) =>
        traced.pipe(
          Effect.linkSpans(retry.previousAttempt, {
            "connection.retry.delay_ms": retry.delayMs,
            "connection.retry.reason": retry.reason,
          }),
        ),
    }).pipe(
      Effect.map((lease) => ({ attemptSpan, lease })),
      Effect.mapError((error): TracedAttemptFailure => ({ error, attemptSpan })),
      withRelayClientTracing,
    );
  };

  const establishTracedConnection = Effect.fnUntraced(function* (
    attempt: number,
    generation: number,
    lastFailure: ConnectionFailure | null,
    pendingRetry: Option.Option<PendingRetryTrace>,
    establishmentProgress: Ref.Ref<EstablishmentProgress>,
    attemptActive: Ref.Ref<boolean>,
  ) {
    if (usesRelay) {
      return yield* traceRelayEstablishment(
        establishConnection(attempt, generation, lastFailure, establishmentProgress, attemptActive),
        attempt,
        generation,
        pendingRetry,
      );
    }
    return yield* establishConnection(
      attempt,
      generation,
      lastFailure,
      establishmentProgress,
      attemptActive,
    ).pipe(
      Effect.map((lease) => ({
        attemptSpan: Option.none<Tracer.Span>(),
        lease,
      })),
      Effect.mapError((error): TracedAttemptFailure => ({
        error,
        attemptSpan: Option.none(),
      })),
    );
  });

  const waitForEstablishmentInterrupt = Effect.fnUntraced(function* (
    ignoreOffline: Ref.Ref<boolean>,
    sequence: number,
  ) {
    let deviceOffline = (yield* Ref.get(observedNetwork)) === "offline";
    for (;;) {
      const next = yield* Queue.take(signals);
      switch (next._tag) {
        case "DisconnectRequested":
          return false;
        case "RetryRequested":
          if (next.attemptSequence === sequence) {
            yield* Ref.set(resetRetryState, true);
            return false;
          }
          break;
        case "NetworkChanged":
          if (target._tag === "PrimaryConnectionTarget") {
            if (next.network === "offline") deviceOffline = true;
            else if (deviceOffline) return true;
          } else if (next.network === "offline" && !(yield* Ref.get(ignoreOffline))) {
            return false;
          }
          break;
        case "ConnectRequested":
        case "BetterRouteAvailable":
          break;
        case "Wakeup":
          if (next.reason === "suspend") return false;
          if (ConnectionWakeups.resetsRetryBackoff(next.reason)) {
            yield* Ref.set(resetRetryState, true);
          }
          if (next.reason === "application-active-long") {
            if (next.attemptSequence === sequence) return true;
            yield* Ref.set(ignoreOffline, true);
          }
          if (next.reason === "credentials-changed" && usesRelay) {
            yield* logManagedRelayAccountChange;
            return false;
          }
          break;
      }
    }
  });

  const isRelayLease = (lease: ConnectionDriver.EnvironmentConnectionLease) =>
    lease.prepared.target._tag === "RelayConnectionTarget";

  const connectedLeaseEnd = Effect.fnUntraced(function* (
    next: SupervisorSignal,
    lease: ConnectionDriver.EnvironmentConnectionLease,
  ) {
    if (next._tag === "DisconnectRequested") {
      return "end" as const;
    }
    if (next._tag === "BetterRouteAvailable") {
      yield* Ref.set(preferredRouteId, Option.some(next.routeId));
      return "reset" as const;
    }
    // Only a session over GOAT Connect holds the old account's credential.
    if (next._tag === "Wakeup" && next.reason === "credentials-changed" && isRelayLease(lease)) {
      yield* logManagedRelayAccountChange;
      return "end" as const;
    }
    return undefined;
  });

  const monitorConnectedLease = makeConnectedLeaseMonitor<ConnectedLease>({
    target,
    loopback,
    currentRoutes,
    // Use the observed device status, including offline for a primary target.
    currentNetwork: Ref.get(observedNetwork),
    signals,
    resetRetryState,
    probeUnanswered,
    driver,
    connectedLeaseEnd,
    requestBetterRouteCheck,
    isActiveSocket: Effect.gen(function* () {
      if (!(yield* Ref.get(intent)).desired) return false;
      // A socket kept open in the background gets no health check, upgrade or route check until the app returns.
      if (yield* Ref.get(backgrounded)) return false;
      return Option.isSome(yield* SubscriptionRef.get(session));
    }),
    adoptReplacement,
    probeAnswerTimes,
    pathEvents: Ref.get(pathEvents),
  });

  const runAttempt = Effect.fnUntraced(function* (
    attempt: number,
    generation: number,
    lastFailure: ConnectionFailure | null,
    pendingRetry: Option.Option<PendingRetryTrace>,
    ignoreOffline: boolean,
    setupContinuation: SetupPreparation | undefined,
  ) {
    const sequence = yield* Ref.updateAndGet(attemptSequence, (current) => current + 1);
    const routes = new Set((yield* currentRoutes).map((route) => connectionRouteId(route.target)));
    for (const routeId of preparations.keys()) {
      if (!routes.has(routeId)) preparations.delete(routeId);
    }
    const ignoreOfflineState = yield* Ref.make(ignoreOffline);
    const attemptActive = yield* Ref.make(true);
    // A replacement the last lease already authenticated (a resume race or an upgrade it won) takes over in place:
    // the old session stays published until this one replaces it, with no "connecting" in between, no setup slot
    // and no dial. One that cannot be adopted any more closed in takeReplacement; this attempt then dials.
    const taken = yield* takeReplacement;
    const handover = taken?.lease;
    const switchingTo = handover === undefined ? yield* Ref.get(preferredRouteId) : Option.none<string>();
    if (handover === undefined) {
      yield* clearLease;
      // Waiting for a setup slot is not setup time, so the clock starts after it.
      yield* reportProgress(attempt, generation, lastFailure, attemptActive, { stage: "preparing" });
    }
    const slot =
      handover === undefined
        ? yield* (options?.establishmentSlot ?? admitAtOnce)(
            waitForEstablishmentInterrupt(ignoreOfflineState, sequence),
          )
        : ({ _tag: "Admitted", release: Effect.void } as const);
    if (slot._tag === "Withdrawn") {
      return {
        _tag: "Interrupted",
        established: false,
        stable: false,
        resetRetry: slot.value,
      } satisfies AttemptOutcome;
    }
    const startedAt = yield* Clock.monotonicTimeNanos;
    const establishmentProgress = yield* Ref.make<EstablishmentProgress>({
      preparation: setupContinuation ?? { routeId: undefined, startedAt },
      // Earlier failed routes must not overwrite the still-pending fallback's start.
      pendingPreparations: new Map(
        setupContinuation?.routeId === undefined
          ? []
          : [[setupContinuation.routeId, setupContinuation.startedAt]],
      ),
      synchronizedRoutes: 0,
      hostAnswered: false,
      setup: null,
      stage: "preparing",
      lastProgressAt: startedAt,
      synchronizedRouteIds: new Set(),
      sshPreparation: null,
      wake: yield* Queue.sliding<void>(1),
    });
    const setupBudgetMs = Math.min(
      SETUP_TIMEOUT_CAP_MS,
      Math.max(
        SETUP_TIMEOUT_FLOOR_MS,
        SETUP_HEADROOM * Math.max(0, ...(yield* Ref.get(setupSamples))),
      ),
    );
    const raceEstablishment = Effect.raceAllFirst([
      exitUnlessInterrupted(
        establishTracedConnection(
          attempt,
          generation,
          lastFailure,
          pendingRetry,
          establishmentProgress,
          attemptActive,
        ).pipe(Effect.ensuring(Ref.set(attemptActive, false))),
      ).pipe(
        Effect.map((exit): EstablishmentEvent => ({
          _tag: "Completed",
          exit,
        })),
      ),
      waitForEstablishmentInterrupt(ignoreOfflineState, sequence).pipe(
        Effect.map((resetRetry): EstablishmentEvent => ({
          _tag: "Interrupted",
          resetRetry,
        })),
      ),
      // Each route may use the full setup time before the next is tried, and
      // each route that reaches synchronizing adds its own snapshot budget, so
      // a route that fails late does not eat the next route's time.
      Effect.gen(function* () {
        const routeCount = connectionRoutes(yield* Ref.get(currentEntry)).length;
        while (true) {
          const progress = yield* Ref.get(establishmentProgress);
          // Slow successes say nothing about an attempt whose host has not answered yet.
          const answered = progress.hostAnswered ? setupBudgetMs : SETUP_TIMEOUT_FLOOR_MS;
          const setup = Duration.toNanosUnsafe(
            Duration.millis(loopbackBudgetMs(loopback, answered) * routeCount),
          );
          const active = progress.sshPreparation;
          const preparing = active !== null && active.hostAnswered && active.phase !== "connecting";
          const deadline = preparing
            ? active.deadline
            : progress.lastProgressAt +
              (progress.stage === "synchronizing"
                ? Duration.toNanosUnsafe(SYNCHRONIZATION_TIMEOUT)
                : setup);
          const remaining = deadline - (yield* Clock.monotonicTimeNanos);
          if (remaining <= 0n) {
            return {
              _tag: "TimedOut",
              sshPreparationTimedOut: preparing,
            } as const satisfies EstablishmentEvent;
          }
          yield* Effect.raceFirst(
            Effect.sleep(Duration.nanos(remaining)),
            Queue.take(progress.wake),
          );
        }
      }),
    ]).pipe(Effect.ensuring(slot.release));
    const establishment: EstablishmentEvent =
      handover === undefined
        ? yield* raceEstablishment
        : { _tag: "Completed", exit: Exit.succeed({ attemptSpan: Option.none<Tracer.Span>(), lease: handover }) };

    if (establishment._tag === "Interrupted") {
      return {
        _tag: "Interrupted",
        established: false,
        stable: false,
        resetRetry: establishment.resetRetry,
      } satisfies AttemptOutcome;
    }
    const failedProgress = yield* Ref.get(establishmentProgress);
    const failedOrigin =
      failedProgress.preparation.routeId === undefined
        ? undefined
        : {
            supervisorId,
            attemptId: sequence,
            routeId: failedProgress.preparation.routeId,
            stage: failedProgress.stage,
            setupTimeout: false,
          };
    if (establishment._tag === "TimedOut") {
      const progress = failedProgress;
      yield* Ref.update(evidence, ({ sshPreparation: _preparation, ...current }) => current);
      return {
        _tag: "Failure",
        established: false,
        stable: false,
        ...(failedOrigin === undefined
          ? {}
          : { failureOrigin: { ...failedOrigin, setupTimeout: true } }),
        ...(progress.hostAnswered &&
        progress.synchronizedRoutes === 0 &&
        !establishment.sshPreparationTimedOut
          ? { slowSetupTimeout: progress.preparation }
          : {}),
        failure: {
          error: new ConnectionTransientError({
            reason: "timeout",
            detail: establishment.sshPreparationTimedOut
              ? "SSH runtime preparation exceeded its 15-minute limit."
              : setupTimeoutDetail,
            ...(establishment.sshPreparationTimedOut ? { sshPreparationTimedOut: true } : {}),
          }),
          attemptSpan: Option.none(),
        },
      } satisfies AttemptOutcome;
    }
    if (Exit.isFailure(establishment.exit)) {
      const isUnexpectedDefect =
        !Cause.hasInterruptsOnly(establishment.exit.cause) &&
        !establishment.exit.cause.reasons.some(Cause.isFailReason);
      const outcome = failureFromExit(target, establishment.exit, false, false);
      yield* Ref.update(
        evidence,
        ({ sshPreparation: _preparation, sshRuntimeReady, ...current }) => ({
          ...current,
          ...(outcome._tag === "Failure" &&
          outcome.failure.error._tag === "ConnectionTransientError" &&
          outcome.failure.error.sshPreparationTimedOut !== true &&
          sshRuntimeReady !== undefined
            ? { sshRuntimeReady }
            : {}),
        }),
      );
      if (isUnexpectedDefect) {
        const defect = establishment.exit.cause.reasons.find(Cause.isDieReason)?.defect;
        yield* Effect.logError("Connection attempt failed with an unexpected defect.").pipe(
          Effect.annotateLogs({
            "environment.id": target.environmentId,
            "environment.label": target.label,
            "cause.reason_count": establishment.exit.cause.reasons.length,
            ...safeErrorLogAttributes(defect),
          }),
        );
      }
      return outcome._tag !== "Failure" || failedOrigin === undefined
        ? outcome
        : {
            ...outcome,
            failureOrigin: {
              ...failedOrigin,
              setupTimeout:
                outcome.failure.error._tag === "ConnectionTransientError" &&
                outcome.failure.error.sshPreparationTimedOut === true,
            },
          };
    }

    const active = establishment.exit.value;
    if (Option.isSome(switchingTo)) {
      const landed = connectionRouteId(active.lease.prepared.target);
      if (landed !== switchingTo.value) {
        const until =
          (yield* Clock.monotonicTimeNanos) + BigInt(BETTER_ROUTE_COOLDOWN_MS) * 1_000_000n;
        yield* Ref.update(routeCooldowns, (current) =>
          new Map(current).set(switchingTo.value, until),
        );
      }
    }
    const currentIntent = yield* Ref.get(intent);
    if (
      !currentIntent.desired ||
      (currentIntent.network === "offline" && !(yield* Ref.get(ignoreOfflineState)))
    ) {
      return {
        _tag: "Interrupted",
        established: false,
        stable: false,
        resetRetry: false,
      } satisfies AttemptOutcome;
    }

    const progress = yield* Ref.get(establishmentProgress);
    const setup = progress.setup;
    // A handover set nothing up, so it says nothing about setup time.
    if (handover === undefined) {
      // Exclude the successful route's snapshot wait from future setup budgets.
      const setupElapsedMs =
        setup?.routeId === connectionRouteId(active.lease.prepared.target)
          ? setup.elapsedMs
          : Number((yield* Clock.monotonicTimeNanos) - progress.preparation.startedAt) / 1_000_000;
      yield* Ref.update(setupSamples, (samples) =>
        [...samples, setupElapsedMs].slice(-SETUP_SAMPLE_COUNT),
      );
    }
    yield* Ref.set(wakeRetryUntil, 0n);
    const savedRoutes = yield* currentRoutes;
    const activeRouteId = connectionRouteId(active.lease.prepared.target);
    const connectedLease: ConnectedLease = {
      ...active.lease,
      activeRoute: savedRoutes.find((route) => connectionRouteId(route.target) === activeRouteId),
      generation,
      ...(taken?.confirmedPathEvents === undefined ? {} : { confirmedPathEvents: taken.confirmedPathEvents }),
    };
    const refusedRouteIds = yield* Ref.updateAndGet(refusedRoutes, (known) =>
      mergeRefusedRoutes(
        known,
        active.lease.refusedRouteIds,
        (id) =>
          id !== activeRouteId &&
          savedRoutes.some((route) => connectionRouteId(route.target) === id),
      ),
    );
    const connectedAt = yield* Clock.currentTimeMillis;
    yield* Queue.clear(betterRouteChecks);
    yield* Queue.take(betterRouteChecks).pipe(
      Effect.flatMap(checkBetterRoutes),
      Effect.forever,
      Effect.ensuring(Queue.clear(betterRouteChecks).pipe(Effect.asVoid)),
      Effect.forkScoped,
    );
    // A handover already published this session while the previous socket was still open; publishing it again
    // would restart every subscription on it.
    const published = yield* SubscriptionRef.get(session);
    if (Option.isNone(published) || published.value !== active.lease.session) {
      yield* SubscriptionRef.set(prepared, Option.some(active.lease.prepared));
      yield* publishSession(active.lease.session);
    }
    if (options?.learnRoutes !== undefined) {
      yield* learnRoutesFrom(options.learnRoutes, connectedLease).pipe(Effect.forkScoped);
    }
    yield* Ref.update(
      evidence,
      ({ failureOrigin: _origin, sshPreparation: _preparation, ...current }) => current,
    );
    yield* setState({
      desired: true,
      network: currentIntent.network,
      phase: "connected",
      stage: null,
      attempt,
      generation,
      lastFailure: null,
      retryAt: null,
      refusedRouteIds,
    });

    yield* Effect.sleep(BACKOFF_RESET_AFTER_MS).pipe(
      Effect.andThen(SubscriptionRef.update(state, (current) => ({ ...current, attempt: 1 }))),
      Effect.forkScoped,
    );

    const connectedExit = yield* Effect.raceFirst(
      active.lease.session.closed.pipe(
        Effect.mapError((error): TracedAttemptFailure => ({
          error,
          attemptSpan: active.attemptSpan,
        })),
      ),
      monitorConnectedLease(connectedLease).pipe(
        Effect.mapError((error): TracedAttemptFailure => ({
          error,
          attemptSpan: active.attemptSpan,
        })),
      ),
    ).pipe(exitUnlessInterrupted);
    const connectedForMs = (yield* Clock.currentTimeMillis) - connectedAt;
    if (Exit.isSuccess(connectedExit)) {
      // The lease ended for a replacement it authenticated (a resume race or an upgrade won). While this lease's
      // socket is still open, publish the replacement in its place: subscribers switch straight to it and can still
      // unsubscribe over the old wire, which closes right after with this attempt's scope. The next attempt adopts it
      // without a dial; a connection no longer wanted, a suspension or a route gone meanwhile takes the clear path.
      const held = connectedExit.value ? yield* Ref.get(heldReplacement) : Option.none<HeldReplacement>();
      // The route check yields first, so a disconnect or suspension landing meanwhile is read after it.
      if (
        Option.isSome(held) &&
        (yield* heldRouteUsable(held.value)) &&
        (yield* Ref.get(intent)).desired &&
        !(yield* Ref.get(suspended))
      ) {
        yield* SubscriptionRef.set(prepared, Option.some(held.value.connection.prepared));
        yield* publishSession(held.value.connection.session);
        yield* Ref.set(handingOver, true);
      }
      return {
        _tag: "Interrupted",
        established: true,
        stable: connectedForMs >= BACKOFF_RESET_AFTER_MS,
        resetRetry: connectedExit.value,
      } satisfies AttemptOutcome;
    }
    const outcome = failureFromExit(
      target,
      connectedExit,
      true,
      connectedForMs >= BACKOFF_RESET_AFTER_MS,
    );
    if (outcome._tag === "Failure") {
      yield* Effect.void.pipe(
        Effect.withSpan("EnvironmentSupervisor.connectionLost", {
          root: true,
          attributes: {
            "environment.id": target.environmentId,
            "environment.label": target.label,
            "environment.target.kind": target._tag,
            "connection.connected_ms": connectedForMs,
            "connection.failure.reason": outcome.failure.error.reason,
            "connection.failure.detail": outcome.failure.error.detail,
          },
        }),
      );
    }
    return outcome;
  }, Effect.ensuring(clearLeaseUnlessHandingOver));

  // In the background the delay never ends on its own (no timer is armed, and one already running that ends there
  // does not redial): the foreground wakeup, a connect or a retry ends the wait.
  const retryDelay = (delayMs: number) =>
    Ref.get(backgrounded).pipe(
      Effect.flatMap((inBackground) =>
        inBackground
          ? Effect.never
          : Effect.sleep(delayMs).pipe(
              Effect.andThen(Ref.get(backgrounded)),
              Effect.flatMap((later) => (later ? Effect.never : Effect.succeed(undefined))),
            ),
      ),
    );
  const waitForRetrySignal = Effect.fnUntraced(function* (delayMs: number) {
    // @effect-diagnostics-next-line raceFirstWithSleepToTimeout:off - the sleep is the retry delay, not a timeout around the signal loop
    return yield* Effect.raceFirst(
      retryDelay(delayMs),
      Effect.gen(function* () {
        for (;;) {
          const next = yield* Queue.take(signals);
          switch (next._tag) {
            case "Wakeup":
            case "ConnectRequested":
            case "DisconnectRequested":
            case "RetryRequested":
            case "NetworkChanged":
              return next;
            case "BetterRouteAvailable":
              break;
          }
        }
      }),
    );
  });

  const waitForSignal = Queue.take(signals).pipe(
    Effect.repeat({ while: (next) => next._tag === "BetterRouteAvailable" }),
  );
  // A path or foreground notification cannot restore a revoked phone credential.
  // Preserve explicit connect, disconnect, retry and identity changes.
  const waitForPenAccessChange = waitForSignal.pipe(
    Effect.repeat({
      while: (next) =>
        next._tag === "NetworkChanged" ||
        (next._tag === "Wakeup" && next.reason !== "credentials-changed"),
    }),
  );

  const run = Effect.fnUntraced(function* () {
    let failureCount = 0;
    let previousSlowSetupTimeout = false;
    let setupContinuation: SetupPreparation | undefined;
    let generation = 0;
    let latestFailure: ConnectionFailure | null = null;
    let pendingRetry = Option.none<PendingRetryTrace>();
    const resetRetryLadder = () => {
      failureCount = 0;
      pendingRetry = Option.none();
    };
    let replacing = false;
    const handleSignal = (next: SupervisorSignal | undefined) => {
      if (next?._tag === "Wakeup") {
        if (ConnectionWakeups.resetsRetryBackoff(next.reason)) resetRetryLadder();
        if (next.reason === "application-active-long") replacing = true;
      }
    };

    for (;;) {
      const pendingSignals = yield* Queue.clear(signals);
      for (const next of pendingSignals) {
        handleSignal(next);
      }
      const retryRequested = yield* Ref.getAndSet(resetRetryState, false);
      if (retryRequested) {
        failureCount = 0;
        latestFailure = null;
        pendingRetry = Option.none();
      }
      const currentIntent = yield* Ref.get(intent);
      if (!currentIntent.desired) {
        previousSlowSetupTimeout = false;
        setupContinuation = undefined;
        resetRetryLadder();
        latestFailure = null;
        replacing = false;
        yield* discardReplacement;
        yield* clearLease;
        yield* Ref.set(evidence, {});
        yield* setState(availableState(currentIntent, generation));
        handleSignal(yield* waitForSignal);
        continue;
      }
      if (yield* Ref.get(suspended)) {
        yield* discardReplacement;
        yield* clearLease;
        yield* setState(offlineState(currentIntent, generation, failureCount + 1, latestFailure));
        handleSignal(yield* waitForSignal);
        continue;
      }
      const ignoreOffline = replacing || retryRequested;
      if (currentIntent.network === "offline" && !ignoreOffline) {
        yield* discardReplacement;
        yield* clearLease;
        yield* setState(offlineState(currentIntent, generation, failureCount + 1, latestFailure));
        handleSignal(yield* waitForSignal);
        continue;
      }
      // A connection that failed waits in the background for the app to return, with no timer: a network change
      // there redials no more than the backoff does. The foreground wakeup, a connect or a retry resumes it.
      if ((yield* Ref.get(backgrounded)) && latestFailure !== null && !replacing && !retryRequested) {
        yield* discardReplacement;
        yield* setState({
          desired: currentIntent.desired,
          network: currentIntent.network,
          phase: "backoff",
          stage: null,
          attempt: Math.max(1, failureCount),
          generation,
          lastFailure: latestFailure,
          retryAt: null,
          refusedRouteIds: NO_REFUSED_ROUTES,
        });
        handleSignal(yield* waitForSignal);
        continue;
      }

      const attempt = failureCount + 1;
      const nextGeneration = generation + 1;
      const outcome: AttemptOutcome = yield* Effect.scoped(
        runAttempt(
          attempt,
          nextGeneration,
          latestFailure,
          pendingRetry,
          ignoreOffline,
          setupContinuation,
        ),
      );
      replacing = false;
      setupContinuation = undefined;
      const failedProbe = yield* Ref.getAndSet(probeUnanswered, false);
      if (yield* Ref.getAndSet(resetRetryState, false)) resetRetryLadder();
      if (outcome.established) {
        previousSlowSetupTimeout = false;
        generation = nextGeneration;
        // A session came up, so no earlier failure describes the connection.
        // Losing a live session is not a failed connection either, for example
        // a socket the OS killed while the app was suspended: its replacement
        // reports no failure until it fails itself.
        latestFailure = null;
        if (outcome.stable) {
          resetRetryLadder();
        }
      }
      if (outcome._tag === "Interrupted") {
        if (outcome.resetRetry) {
          resetRetryLadder();
          replacing = true;
        }
        continue;
      }

      if (yield* Ref.get(suspended)) continue;

      const slowSetupTimeout = outcome.slowSetupTimeout !== undefined;
      const retrySlowSetup = slowSetupTimeout && !previousSlowSetupTimeout;
      previousSlowSetupTimeout = slowSetupTimeout;
      // Counted retries can still join the same preparation; retain its full cost.
      setupContinuation = outcome.slowSetupTimeout;
      // Retry once without penalizing a host that already answered.
      if (retrySlowSetup) continue;

      const attemptSpan: Option.Option<Tracer.Span> = outcome.failure.attemptSpan;
      const error: ConnectionFailure = outcome.failure.error;
      if (!outcome.established) {
        latestFailure = error;
        yield* Ref.update(evidence, ({ failureOrigin: _origin, ...current }) => ({
          ...current,
          ...(outcome.failureOrigin === undefined ? {} : { failureOrigin: outcome.failureOrigin }),
        }));
      }
      if (error._tag === "ConnectionBlockedError") {
        const blockedIntent = yield* Ref.get(intent);
        yield* setState({
          desired: blockedIntent.desired,
          network: blockedIntent.network,
          phase: "blocked",
          stage: null,
          attempt: failureCount + 1,
          generation,
          lastFailure: error,
          retryAt: null,
          refusedRouteIds: NO_REFUSED_ROUTES,
        });
        const blockedWait =
          error.reason === "configuration" && error.localProxyUnavailable === true
            ? waitForRetrySignal(LOCAL_PROXY_RECHECK_MS)
            : target._tag === "Goat2PenConnectionTarget" && isHostCredentialRefusal(error)
              ? waitForPenAccessChange
              : waitForSignal;
        handleSignal(yield* blockedWait);
        continue;
      }

      if (failedProbe && (error.retryAfterMillis ?? 0) <= 0) {
        resetRetryLadder();
        // With the device offline the loop shows offline next (it dials only once the network returns): a connecting
        // state in between would claim a dial that is not happening.
        const failedIntent = yield* Ref.get(intent);
        if (failedIntent.network !== "offline") {
          yield* setState(connectingState(failedIntent, generation, 1, latestFailure));
        }
        continue;
      }

      const inWakeWindow = (yield* Clock.monotonicTimeNanos) < (yield* Ref.get(wakeRetryUntil));
      const randomSample = yield* Random.next;
      const delayMs = Math.max(
        error.retryAfterMillis ?? 0,
        inWakeWindow
          ? WAKE_RETRY_DELAY_MS
          : options?.useFullJitterReconnectBackoff === true && !loopback
            ? fullJitterBackoffMs(failureCount, () => randomSample)
            : retryDelayMs(failureCount, randomSample, loopback, outcome.established),
      );
      if (!inWakeWindow) failureCount += 1;
      pendingRetry = Option.map(attemptSpan, (previousAttempt) => ({
        previousAttempt,
        failureCount,
        delayMs,
        reason: error.reason,
      }));
      const failedIntent = yield* Ref.get(intent);
      yield* setState({
        desired: failedIntent.desired,
        network: failedIntent.network,
        phase: "backoff",
        stage: null,
        attempt: Math.max(1, failureCount),
        generation,
        lastFailure: latestFailure,
        retryAt: (yield* Ref.get(backgrounded)) ? null : (yield* Clock.currentTimeMillis) + delayMs,
        refusedRouteIds: NO_REFUSED_ROUTES,
      });
      handleSignal(yield* waitForRetrySignal(delayMs));
    }
  });

  yield* connectivity.changes.pipe(
    Stream.runForEach((network) =>
      Ref.modify(observedNetwork, (current) => [current !== network, network] as const).pipe(
        Effect.flatMap((changed) =>
          changed
            ? Ref.update(intent, (current) => ({
                ...current,
                network: targetNetwork(network),
              })).pipe(Effect.andThen(signal({ _tag: "NetworkChanged", network })))
            : Effect.void,
        ),
      ),
    ),
    Effect.forkScoped,
  );
  yield* wakeups.changes.pipe(
    Stream.runForEach((reason) => signal({ _tag: "Wakeup", reason })),
    Effect.forkScoped,
  );
  yield* run().pipe(Effect.forkScoped);

  const connect = Ref.update(intent, (current) => ({
    ...current,
    desired: true,
  })).pipe(
    Effect.andThen(signal({ _tag: "ConnectRequested" })),
    Effect.withSpan("EnvironmentSupervisor.connect"),
  );

  // Only the change from wanted to not wanted is signalled: a supervisor already not wanted has no attempt to end
  // (the request that turned it off signalled that), so a repeated disconnect does not wake its loop.
  const disconnect = Ref.modify(intent, (current) => [
    current.desired,
    current.desired ? { ...current, desired: false } : current,
  ] as const).pipe(
    Effect.flatMap((wasDesired) =>
      wasDesired ? signal({ _tag: "DisconnectRequested" }) : Effect.void,
    ),
    Effect.withSpan("EnvironmentSupervisor.disconnect"),
  );

  const retryNow = Ref.set(resetRetryState, true).pipe(
    Effect.andThen(signal({ _tag: "RetryRequested" })),
    Effect.withSpan("EnvironmentSupervisor.retryNow"),
  );

  const updateEntry = (next: ConnectionCatalogEntry) => Ref.set(currentEntry, next);

  yield* Effect.addFinalizer(() =>
    Queue.shutdown(signals).pipe(Effect.andThen(clearLease), Effect.andThen(discardReplacement)),
  );

  return EnvironmentSupervisor.of({
    target,
    state,
    session,
    prepared,
    connect,
    disconnect,
    retryNow,
    updateEntry,
  });
});
