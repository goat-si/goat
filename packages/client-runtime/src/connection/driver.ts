import * as RemoteAuthorization from "../authorization/service.ts";
import { isLocalServerConnection } from "./loopbackHost.ts";
import * as Option from "effect/Option";
import type { DesktopSshPreparationProgress } from "@goat/contracts";
import { GOAT_CONNECT_COMING_SOON } from "@goat/shared/goatConnect";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Scope from "effect/Scope";
import * as Redacted from "effect/Redacted";
import * as FetchHttpClient from "effect/http/FetchHttpClient";
import * as HttpClient from "effect/http/HttpClient";

import { fromBase64Url } from "@goat/pen-protocol/client/bytes";
import type { ConnectionCatalogEntry, ConnectionRoute } from "./catalog.ts";
import * as ConnectionCredentialStore from "./credentialStore.ts";
import { PenTransportRegistry, penOriginForNode } from "./penTransport.ts";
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
// Preferred direct routes share a short 350 ms head start (giving Tailscale direct connects
// headroom while still letting Pen / HubProxy fallback connect promptly off-LAN).
const ROUTE_CHECK_HEAD_START_MS = 350;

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
  // Kept when `transient` is set aside below, so a relay refusal never ends retries.
  let firstTransient: ConnectionTransientError | undefined;
  let blocked: ConnectionBlockedError | undefined;
  let relayRefused: ConnectionBlockedError | undefined;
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
      if (result.failure._tag === "ConnectionTransientError") {
        transient ??= result.failure;
        firstTransient ??= result.failure;
      } else if (result.failure.hop === "relay" || result.failure.hop === "tunnel") {
        // A GOAT Connect refusal cannot explain why a direct route failed.
        relayRefused ??= result.failure;
      } else {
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
  const stillSilent: typeof silent = [];
  while (silent.length > 0) {
    const { candidate, position, check } = yield* Effect.raceAllFirst(
      silent.map((candidate, position) =>
        Fiber.join(checks[candidate.index]!).pipe(
          Effect.map((check) => ({ candidate, position, check })),
        ),
      ),
    );
    silent.splice(position, 1);
    if (check === "silent") {
      stillSilent.push(candidate);
      continue;
    }
    const result = yield* attempt(candidate.route);
    if (result._tag === "Success") return { ...result.success, refusedRouteIds };
    if (result.failure.reason === "unsupported") return yield* result.failure;
  }
  stillSilent.sort((left, right) => left.index - right.index);
  for (const { route } of stillSilent) {
    // A route still silent after its whole check can hold the attempt open far
    // longer than the check did. Once another route failed in a way that
    // retries, the retry reaches it sooner than waiting here would.
    if (transient !== undefined) break;
    const result = yield* attempt(route);
    if (result._tag === "Success") return { ...result.success, refusedRouteIds };
    if (result.failure.reason === "unsupported") return yield* result.failure;
    // A route that never answered cannot explain why a host that answered refused.
    if ((blocked ?? relayRefused) !== undefined) transient = undefined;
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
      firstTransient ??
      relayRefused ??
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
export const make = Effect.gen(function* () {
  const resolver = yield* ConnectionResolver.ConnectionResolver;
  const sessions = yield* RpcSession.RpcSessionFactory;
  const httpClient = yield* HttpClient.HttpClient;
  const remote = yield* Effect.serviceOption(RemoteAuthorization.RemoteEnvironmentAuthorization);
  const penTransport = yield* Effect.serviceOption(PenTransportRegistry);
  const credentials = yield* Effect.serviceOption(
    ConnectionCredentialStore.ConnectionCredentialStore,
  );
  const primaryAuth = yield* ClientCapabilities.PrimaryEnvironmentAuth;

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
    if (route.target._tag === "PenConnectionTarget") {
      if (Option.isNone(penTransport)) return Effect.succeed<RouteCheck>("silent");
      const profile = Option.getOrNull(route.profile);
      if (profile?._tag !== "PenConnectionProfile") return Effect.succeed<RouteCheck>("silent");
      const penTarget = route.target;
      return Effect.gen(function* () {
        if (Option.isSome(credentials)) {
          const saved = yield* credentials.value
            .get(penTarget.connectionId)
            .pipe(Effect.orElseSucceed(() => Option.none()));
          if (Option.isSome(saved) && saved.value._tag === "PenConnectionCredential") {
            const secretKey = fromBase64Url(saved.value.clientSecretKey);
            if (secretKey !== null && secretKey.length === 32) {
              const registered = yield* penTransport.value
                .registerPeer({
                  nodeId: profile.nodeId,
                  serverNoisePub: profile.serverNoisePub,
                  relays: profile.relays,
                  clientSecretKey: secretKey,
                })
                .pipe(
                  Effect.as(true),
                  Effect.catchTags({ PenTransportConfigError: () => Effect.succeed(false) }),
                );
              if (!registered) return "silent" as const;
            }
          }
        }
        const { httpBaseUrl } = penOriginForNode(profile.nodeId);
        return yield* checkDescriptor(httpBaseUrl, entry.target.environmentId, true);
      }).pipe(
        Effect.withSpan("ConnectionDriver.checkRoute", {
          attributes: { "connection.target.kind": route.target._tag },
        }),
      );
    }
    const httpBaseUrl = routeHttpBaseUrl(route);
    if (httpBaseUrl === null) return Effect.succeed<RouteCheck>("unchecked");
    return checkDescriptor(httpBaseUrl, entry.target.environmentId, routeKeepsItsHost(route)).pipe(
      Effect.withSpan("ConnectionDriver.checkRoute", {
        attributes: { "connection.target.kind": route.target._tag },
      }),
    );
  };

  const checkHost = (prepared: PreparedConnection) =>
    checkDescriptor(
      prepared.httpBaseUrl,
      prepared.environmentId,
      prepared.target._tag !== "SshConnectionTarget" &&
        (prepared.httpBaseUrl.startsWith("https:") ||
          isLocalServerConnection(prepared.target, prepared.httpBaseUrl)),
    ).pipe(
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
          const prepared = yield* resolver.prepare(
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
          yield* reportProgress({ stage: "opening", routeId, prepared });
          const session = yield* Effect.gen(function* () {
            const session = yield* sessions.connect(prepared);
            yield* reportProgress({ stage: "synchronizing", routeId, prepared });
            yield* session.ready;
            return session;
          }).pipe(
            Effect.catchTags({
              ConnectionTransientError: (failure) =>
                classifySocketFailure(prepared, failure, {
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
          const openProbeSocket = Effect.gen(function* () {
            let fresh = prepared;
            if (
              route.target._tag === "HubProxyConnectionTarget" ||
              route.target._tag === "PenConnectionTarget"
            ) {
              // Hub proxy and Pen routes verify identity and issue fresh socket auth in prepare.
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
            return yield* sessions.openProbe(
              fresh,
              config.environment.capabilities.connectionProbe === true,
            );
          });
          return { prepared, session, openProbeSocket } satisfies RouteConnection;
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

export const layer = Layer.effect(ConnectionDriver, make);
