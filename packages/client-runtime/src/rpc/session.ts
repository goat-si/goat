import { beginServerClockSample, endServerClockSample, recordServerClockSample } from "../clock.ts";
import {
  type ServerConfig,
  type ServerConfigStreamEvent,
  WsSubscribeServerConfigRpc,
  WS_METHODS,
} from "@goat/contracts";
import {
  joinSocketFrameParts,
  SOCKET_FRAME_PARTS_QUERY_PARAM,
} from "@goat/shared/socketFrameParts";
import * as Cause from "effect/Cause";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Equal from "effect/Equal";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import type * as Rpc from "effect/rpc/Rpc";
import * as RpcClient from "effect/rpc/RpcClient";
import * as RpcClientError from "effect/rpc/RpcClientError";
import * as RpcSchema from "effect/rpc/RpcSchema";
import * as RpcSerialization from "effect/rpc/RpcSerialization";
import * as Socket from "effect/socket/Socket";

import {
  makeWsRpcProtocolClient,
  drainNodeIo,
  PING_TIMEOUT,
  SOCKET_SILENCE_TIMEOUT,
  WsRpcGroup,
  makeWsRpcSocketProtocol,
  type WsRpcProtocolClient,
} from "./protocol.ts";

const STREAM_RPC_TAGS = new Set<string>(
  Array.from(WsRpcGroup.requests.entries(), ([tag, rpc]) =>
    RpcSchema.isStreamSchema(rpc.successSchema) ? tag : null,
  ).filter((tag): tag is string => tag !== null),
);
import { NETWORK_BLOCKING_HINT, UNRESPONSIVE_HOST_HINT } from "../errors/network.ts";
import type {
  ConnectionAttemptError,
  ConnectionTransientError,
  PreparedConnection,
} from "../connection/model.ts";
import {
  ConnectionBlockedError,
  ConnectionTransientError as ConnectionTransientErrorClass,
} from "../connection/model.ts";
import {
  applyServerConfigProjection,
  type ServerConfigProjection,
  withoutEnvironmentThemes,
} from "../state/serverConfigProjection.ts";
import { environmentMismatchError } from "../connection/errors.ts";
import { withProviderStatusChangesOrFullLists } from "./providerStatusChangesFallback.ts";
import { isLocalServerConnection, loopbackBudgetMs } from "../connection/loopbackHost.ts";
import { logSshConnectionTiming } from "../connection/sshTiming.ts";

const SOCKET_OPEN_TIMEOUT = "15 seconds";

export interface RpcSession {
  readonly client: WsRpcProtocolClient;
  readonly vcsBranchTransportSupported?: boolean;
  readonly initialConfig: Effect.Effect<ServerConfig, ConnectionAttemptError>;
  readonly subscribeServerConfig: (
    input?: ServerConfigSubscriptionInput,
  ) => ServerConfigSubscription;
  readonly ready: Effect.Effect<void, ConnectionAttemptError>;
  readonly probe: Effect.Effect<void, ConnectionAttemptError>;
  readonly inboundFrames: Effect.Effect<number>;
  readonly awaitingReply?: Effect.Effect<boolean>;
  readonly pingInterval?: Duration.Input;
  readonly closed: Effect.Effect<never, ConnectionAttemptError>;
}

export interface RpcSessionOptions {
  readonly drainIo?: Effect.Effect<void>;
  readonly environmentThemes?: boolean;
  readonly usageLimitSources?: boolean;
  readonly usageLimitsCommand?: boolean;
  readonly providerCatalogsOnDemand?: boolean;
  readonly providerCatalogDigests?: boolean;
  readonly pingInterval?: Duration.Input;
}

export class RpcSessionFactory extends Context.Service<
  RpcSessionFactory,
  {
    readonly connect: (
      connection: PreparedConnection,
    ) => Effect.Effect<RpcSession, ConnectionAttemptError, Scope.Scope>;
    readonly openProbe: (
      connection: PreparedConnection,
      cheap: boolean,
    ) => Effect.Effect<
      {
        readonly probe: Effect.Effect<void, ConnectionAttemptError>;
        readonly drainIo: Effect.Effect<void>;
      },
      never,
      Scope.Scope
    >;
  }
>()("@goat/client-runtime/rpc/session/RpcSessionFactory") {}

type InitialConfigError = Effect.Error<
  ReturnType<WsRpcProtocolClient[typeof WS_METHODS.serverGetConfig]>
>;
type ProbeError = Effect.Error<ReturnType<WsRpcProtocolClient[typeof WS_METHODS.serverProbe]>>;
type ServerConfigSubscriptionError =
  | Rpc.ErrorExit<typeof WsSubscribeServerConfigRpc>
  | RpcClientError.RpcClientError;
type ServerConfigSubscription = Stream.Stream<
  ServerConfigStreamEvent,
  ServerConfigSubscriptionError
>;
type ServerConfigSubscriptionInput = Parameters<
  WsRpcProtocolClient[typeof WS_METHODS.subscribeServerConfig]
>[0];
type EnvironmentThemesUpdatedEvent = Extract<
  ServerConfigStreamEvent,
  { readonly type: "environmentThemesUpdated" }
>;
type UsageLimitSourcesUpdatedEvent = Extract<
  ServerConfigStreamEvent,
  { readonly type: "usageLimitSourcesUpdated" }
>;

interface ServerConfigReplayState {
  readonly projection: ServerConfigProjection;
  readonly revision: number;
  readonly themesEvent: EnvironmentThemesUpdatedEvent | undefined;
  readonly sourcesEvent: UsageLimitSourcesUpdatedEvent | undefined;
}

interface BufferedServerConfigEvent {
  readonly event: ServerConfigStreamEvent;
  readonly replay: ServerConfigReplayState;
  readonly revision: number;
}

function serverConfigReplayEvents(
  state: ServerConfigReplayState,
): ReadonlyArray<ServerConfigStreamEvent> {
  const snapshot = {
    version: 1 as const,
    type: "snapshot" as const,
    config: withoutEnvironmentThemes(state.projection.config),
  };
  return [
    snapshot,
    ...(state.themesEvent === undefined ? [] : [state.themesEvent]),
    ...(state.sourcesEvent === undefined ? [] : [state.sourcesEvent]),
  ];
}

const isSocketErrorReason = Schema.is(Socket.SocketErrorReason);

function mapSessionRpcError(
  error: InitialConfigError | ProbeError | ServerConfigSubscriptionError,
  networkHint: string,
  via: "relay" | "direct",
): ConnectionAttemptError {
  switch (error._tag) {
    case "EnvironmentAuthorizationError":
      return new ConnectionBlockedError({
        reason: "permission",
        detail: error.message,
        hop: "server",
        via,
      });
    case "KeybindingsConfigParseError":
    case "ServerSettingsError":
      return new ConnectionTransientErrorClass({
        reason: "remote-unavailable",
        detail: error.message,
        hop: "server",
        via,
      });
    case "RpcClientError":
      return new ConnectionTransientErrorClass({
        reason: "transport",
        detail: `${error.message}${isSocketErrorReason(error.reason) ? networkHint : ""}`,
        ...socketFailureLocation(via),
      });
  }
}

/** Over GOAT Connect the relay already reached the host, so a socket that drops failed between this device and the tunnel. */
function socketFailureLocation(via: "relay" | "direct") {
  return { hop: via === "relay" ? "tunnel" : "server", via } as const;
}

/** @public */
export const make = Effect.fn("RpcSessionFactory.make")(function* (
  options: RpcSessionOptions = {},
) {
  const webSocketConstructor = yield* Socket.WebSocketConstructor;
  const serverConfigInput: ServerConfigSubscriptionInput = {
    ...(options.environmentThemes === true ? { environmentThemes: true } : {}),
    ...(options.usageLimitSources === true ? { usageLimitSources: true } : {}),
    ...(options.usageLimitsCommand === true ? { usageLimitsCommand: true } : {}),
    ...(options.providerCatalogsOnDemand === true ? { providerCatalogsOnDemand: true } : {}),
    ...(options.providerCatalogDigests === true ? { providerCatalogDigests: true } : {}),
  };
  // Config state merges the snapshots it fetches back in, so no subscriber needs them broadcast.
  const onDemandSnapshots = (input: ServerConfigSubscriptionInput) => ({
    ...input,
    workspaceSnapshotsOnDemand: true,
  });

  const connect = Effect.fnUntraced(function* (connection: PreparedConnection) {
    const via = connection.target._tag === "RelayConnectionTarget" ? "relay" : "direct";
    const networkHint = via === "relay" ? ` ${NETWORK_BLOCKING_HINT}` : "";
    const mapRpcError = (error: Parameters<typeof mapSessionRpcError>[0]) =>
      mapSessionRpcError(error, networkHint, via);
    yield* Effect.annotateCurrentSpan({
      "connection.environment.id": connection.environmentId,
    });

    const connected = yield* Deferred.make<void>();
    const ssh = connection.target._tag === "SshConnectionTarget";
    const openingStartedAt = yield* Clock.monotonicTimeNanos;
    const openedAt = yield* Ref.make(openingStartedAt);
    const disconnected = yield* Deferred.make<never, ConnectionTransientError>();
    const pingTimedOut = yield* Ref.make(false);
    const silenceTimeout = Duration.millis(
      loopbackBudgetMs(
        isLocalServerConnection(connection.target, connection.httpBaseUrl),
        Duration.toMillis(PING_TIMEOUT),
      ),
    );
    const hooks = RpcClient.ConnectionHooks.of({
      onConnect: Effect.gen(function* () {
        yield* Ref.set(openedAt, yield* Clock.monotonicTimeNanos);
        if (ssh) yield* logSshConnectionTiming("websocket-open", openingStartedAt);
        yield* Deferred.succeed(connected, undefined);
      }),
      onDisconnect: Effect.all([Deferred.isDone(connected), Ref.get(pingTimedOut)]).pipe(
        Effect.flatMap(([wasConnected, timedOut]) =>
          Deferred.fail(
            disconnected,
            new ConnectionTransientErrorClass({
              reason: "transport",
              // The network hint only fits a socket that never opened. Once it
              // opened, the path worked, and a host that goes quiet is more
              // often overloaded or asleep than blocked.
              detail: !wasConnected
                ? `${connection.label} could not establish a WebSocket connection.${networkHint}`
                : timedOut
                  ? `${connection.label} stopped responding for ${Duration.toSeconds(SOCKET_SILENCE_TIMEOUT)}s. ${UNRESPONSIVE_HOST_HINT}`
                  : `${connection.label} disconnected.`,
              ...socketFailureLocation(via),
            }),
          ),
        ),
        Effect.asVoid,
      ),
    });
    // Tracks unary RPCs awaiting a response without any subsequent inbound frame.
    // Streaming subscriptions (which may legitimately emit zero events while idle)
    // are excluded, and any inbound frame proves socket liveness so slow unary RPCs
    // do not trigger repeated probe sockets.
    const pendingRequests = new Set<string>();
    // Each protocol owns one socket, so frames cannot leak from a later session.
    let inboundFrames = 0;
    const countingWebSocketConstructor: typeof webSocketConstructor = (url, options) => {
      const socket = webSocketConstructor(url, options);
      socket.addEventListener("message", () => {
        inboundFrames += 1;
        pendingRequests.clear();
      });
      return socket;
    };
    const socketUrl = new URL(connection.socketUrl);
    socketUrl.searchParams.set(SOCKET_FRAME_PARTS_QUERY_PARAM, "1");
    const layerSocket = Layer.effect(
      Socket.Socket,
      Effect.map(Effect.service(Socket.Socket), joinSocketFrameParts),
    ).pipe(
      Layer.provide(
        Socket.layerWebSocket(socketUrl.toString(), {
          openTimeout: SOCKET_OPEN_TIMEOUT,
          ...(connection.socketHeaders === undefined ? {} : { headers: connection.socketHeaders }),
        }),
      ),
      Layer.provide(Layer.succeed(Socket.WebSocketConstructor, countingWebSocketConstructor)),
    );
    const layerProtocol = Layer.effect(
      RpcClient.Protocol,
      makeWsRpcSocketProtocol(
        Ref.set(pingTimedOut, true),
        silenceTimeout,
        options.drainIo,
        options.pingInterval,
      ).pipe(
        Effect.map((protocol) => ({
          ...protocol,
          run: (clientId, f) =>
            protocol.run(clientId, (data) => {
              switch (data._tag) {
                case "Chunk":
                case "Exit":
                  pendingRequests.delete(String(data.requestId));
                  break;
                case "Defect":
                  pendingRequests.clear();
                  break;
                case "ClientProtocolError":
                  if (data.requestIds === undefined) {
                    pendingRequests.clear();
                  } else {
                    for (const id of data.requestIds) {
                      pendingRequests.delete(String(id));
                    }
                  }
                  break;
              }
              return f(data);
            }),
          send: (clientId, request, transferables) => {
            if (request._tag === "Interrupt") {
              pendingRequests.delete(String(request.requestId));
            }
            if (request._tag !== "Request" && Deferred.isDoneUnsafe(disconnected)) {
              return Effect.void;
            }
            if (
              request._tag === "Request" &&
              request.isNotification !== true &&
              !STREAM_RPC_TAGS.has(request.tag)
            ) {
              const id = String(request.id);
              pendingRequests.add(id);
              return protocol.send(clientId, request, transferables).pipe(
                Effect.tapError(() =>
                  Effect.sync(() => {
                    pendingRequests.delete(id);
                  }),
                ),
                Effect.onInterrupt(() =>
                  Effect.sync(() => {
                    pendingRequests.delete(id);
                  }),
                ),
              );
            }
            return protocol.send(clientId, request, transferables);
          },
        })),
      ),
    ).pipe(
      Layer.provide(
        Layer.mergeAll(
          layerSocket,
          RpcSerialization.layerJson,
          Layer.succeed(RpcClient.ConnectionHooks, hooks),
        ),
      ),
    );
    const protocolContext = yield* Layer.build(layerProtocol).pipe(
      Effect.withSpan("environment.websocket.connect"),
    );
    // Building the protocol only starts the socket; this span times the
    // handshake up to the first open, without making `connect` wait for it.
    yield* Deferred.await(connected).pipe(
      Effect.raceFirst(Deferred.await(disconnected)),
      Effect.withSpan("environment.websocket.open"),
      Effect.ignore,
      Effect.forkScoped,
    );
    const protocolClient = yield* makeWsRpcProtocolClient.pipe(Effect.provide(protocolContext));
    const initialConfigDeferred = yield* Deferred.make<ServerConfig>();
    const serverConfigExit = yield* Deferred.make<void, ServerConfigSubscriptionError>();
    const configSubscriptionClosed = yield* Deferred.make<never, ConnectionAttemptError>();
    const serverConfigState = yield* Ref.make(Option.none<ServerConfigReplayState>());
    const serverConfigUpdates = yield* PubSub.sliding<BufferedServerConfigEvent>(64);
    const configSubscriptionEndedError = new ConnectionTransientErrorClass({
      reason: "remote-unavailable",
      detail: `${connection.label} config subscription ended.`,
    });
    const clockToken = beginServerClockSample(connection.environmentId);
    yield* Effect.addFinalizer(() =>
      Effect.sync(() => endServerClockSample(connection.environmentId, clockToken)),
    );
    const configRequestedAtMs = yield* Clock.currentTimeMillis;
    const openServerConfig = protocolClient[WS_METHODS.subscribeServerConfig];
    const serverConfigSource = withProviderStatusChangesOrFullLists(
      openServerConfig,
      onDemandSnapshots(serverConfigInput),
    ).pipe(
      Stream.runForEach((event) =>
        Effect.gen(function* () {
          const buffered = yield* Ref.modify(serverConfigState, (current) => {
            const projection = applyServerConfigProjection(
              Option.map(current, (state) => state.projection),
              event,
            );
            if (Option.isNone(projection)) {
              return [Option.none<BufferedServerConfigEvent>(), current] as const;
            }
            const next = {
              projection: projection.value,
              revision: Option.match(current, {
                onNone: () => 1,
                onSome: (state) => state.revision + 1,
              }),
              themesEvent:
                event.type === "environmentThemesUpdated"
                  ? event
                  : event.type === "snapshot" &&
                      event.config.environment.capabilities.environmentThemes !== true
                    ? undefined
                    : Option.getOrUndefined(current)?.themesEvent,
              sourcesEvent:
                event.type === "usageLimitSourcesUpdated"
                  ? event
                  : event.type === "snapshot" &&
                      event.config.environment.capabilities.usageLimitSources !== true
                    ? undefined
                    : Option.getOrUndefined(current)?.sourcesEvent,
            } satisfies ServerConfigReplayState;
            return [
              Option.some({ event, replay: next, revision: next.revision }),
              Option.some(next),
            ] as const;
          });
          if (Option.isSome(buffered)) {
            yield* PubSub.publish(serverConfigUpdates, buffered.value);
          }
          if (event.type === "snapshot") {
            if (
              event.config.environment.environmentId === connection.environmentId &&
              !(yield* Deferred.isDone(initialConfigDeferred))
            ) {
              recordServerClockSample(
                connection.environmentId,
                clockToken,
                event.config.serverTime,
                configRequestedAtMs,
                yield* Clock.currentTimeMillis,
              );
            }
            const first = yield* Deferred.succeed(initialConfigDeferred, event.config);
            if (ssh && first)
              yield* logSshConnectionTiming("initial-snapshot", yield* Ref.get(openedAt));
          }
        }),
      ),
      Effect.onExit((exit) => {
        if (Exit.isSuccess(exit)) {
          return Effect.all([
            Deferred.succeed(serverConfigExit, undefined),
            Deferred.fail(configSubscriptionClosed, configSubscriptionEndedError),
          ]).pipe(Effect.asVoid);
        }
        if (Cause.hasInterruptsOnly(exit.cause)) {
          return Effect.void;
        }
        return Effect.all([
          Deferred.failCause(serverConfigExit, exit.cause),
          Deferred.failCause(configSubscriptionClosed, Cause.map(exit.cause, mapRpcError)),
        ]).pipe(Effect.asVoid);
      }),
    );
    yield* serverConfigSource.pipe(Effect.forkScoped);
    const initialConfig = Effect.raceFirst(
      Deferred.await(initialConfigDeferred),
      Deferred.await(serverConfigExit).pipe(
        Effect.mapError(mapRpcError),
        Effect.flatMap(() => Effect.fail(configSubscriptionEndedError)),
      ),
    ).pipe(
      Effect.filterOrElse(
        (config) => config.environment.environmentId === connection.environmentId,
        (config) =>
          environmentMismatchError({
            expected: connection.environmentId,
            actual: config.environment.environmentId,
          }),
      ),
      Effect.withSpan("environment.initialSync"),
    );
    const serverConfigEvents = Stream.unwrap(
      Effect.gen(function* () {
        const subscription = yield* PubSub.subscribe(serverConfigUpdates);
        const snapshot = yield* Ref.get(serverConfigState);
        if (Option.isNone(snapshot)) {
          return Stream.empty;
        }
        const updates = Stream.fromSubscription(subscription).pipe(
          Stream.filter((buffered) => buffered.revision > snapshot.value.revision),
          Stream.mapAccum(
            () => snapshot.value.revision,
            (revision, buffered) => [
              buffered.revision,
              buffered.revision === revision + 1
                ? [buffered.event]
                : serverConfigReplayEvents(buffered.replay),
            ],
          ),
        );
        const terminal = Stream.fromEffect(Deferred.await(serverConfigExit)).pipe(Stream.drain);
        return Stream.concat(
          Stream.fromIterable(serverConfigReplayEvents(snapshot.value)),
          Stream.merge(updates, terminal, { haltStrategy: "either" }),
        );
      }),
    ).pipe(
      Stream.catchCause((cause) => {
        if (Cause.hasInterruptsOnly(cause)) {
          return Stream.failCause(cause);
        }
        // The supervisor keeps the original cause. Shared durable consumers
        // need a transport-shaped failure so they wait for its replacement.
        return Stream.fail(
          new RpcClientError.RpcClientError({
            reason: new RpcClientError.RpcClientDefect({
              message: `${connection.label} config subscription failed.`,
              cause,
            }),
          }),
        );
      }),
    );
    const validatedInitialConfig = initialConfig.pipe(
      Effect.mapError(
        (cause) =>
          new RpcClientError.RpcClientError({
            reason: new RpcClientError.RpcClientDefect({
              message: `${connection.label} config subscription failed.`,
              cause,
            }),
          }),
      ),
    );
    const subscribeServerConfig = (input: ServerConfigSubscriptionInput = serverConfigInput) =>
      Stream.unwrap(
        validatedInitialConfig.pipe(
          Effect.as(
            Equal.equals(input, serverConfigInput)
              ? serverConfigEvents
              : withProviderStatusChangesOrFullLists(openServerConfig, onDemandSnapshots(input)),
          ),
        ),
      );
    const probe = initialConfig.pipe(
      Effect.flatMap((config) =>
        (config.environment.capabilities.connectionProbe === true
          ? protocolClient[WS_METHODS.serverProbe]({})
          : protocolClient[WS_METHODS.serverGetConfig]({})
        ).pipe(Effect.mapError(mapRpcError)),
      ),
      Effect.asVoid,
      Effect.withSpan("clientRuntime.connection.rpcSession.probe"),
    );

    return {
      client: protocolClient,
      vcsBranchTransportSupported:
        connection.target._tag !== "HubProxyConnectionTarget" ||
        connection.hubVcsBranchSupported === true,
      initialConfig,
      subscribeServerConfig,
      ready: Deferred.await(connected).pipe(
        Effect.andThen(initialConfig),
        Effect.asVoid,
        Effect.raceFirst(Deferred.await(disconnected)),
      ),
      probe,
      inboundFrames: Effect.sync(() => inboundFrames),
      awaitingReply: Effect.sync(
        () => !Deferred.isDoneUnsafe(disconnected) && pendingRequests.size > 0,
      ),
      ...(options.pingInterval === undefined ? {} : { pingInterval: options.pingInterval }),
      closed: Effect.raceFirst(
        Deferred.await(disconnected),
        Deferred.await(configSubscriptionClosed),
      ),
    } satisfies RpcSession;
  });

  const openProbe = Effect.fn("RpcSession.openProbe")(function* (
    connection: PreparedConnection,
    cheap: boolean,
  ) {
    const via = connection.target._tag === "RelayConnectionTarget" ? "relay" : "direct";
    const layerSocket = Socket.layerWebSocket(connection.socketUrl, {
      openTimeout: SOCKET_OPEN_TIMEOUT,
      ...(connection.socketHeaders === undefined ? {} : { headers: connection.socketHeaders }),
    }).pipe(Layer.provide(Layer.succeed(Socket.WebSocketConstructor, webSocketConstructor)));
    const layerProtocol = Layer.effect(
      RpcClient.Protocol,
      makeWsRpcSocketProtocol(Effect.void, undefined, options.drainIo),
    ).pipe(Layer.provide(Layer.mergeAll(layerSocket, RpcSerialization.layerJson)));
    const context = yield* Layer.build(layerProtocol);
    const client = yield* makeWsRpcProtocolClient.pipe(Effect.provide(context));
    return {
      probe: cheap
        ? client[WS_METHODS.serverProbe]({}).pipe(
            Effect.mapError((error) => mapSessionRpcError(error, "", via)),
            Effect.asVoid,
          )
        : client[WS_METHODS.serverGetConfig]({}).pipe(
            Effect.mapError((error) => mapSessionRpcError(error, "", via)),
            Effect.asVoid,
          ),
      drainIo: options.drainIo ?? drainNodeIo,
    };
  });

  return RpcSessionFactory.of({ connect, openProbe });
});

export const layer = (options: RpcSessionOptions) => Layer.effect(RpcSessionFactory, make(options));
