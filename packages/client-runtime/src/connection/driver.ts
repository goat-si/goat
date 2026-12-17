import * as RemoteAuthorization from "../authorization/service.ts";
import { isLocalServerConnection } from "./loopbackHost.ts";
import * as Option from "effect/Option";
import type { DesktopSshPreparationProgress } from "@goat2/contracts";
import { GOAT_CONNECT_COMING_SOON } from "@goat2/shared/goatConnect";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Scope from "effect/Scope";
import type * as Stream from "effect/Stream";
import * as Redacted from "effect/Redacted";
import * as FetchHttpClient from "effect/http/FetchHttpClient";
import * as HttpClient from "effect/http/HttpClient";
import { makeGoat2RpcSession } from "../goat2/session.ts";
import { Goat2MachineIdentity } from "../goat2/machineIdentity.ts";

import type { ConnectionCatalogEntry, ConnectionRoute } from "./catalog.ts";
import type {
  ConnectionAttemptError,
  ConnectionAttemptIdentity,
  ConnectionAttemptStage,
  PreparedConnection,
} from "./model.ts";
import { ConnectionBlockedError, ConnectionTransientError } from "./model.ts";
import { isHostCredentialRefusal } from "./errors.ts";
import * as ConnectionResolver from "./resolver.ts";
import {
  connectionRouteId,
  connectionRoutes,
  isConnectionRouteEnabled,
  routeEntry,
  routeHttpBaseUrl,
  routeKeepsItsHost,
  sendsTokenInClear,
  usableRoutes,
} from "./routes.ts";
import * as RpcSession from "../rpc/session.ts";
import * as ClientCapabilities from "../platform/capabilities.ts";
import { issueRemoteWebSocketTicket } from "../authorization/remote.ts";
import { fetchRemoteEnvironmentDescriptor } from "../environment/descriptor.ts";
import { classifySocketFailure } from "./sessionEndedCheck.ts";
import { withSshConnectionTiming } from "./sshTiming.ts";

export type ConnectionDriverProgress =
  | {
      readonly stage: "preparing";
      readonly hostAnswered?: true;
      readonly sshPreparation?: DesktopSshPreparationProgress;
      readonly routeId?: string;
    }
  | {
      readonly stage: Exclude<ConnectionAttemptStage, "preparing">;
      readonly prepared: PreparedConnection;
      readonly routeId?: string;
    };

export interface RouteConnection {
  readonly prepared: PreparedConnection;
  readonly session: RpcSession.RpcSession;
  readonly openProbeSocket: Effect.Effect<
    {
      readonly probe: Effect.Effect<void, ConnectionAttemptError>;
      readonly drainIo: Effect.Effect<void>;
    },
    ConnectionAttemptError,
    Scope.Scope
  >;
  /**
   * Dials a second session on the same route without touching this one, and succeeds once it is
   * ready. Pen routes offer it for the resume race; the caller's scope owns the new socket.
   */
  readonly openReplacement?: Effect.Effect<RouteConnection, ConnectionAttemptError, Scope.Scope>;
  /**
   * Pen routes on a platform that can tell: the path this session's socket took ("direct" or
   * "relay"), null while unknown. The lease monitor treats a direct session as a LAN route and runs
   * its upgrade probe on a relay one.
   */
  readonly penPath?: Effect.Effect<ClientCapabilities.Goat2PenPath | null>;
  /**
   * Pen routes: like openReplacement, but the dial gives the machine's direct candidates their
   * head start (the upgrade probe). The caller's scope owns the new socket.
   */
  readonly openUpgrade?: Effect.Effect<RouteConnection, ConnectionAttemptError, Scope.Scope>;
  /** Pen routes on a platform with LAN discovery: emits when a new direct candidate resolves. */
  readonly directCandidates?: Stream.Stream<void>;
}

export interface EnvironmentConnectionLease extends RouteConnection {
  /** Saved routes whose host refused this device's credential before another route connected. */
  readonly refusedRouteIds: ReadonlyArray<string>;
}

export type RouteCheck = "answered" | "silent" | "unchecked";
/**
 * "unprepared" means the route answered its check but could not be prepared;
 * "refused" means its host refused this device's credential.
 */
export type RoutePreflight = "ready" | "refused" | "unprepared" | "silent" | "unchecked";

const ROUTE_CHECK_TIMEOUT_MS = 2_500;
// Preferred direct routes share one head start, so a relay connection does not
// wait the full probe timeout for a LAN the device has already left. A route
// that misses it connects over relay, then upgrades with a second reconnect.
const ROUTE_CHECK_HEAD_START_MS = 500;

/** Each open Pen session's path reader (the socket's penPath), found again when its route connection is built. */
const penSessionPaths = new WeakMap<RpcSession.RpcSession, () => Promise<ClientCapabilities.Goat2PenPath | null>>();

export class ConnectionDriver extends Context.Service<
  ConnectionDriver,
  {
    readonly connect: (
      entry: ConnectionCatalogEntry,
      reportProgress: (progress: ConnectionDriverProgress) => Effect.Effect<void>,
      attemptContext?: Omit<ConnectionAttemptIdentity, "routeId">,
    ) => Effect.Effect<EnvironmentConnectionLease, ConnectionAttemptError, Scope.Scope>;
    readonly checkRoute: (
      entry: ConnectionCatalogEntry,
      route: ConnectionRoute,
    ) => Effect.Effect<RouteCheck>;
    readonly checkHost: (prepared: PreparedConnection) => Effect.Effect<RouteCheck>;
    readonly preflight: (
      entry: ConnectionCatalogEntry,
      route: ConnectionRoute,
    ) => Effect.Effect<RoutePreflight | boolean>;
  }
>()("@goat/client-runtime/connection/driver/ConnectionDriver") {}

export const connectOverRoutes = Effect.fn("ConnectionDriver.connectOverRoutes")(function* <R>(
  entry: ConnectionCatalogEntry,
  checkRoute: (route: ConnectionRoute) => Effect.Effect<RouteCheck>,
  connectRoute: (
    route: ConnectionRoute,
  ) => Effect.Effect<RouteConnection, ConnectionAttemptError, R | Scope.Scope>,
) {
  const routes = usableRoutes(entry);
  if (
    routes.length === 0 &&
    connectionRoutes(entry).some((route) => !isConnectionRouteEnabled(route))
  ) {
    return yield* new ConnectionBlockedError({
      reason: "configuration",
      detail: `${GOAT_CONNECT_COMING_SOON.title} is coming soon. ${GOAT_CONNECT_COMING_SOON.description}`,
    });
  }
  const checks =
    routes.length === 1
      ? []
      : yield* Effect.forEach(routes, (route) => Effect.forkChild(checkRoute(route)));
  const headStart = yield* Effect.forkChild(Effect.sleep(ROUTE_CHECK_HEAD_START_MS));
  const attemptScope = yield* Scope.Scope;
  let transient: ConnectionTransientError | undefined;
  let blocked: ConnectionBlockedError | undefined;
  let hubPermission: ConnectionBlockedError | undefined;
  const refusedRouteIds: Array<string> = [];
  // Each route gets its own scope so a half-open session closes before the next try.
  const attempt = Effect.fnUntraced(function* (route: ConnectionRoute) {
    const routeScope = yield* Scope.fork(attemptScope);
    const result = yield* connectRoute(route).pipe(
      Scope.provide(routeScope),
      Effect.onExit((exit) => (Exit.isSuccess(exit) ? Effect.void : Scope.close(routeScope, exit))),
      Effect.result,
    );
    if (result._tag === "Failure") {
      if (result.failure._tag === "ConnectionAttemptSuperseded") return yield* result.failure;
      if (result.failure._tag === "ConnectionTransientError") transient ??= result.failure;
      else {
        blocked ??= result.failure;
        if (
          route.target._tag === "HubProxyConnectionTarget" &&
          result.failure.reason === "permission"
        )
          hubPermission ??= result.failure;
      }
      if (isHostCredentialRefusal(result.failure))
        refusedRouteIds.push(connectionRouteId(route.target));
    }
    return result;
  });
  const silent: Array<{ readonly route: ConnectionRoute; readonly index: number }> = [];
  for (const [index, route] of routes.entries()) {
    const check =
      checks.length === 0
        ? "unchecked"
        : yield* Effect.raceFirst(
            Fiber.join(checks[index]!),
            Fiber.join(headStart).pipe(Effect.as<RouteCheck>("silent")),
          );
    if (check === "silent") {
      silent.push({ route, index });
      continue;
    }
    const result = yield* attempt(route);
    if (result._tag === "Success") return { ...result.success, refusedRouteIds };
    // An incompatible server is the same server on every route.
    if (result.failure.reason === "unsupported") return yield* result.failure;
  }
  const late = yield* Effect.forEach(silent, ({ index }) => Fiber.join(checks[index]!), {
    concurrency: "unbounded",
  });
  const answeredLate = silent.filter((_, position) => late[position] !== "silent");
  const stillSilent = silent.filter((_, position) => late[position] === "silent");
  for (const { route } of [...answeredLate, ...stillSilent]) {
    // A route still silent after its whole check can hold the attempt open far
    // longer than the check did. Once another route failed in a way that
    // retries, the retry reaches it sooner than waiting here would.
    const neverAnswered = stillSilent.some((entry) => entry.route === route);
    if (transient !== undefined && neverAnswered) break;
    const result = yield* attempt(route);
    if (result._tag === "Success") return { ...result.success, refusedRouteIds };
    if (result.failure.reason === "unsupported") return yield* result.failure;
    // A route that never answered cannot explain why a host that answered refused.
    if (neverAnswered && blocked !== undefined) transient = undefined;
  }
  // A direct route that may come back keeps the retry; the hub's refusal says why the hub route can't help.
  if (transient !== undefined && hubPermission !== undefined)
    return yield* new ConnectionTransientError({
      reason: transient.reason,
      detail: `${transient.detail} Through the hub: ${hubPermission.detail}`,
      ...(transient.retryAfterMillis === undefined
        ? {}
        : { retryAfterMillis: transient.retryAfterMillis }),
      ...(transient.traceId === undefined ? {} : { traceId: transient.traceId }),
      ...(transient.hop === undefined ? {} : { hop: transient.hop }),
      ...(transient.via === undefined ? {} : { via: transient.via }),
      ...(transient.failureCause === undefined ? {} : { failureCause: transient.failureCause }),
      ...(transient.httpStatus === undefined ? {} : { httpStatus: transient.httpStatus }),
    });
  return yield* (
    transient ??
      blocked ??
      new ConnectionTransientError({
        reason: "endpoint-unavailable",
        detail: `${entry.target.label} did not answer on any saved route.`,
      })
  );
});

const preflightRoute = (
  check: Effect.Effect<RouteCheck>,
  prepare: Effect.Effect<unknown, ConnectionAttemptError>,
): Effect.Effect<RoutePreflight> =>
  check.pipe(
    Effect.filterOrElse(
      (check): check is Exclude<RouteCheck, "answered"> => check !== "answered",
      () =>
        prepare.pipe(
          Effect.as<RoutePreflight>("ready"),
          Effect.catch((error) =>
            Effect.succeed<RoutePreflight>(
              isHostCredentialRefusal(error) ? "refused" : "unprepared",
            ),
          ),
        ),
    ),
  );

/** @public */
export const makeWithOptions = (options: RpcSession.RpcSessionOptions = {}) => Effect.gen(function* () {
  const resolver = yield* ConnectionResolver.ConnectionResolver;
  const sessions = yield* RpcSession.RpcSessionFactory;
  const httpClient = yield* HttpClient.HttpClient;
  const remote = yield* Effect.serviceOption(RemoteAuthorization.RemoteEnvironmentAuthorization);
  const primaryAuth = yield* ClientCapabilities.PrimaryEnvironmentAuth;
  const penSocket = yield* Effect.serviceOption(ClientCapabilities.Goat2PenSocket);
  const penIdentity = yield* Effect.serviceOption(Goat2MachineIdentity);

  // The descriptor is public, so this sends no credential to whatever
  // answers at a saved LAN address on a different network.
  const checkDescriptor = (httpBaseUrl: string, environmentId: string, keepsItsHost: boolean) =>
    fetchRemoteEnvironmentDescriptor({
      httpBaseUrl,
      timeoutMs: ROUTE_CHECK_TIMEOUT_MS,
    }).pipe(
      Effect.option,
      Effect.tap((descriptor) =>
        Option.isSome(remote)
          ? remote.value.rememberCheckedDescriptor(httpBaseUrl, descriptor, keepsItsHost)
          : Effect.void,
      ),
      Effect.map((descriptor): RouteCheck =>
        Option.exists(descriptor, (value) => value.environmentId === environmentId)
          ? "answered"
          : "silent",
      ),
      // A cached descriptor would answer for a host that cannot be reached.
      Effect.provideService(FetchHttpClient.RequestInit, {
        cache: "no-store",
        credentials: "omit",
      }),
      Effect.provideService(HttpClient.HttpClient, httpClient),
    );

  const checkRoute = (entry: ConnectionCatalogEntry, route: ConnectionRoute) => {
    if (!isConnectionRouteEnabled(route)) return Effect.succeed<RouteCheck>("silent");
    const httpBaseUrl = routeHttpBaseUrl(route);
    if (httpBaseUrl === null) return Effect.succeed<RouteCheck>("unchecked");
    return checkDescriptor(httpBaseUrl, entry.target.environmentId, routeKeepsItsHost(route)).pipe(
      Effect.withSpan("ConnectionDriver.checkRoute", {
        attributes: { "connection.target.kind": route.target._tag },
      }),
    );
  };

  const checkHost = (prepared: PreparedConnection) =>
    (prepared.target._tag === "Goat2PenConnectionTarget" ? Effect.succeed<RouteCheck>("unchecked") : checkDescriptor(
      prepared.httpBaseUrl,
      prepared.environmentId,
      prepared.target._tag !== "SshConnectionTarget" &&
        (prepared.httpBaseUrl.startsWith("https:") ||
          isLocalServerConnection(prepared.target, prepared.httpBaseUrl)),
    )).pipe(
      Effect.withSpan("ConnectionDriver.checkHost", {
        attributes: { "connection.target.kind": prepared.target._tag },
      }),
    );

  const connect = Effect.fn("ConnectionDriver.connect")(function* (
    entry: ConnectionCatalogEntry,
    reportProgress: (progress: ConnectionDriverProgress) => Effect.Effect<void>,
    attemptContext?: Omit<ConnectionAttemptIdentity, "routeId">,
  ) {
    const target = entry.target;
    yield* Effect.annotateCurrentSpan({
      "connection.environment.id": target.environmentId,
      "connection.target.kind": target._tag,
      "connection.route.count": connectionRoutes(entry).length,
    });
    return yield* connectOverRoutes(
      entry,
      (route) => checkRoute(entry, route),
      Effect.fnUntraced(
        function* (route) {
          const routeId = connectionRouteId(route.target);
          yield* reportProgress({ stage: "preparing", routeId });
          const prepared = route.target._tag === "Goat2PenConnectionTarget" ? {
            environmentId: route.target.environmentId,
            label: route.target.label,
            target: route.target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          } satisfies PreparedConnection : yield* resolver.prepare(
            routeEntry(entry, route),
            reportProgress({ stage: "preparing", routeId, hostAnswered: true }),
            {
              ...(attemptContext === undefined
                ? {}
                : { attemptContext: { ...attemptContext, routeId } }),
              onPreparationProgress: (sshPreparation) =>
                reportProgress({ stage: "preparing", routeId, sshPreparation }),
            },
          );
          const routeSessions = route.target._tag === "Goat2PenConnectionTarget"
            ? yield* Option.match(penSocket, {
                onNone: () => Effect.fail(new ConnectionBlockedError({ reason: "unsupported", detail: "Pen connections are unavailable on this client." })),
                onSome: (gateway) => {
                  const target = route.target as import("./model.ts").Goat2PenConnectionTarget;
                  const connect = (
                    connection: PreparedConnection,
                    recordIdentity = true,
                    openOptions?: ClientCapabilities.Goat2PenSocketOpenOptions,
                  ) => {
                    const socket = openOptions === undefined ? gateway.open(target) : gateway.open(target, openOptions);
                    const session = makeGoat2RpcSession(connection, socket, {
                      recordIdentity,
                      // Without it a Pen lease checked for an unanswered request every 3.5 s whatever the platform's cadence.
                      ...(options.pingInterval === undefined ? {} : { pingInterval: options.pingInterval }),
                    }).pipe(
                      Effect.tap((opened) =>
                        Effect.sync(() => {
                          // Called on the socket: a platform's penPath may be a class method that reads the socket's
                          // own state (apps/mobile PenSocket), and a bare call would throw and read as an unknown path.
                          if (socket.penPath !== undefined) penSessionPaths.set(opened, () => socket.penPath!());
                        }),
                      ),
                    );
                    return Option.isSome(penIdentity) ? session.pipe(Effect.provideService(Goat2MachineIdentity, penIdentity.value)) : session;
                  };
                  return Effect.succeed({
                    connect,
                    connectReplacement: (connection: PreparedConnection) => connect(connection, true, { replacement: true }),
                    connectUpgrade: (connection: PreparedConnection) =>
                      connect(connection, true, { replacement: true, preferDirect: true }),
                    directCandidates: gateway.directCandidates?.(target.nodeId),
                    openProbe: (connection: PreparedConnection) => connect(connection, false).pipe(
                    Effect.match({ onFailure: (error) => ({ probe: Effect.fail(error), drainIo: Effect.void }), onSuccess: (session) => ({ probe: session.probe, drainIo: Effect.void }) }),
                  ) });
                },
              })
            : sessions;
          yield* reportProgress({ stage: "opening", routeId, prepared });
          const session = yield* Effect.gen(function* () {
            const session = yield* routeSessions.connect(prepared);
            yield* reportProgress({ stage: "synchronizing", routeId, prepared });
            yield* session.ready;
            return session;
          }).pipe(
            Effect.catchTags({
              ConnectionTransientError: (failure) =>
                route.target._tag === "Goat2PenConnectionTarget" ? Effect.fail(failure) : classifySocketFailure(prepared, failure, {
                  sessionEnded: primaryAuth.sessionEnded,
                  checkHost,
                  timeoutMs: ROUTE_CHECK_TIMEOUT_MS,
                }),
            }),
            (effect) =>
              route.target._tag === "SshConnectionTarget"
                ? withSshConnectionTiming("ready")(effect)
                : effect,
          );
          const openProbeSocketFor = (session: RpcSession.RpcSession) => Effect.gen(function* () {
            let fresh = prepared;
            if (route.target._tag === "Goat2PenConnectionTarget") {
              // Pen authenticates the remote node while opening the stream.
            } else if (route.target._tag === "HubProxyConnectionTarget") {
              // The hub serves the node descriptor only to an authenticated caller; prepare checks it.
              fresh = yield* resolver.prepare(routeEntry(entry, route));
              if (
                fresh.environmentId !== prepared.environmentId ||
                fresh.httpBaseUrl !== prepared.httpBaseUrl
              )
                return yield* new ConnectionTransientError({
                  reason: "endpoint-unavailable",
                  detail: "Probe endpoint changed.",
                });
            } else {
              const check = yield* checkHost(prepared);
              if (check !== "answered")
                return yield* new ConnectionTransientError({
                  reason: "endpoint-unavailable",
                  detail: "Probe endpoint identity could not be verified.",
                });
              if (prepared.httpAuthorization?._tag === "Bearer") {
                const issued = yield* issueRemoteWebSocketTicket({
                  httpBaseUrl: prepared.httpBaseUrl,
                  bearerToken: prepared.httpAuthorization.token,
                  use: "rpc",
                }).pipe(
                  Effect.provideService(HttpClient.HttpClient, httpClient),
                  Effect.mapError(
                    () =>
                      new ConnectionTransientError({
                        reason: "endpoint-unavailable",
                        detail: "Probe ticket could not be issued.",
                      }),
                  ),
                );
                const url = new URL(prepared.socketUrl);
                url.searchParams.set("wsTicket", Redacted.value(issued.ticket));
                fresh = { ...prepared, socketUrl: url.toString() };
              } else if (
                prepared.httpAuthorization !== null ||
                route.target._tag === "RelayConnectionTarget"
              ) {
                fresh = yield* resolver.prepare(routeEntry(entry, route));
                if (fresh.httpBaseUrl !== prepared.httpBaseUrl)
                  return yield* new ConnectionTransientError({
                    reason: "endpoint-unavailable",
                    detail: "Probe endpoint changed.",
                  });
              }
            }
            const config = yield* session.initialConfig;
            return yield* routeSessions.openProbe(
              fresh,
              config.environment.capabilities.connectionProbe === true,
            );
          });
          const connectReplacement = "connectReplacement" in routeSessions ? routeSessions.connectReplacement : undefined;
          const connectUpgrade = "connectUpgrade" in routeSessions ? routeSessions.connectUpgrade : undefined;
          const directCandidates = "directCandidates" in routeSessions ? routeSessions.directCandidates : undefined;
          const routeConnectionFor = (session: RpcSession.RpcSession): RouteConnection => {
            const penPath = penSessionPaths.get(session);
            return {
              prepared,
              session,
              openProbeSocket: openProbeSocketFor(session),
              ...(connectReplacement === undefined
                ? {}
                : {
                    openReplacement: Effect.gen(function* () {
                      const next = yield* connectReplacement(prepared);
                      yield* next.ready;
                      return routeConnectionFor(next);
                    }),
                  }),
              ...(connectUpgrade === undefined
                ? {}
                : {
                    openUpgrade: Effect.gen(function* () {
                      const next = yield* connectUpgrade(prepared);
                      yield* next.ready;
                      return routeConnectionFor(next);
                    }),
                  }),
              ...(penPath === undefined
                ? {}
                : {
                    penPath: Effect.promise(async () => {
                      try {
                        return await penPath();
                      } catch {
                        return null;
                      }
                    }),
                  }),
              ...(directCandidates === undefined ? {} : { directCandidates }),
            };
          };
          return routeConnectionFor(session);
        },
        (effect, route) =>
          route.target._tag === "SshConnectionTarget"
            ? withSshConnectionTiming("attempt")(effect)
            : effect,
      ),
    );
  });

  const preflight = (entry: ConnectionCatalogEntry, route: ConnectionRoute) =>
    preflightRoute(
      sendsTokenInClear(connectionRoutes(entry), route)
        ? Effect.succeed("silent" as const)
        : checkRoute(entry, route),
      Effect.suspend(() => resolver.prepare(routeEntry(entry, route))),
    ).pipe(Effect.withSpan("ConnectionDriver.preflight"));

  return ConnectionDriver.of({ connect, checkRoute, preflight, checkHost });
});

export const make = makeWithOptions();
export const layer = Layer.effect(ConnectionDriver, make);
export const layerWithOptions = (options: RpcSession.RpcSessionOptions) => Layer.effect(ConnectionDriver, makeWithOptions(options));
