import { EnvironmentId, type ServerConfig, type ServerConfigStreamEvent } from "@goat2/contracts";
import * as Deferred from "effect/Deferred";
import type * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Random from "effect/Random";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import type { WsRpcProtocolClient } from "../rpc/protocol.ts";
import type * as RpcSession from "../rpc/session.ts";
import type * as ClientCapabilities from "../platform/capabilities.ts";
import type { ConnectionCatalogEntry, ConnectionRoute } from "./catalog.ts";
import * as Connectivity from "./connectivity.ts";
import * as ConnectionDriver from "./driver.ts";
import {
  ConnectionTransientError,
  PrimaryConnectionTarget,
  type ConnectionAttemptError,
  type ConnectionTarget,
  type NetworkStatus,
  type PreparedConnection,
  type SupervisorConnectionState,
} from "./model.ts";
import { connectionRouteId } from "./routes.ts";
import * as ConnectionWakeups from "./wakeups.ts";

export const TARGET = new PrimaryConnectionTarget({
  environmentId: EnvironmentId.make("environment-1"),
  label: "Test environment",
  httpBaseUrl: "https://environment.example.test",
  wsBaseUrl: "wss://environment.example.test",
});

export const PREPARED_CONNECTION: PreparedConnection = {
  environmentId: TARGET.environmentId,
  label: TARGET.label,
  httpBaseUrl: TARGET.httpBaseUrl,
  socketUrl: "wss://environment.example.test/ws",
  httpAuthorization: null,
  target: TARGET,
};

const TEST_RPC_CLIENT = {} as WsRpcProtocolClient;

export function transient(message = "Connection failed.") {
  return new ConnectionTransientError({
    reason: "transport",
    detail: message,
  });
}

export function awaitState(
  state: SubscriptionRef.SubscriptionRef<SupervisorConnectionState>,
  predicate: (value: SupervisorConnectionState) => boolean,
) {
  return SubscriptionRef.changes(state).pipe(
    Stream.filter(predicate),
    Stream.runHead,
    Effect.map(Option.getOrThrow),
  );
}

export const makeHarness = Effect.fn("TestConnectionHarness.make")(function* (options?: {
  readonly networkStatus?: NetworkStatus;
  readonly random?: number;
  readonly prepare?: (
    attempt: number,
    target: ConnectionTarget,
    reportProgress: (progress: ConnectionDriver.ConnectionDriverProgress) => Effect.Effect<void>,
  ) => Effect.Effect<PreparedConnection, ConnectionAttemptError>;
  readonly reportSynchronizing?: boolean;
  readonly ready?: (attempt: number) => Effect.Effect<void, ConnectionAttemptError>;
  readonly probe?: (attempt: number) => Effect.Effect<void, ConnectionAttemptError>;
  readonly initialConfig?: (attempt: number) => Effect.Effect<ServerConfig, ConnectionAttemptError>;
  readonly configEvents?: Stream.Stream<ServerConfigStreamEvent>;
  readonly inboundFrames?: Effect.Effect<number>;
  readonly awaitingReply?: Effect.Effect<boolean>;
  /** Per-session inbound frame count (by session number, from 1); wins over inboundFrames. */
  readonly inboundFramesFor?: (session: number) => Effect.Effect<number>;
  /** Per-session pending-reply state (by session number, from 1); wins over awaitingReply. */
  readonly awaitingReplyFor?: (session: number) => Effect.Effect<boolean>;
  /** Runs as each session opens (full dial, replacement or upgrade), before any of its effects run. */
  readonly onSessionOpened?: (session: number) => void;
  /** Runs as each session's scope releases it (its socket closed). */
  readonly onSessionReleased?: (session: number) => void;
  readonly pingInterval?: Duration.Input;
  readonly openProbeSocket?: ConnectionDriver.EnvironmentConnectionLease["openProbeSocket"];
  /**
   * Offers a Pen-style replacement dial on every lease. Its effect runs while the replacement
   * session is open and before it counts as ready: sleep for connect time, fail for a refused dial.
   */
  readonly replacement?: (replacement: number) => Effect.Effect<void, ConnectionAttemptError>;
  /** The path each session's socket took (by session number, from 1); unset: the route cannot tell. */
  readonly penPath?: (session: number) => ClientCapabilities.Goat2PenPath | null;
  /**
   * Offers the Pen upgrade dial on every lease. Like replacement: its effect runs while the
   * upgrade session is open and before it counts as ready.
   */
  readonly upgrade?: (upgrade: number) => Effect.Effect<void, ConnectionAttemptError>;
  /** Every lease's direct-candidate events. */
  readonly directCandidates?: Stream.Stream<void>;
  readonly checkHost?: (prepared: PreparedConnection) => Effect.Effect<ConnectionDriver.RouteCheck>;
  readonly checkRoute?: (route: ConnectionRoute) => Effect.Effect<ConnectionDriver.RouteCheck>;
  readonly preflight?: (
    route: ConnectionRoute,
  ) => Effect.Effect<ConnectionDriver.RoutePreflight | boolean>;
}) {
  const networkStatus = yield* SubscriptionRef.make<NetworkStatus>(
    options?.networkStatus ?? "online",
  );
  const prepareCount = yield* Ref.make(0);
  const sessionCount = yield* Ref.make(0);
  const releaseCount = yield* Ref.make(0);
  const replacementCount = yield* Ref.make(0);
  const upgradeCount = yield* Ref.make(0);
  const sessionNumbers = new WeakMap<RpcSession.RpcSession, number>();
  const maxOpenSessions = yield* Ref.make(0);
  const wakeups = yield* SubscriptionRef.make<{
    readonly sequence: number;
    readonly reason: ConnectionWakeups.ConnectionWakeup;
  }>({
    sequence: 0,
    reason: "application-active",
  });
  const closedSessions = yield* Ref.make<
    ReadonlyArray<Deferred.Deferred<never, ConnectionAttemptError>>
  >([]);

  const connectivity = Connectivity.Connectivity.of({
    status: SubscriptionRef.get(networkStatus),
    changes: SubscriptionRef.changes(networkStatus),
  });

  const prepare = Effect.fn("TestConnectionDriver.prepare")(function* (
    target: ConnectionTarget,
    reportProgress: (progress: ConnectionDriver.ConnectionDriverProgress) => Effect.Effect<void>,
  ) {
    const attempt = yield* Ref.updateAndGet(prepareCount, (count) => count + 1);
    if (options?.prepare) {
      return yield* options.prepare(attempt, target, reportProgress);
    }
    return PREPARED_CONNECTION;
  });

  const checkRoute = (route: ConnectionRoute) =>
    options?.checkRoute?.(route) ?? Effect.succeed<ConnectionDriver.RouteCheck>("unchecked");

  const openSession = Effect.fn("TestConnectionDriver.openSession")(function* () {
    const attempt = yield* Ref.updateAndGet(sessionCount, (count) => count + 1);
    options?.onSessionOpened?.(attempt);
    const open = attempt - (yield* Ref.get(releaseCount));
    yield* Ref.update(maxOpenSessions, (max) => Math.max(max, open));
    const closed = yield* Deferred.make<never, ConnectionAttemptError>();
    yield* Ref.update(closedSessions, (sessions) => [...sessions, closed]);
    const awaitingReply = options?.awaitingReplyFor?.(attempt) ?? options?.awaitingReply;
    const session = yield* Effect.acquireRelease(
      Effect.succeed({
        client: TEST_RPC_CLIENT,
        initialConfig:
          options?.initialConfig?.(attempt) ??
          Effect.die(new Error("Initial config is not used by supervisor tests.")),
        subscribeServerConfig: () =>
          options?.configEvents ??
          Stream.fromEffect(
            (options?.initialConfig?.(attempt) ?? Effect.never).pipe(Effect.orDie),
          ).pipe(
            Stream.map((config) => ({ version: 1 as const, type: "snapshot" as const, config })),
          ),
        ready: options?.ready?.(attempt) ?? Effect.void,
        probe: options?.probe?.(attempt) ?? Effect.void,
        inboundFrames:
          options?.inboundFramesFor?.(attempt) ?? options?.inboundFrames ?? Effect.succeed(0),
        ...(awaitingReply === undefined ? {} : { awaitingReply }),
        ...(options?.pingInterval === undefined ? {} : { pingInterval: options.pingInterval }),
        closed: Deferred.await(closed),
      } satisfies RpcSession.RpcSession),
      () =>
        Ref.update(releaseCount, (count) => count + 1).pipe(
          Effect.andThen(Effect.sync(() => options?.onSessionReleased?.(attempt))),
        ),
    );
    sessionNumbers.set(session, attempt);
    return session;
  });

  const routeConnection = (
    prepared: PreparedConnection,
    session: RpcSession.RpcSession,
  ): ConnectionDriver.RouteConnection => {
    const number = sessionNumbers.get(session) ?? 0;
    return {
      prepared,
      session,
      openProbeSocket: options?.openProbeSocket ?? Effect.fail(transient()),
      ...(options?.replacement === undefined
        ? {}
        : {
            openReplacement: Effect.gen(function* () {
              const replacement = yield* Ref.updateAndGet(replacementCount, (count) => count + 1);
              const next = yield* openSession();
              yield* options.replacement!(replacement);
              yield* next.ready;
              return routeConnection(prepared, next);
            }),
          }),
      ...(options?.upgrade === undefined
        ? {}
        : {
            openUpgrade: Effect.gen(function* () {
              const upgrade = yield* Ref.updateAndGet(upgradeCount, (count) => count + 1);
              const next = yield* openSession();
              yield* options.upgrade!(upgrade);
              yield* next.ready;
              return routeConnection(prepared, next);
            }),
          }),
      ...(options?.penPath === undefined ? {} : { penPath: Effect.sync(() => options.penPath!(number)) }),
      ...(options?.directCandidates === undefined ? {} : { directCandidates: options.directCandidates }),
    };
  };

  const connectRoute = Effect.fn("TestConnectionDriver.connectRoute")(function* (
    target: ConnectionTarget,
    reportProgress: (progress: ConnectionDriver.ConnectionDriverProgress) => Effect.Effect<void>,
  ) {
    yield* reportProgress({ stage: "preparing", routeId: connectionRouteId(target) });
    const prepared = yield* prepare(target, reportProgress);
    yield* reportProgress({ stage: "opening", prepared });
    const session = yield* openSession();

    if (options?.reportSynchronizing !== false) {
      yield* reportProgress({ stage: "synchronizing", prepared });
    }
    yield* session.ready;
    return {
      ...routeConnection(prepared, session),
      refusedRouteIds: [],
    } satisfies ConnectionDriver.EnvironmentConnectionLease;
  });

  const connect = Effect.fn("TestConnectionDriver.connect")(function* (
    entry: ConnectionCatalogEntry,
    reportProgress: (progress: ConnectionDriver.ConnectionDriverProgress) => Effect.Effect<void>,
  ) {
    yield* reportProgress({ stage: "preparing" });
    return yield* ConnectionDriver.connectOverRoutes(entry, checkRoute, (route) =>
      connectRoute(route.target, reportProgress),
    );
  });

  const layerDependencies = Layer.mergeAll(
    Layer.succeed(Random.Random, {
      nextDoubleUnsafe: () => options?.random ?? 1 - Number.EPSILON,
      nextIntUnsafe: () => 0,
    }),
    Layer.succeed(Connectivity.Connectivity, connectivity),
    Layer.succeed(
      ConnectionWakeups.ConnectionWakeups,
      ConnectionWakeups.ConnectionWakeups.of({
        changes: SubscriptionRef.changes(wakeups).pipe(
          Stream.drop(1),
          Stream.map((event) => event.reason),
        ),
      }),
    ),
    Layer.succeed(
      ConnectionDriver.ConnectionDriver,
      ConnectionDriver.ConnectionDriver.of({
        connect,
        checkHost: (prepared) =>
          options?.checkHost?.(prepared) ??
          Effect.succeed<ConnectionDriver.RouteCheck>("unchecked"),
        checkRoute: (_entry, route) => checkRoute(route),
        preflight: (_entry, route) =>
          options?.preflight?.(route) ??
          checkRoute(route).pipe(Effect.map((check) => check === "answered")),
      }),
    ),
  );

  return {
    dependencies: layerDependencies,
    prepareCount,
    sessionCount,
    releaseCount,
    replacementCount,
    upgradeCount,
    maxOpenSessions,
    /** The number (from 1) of a session this harness opened. */
    sessionNumber: (session: RpcSession.RpcSession) => sessionNumbers.get(session),
    setNetworkStatus: (status: NetworkStatus) => SubscriptionRef.set(networkStatus, status),
    wake: (reason: ConnectionWakeups.ConnectionWakeup) =>
      SubscriptionRef.update(wakeups, (event) => ({
        sequence: event.sequence + 1,
        reason,
      })),
    closeLatestSession: Effect.fn("TestConnectionHarness.closeLatestSession")(function* (
      error = transient("Session closed."),
    ) {
      const sessions = yield* Ref.get(closedSessions);
      const latest = sessions.at(-1);
      if (latest) {
        yield* Deferred.fail(latest, error);
      }
    }),
    /** Closes one session (by number, from 1) with an error, as its socket's close event would. */
    closeSession: Effect.fn("TestConnectionHarness.closeSession")(function* (
      session: number,
      error: ConnectionAttemptError = transient("Session closed."),
    ) {
      const closed = (yield* Ref.get(closedSessions))[session - 1];
      if (closed) yield* Deferred.fail(closed, error);
    }),
  };
});

export const reportLearnedSetupProgress = (
  setupMs: number,
  progress: (progress: ConnectionDriver.ConnectionDriverProgress) => Effect.Effect<void>,
) =>
  setupMs >= 30_000
    ? Effect.sleep("14 seconds").pipe(
        Effect.andThen(progress({ stage: "preparing", hostAnswered: true })),
      )
    : Effect.void;
