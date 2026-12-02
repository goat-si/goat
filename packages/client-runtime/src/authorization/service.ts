import { GOAT_CONNECT_COMING_SOON, isGoatConnectEnabled } from "@goat/shared/goatConnect";
import {
  type ClientConnectionMethod,
  EnvironmentId,
  type ExecutionEnvironmentDescriptor,
} from "@goat/contracts";
import { RelayEnvironmentConnectScope } from "@goat/contracts/relay";
import { withRelayClientTracing } from "@goat/shared/relayTracing";
import {
  exchangeRemoteDpopAccessToken,
  type RemoteEnvironmentAuthError,
  resolveRemoteDpopWebSocketConnectionUrl,
  resolveRemoteWebSocketConnectionUrl,
} from "./remote.ts";
import {
  environmentMismatchError,
  mapManagedRelayError,
  mapRemoteDpopEnvironmentError,
  mapRemoteEnvironmentError,
} from "../connection/errors.ts";
import {
  ConnectionBlockedError,
  ConnectionTransientError,
  type ConnectionAttemptError,
} from "../connection/model.ts";
import {
  fetchRemoteEnvironmentDescriptor,
  type VerifiedSshEndpoint,
} from "../environment/descriptor.ts";
import { environmentEndpointUrl } from "../environment/endpoint.ts";
import * as ClientCapabilities from "../platform/capabilities.ts";
import * as ManagedRelay from "../relay/managedRelay.ts";
import * as TokenStore from "./tokenStore.ts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Result from "effect/Result";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import * as HttpClient from "effect/http/HttpClient";
import { directRequestTimeout } from "../connection/loopbackHost.ts";
import { isNearbyAddress } from "../connection/routes.ts";

import {
  DPOP_ACCESS_TOKEN_REFRESH_SKEW_MS,
  type PreparedHttpAuthorization,
} from "../connection/model.ts";

interface IssuedDpopToken {
  readonly token: TokenStore.RemoteDpopAccessToken;
  readonly descriptor?: ExecutionEnvironmentDescriptor;
}

export interface AuthorizedRemoteEnvironment {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly httpBaseUrl: string;
  readonly socketUrl: string;
  readonly httpAuthorization: PreparedHttpAuthorization;
  readonly verifiedEndpoint?: VerifiedSshEndpoint;
  readonly descriptor?: ExecutionEnvironmentDescriptor;
}

export interface AuthorizedRemoteHttpEnvironment {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly httpBaseUrl: string;
  readonly httpAuthorization: Extract<PreparedHttpAuthorization, { readonly _tag: "Dpop" }>;
}

export class RemoteEnvironmentAuthorization extends Context.Service<
  RemoteEnvironmentAuthorization,
  {
    readonly authorizeBearer: (input: {
      readonly expectedEnvironmentId: EnvironmentId;
      readonly httpBaseUrl: string;
      readonly wsBaseUrl: string;
      readonly bearerToken: string;
      readonly connectionMethod: ClientConnectionMethod;
      readonly verifiedSshEndpoint?: VerifiedSshEndpoint;
      readonly onEndpointVerified?: (
        descriptor: ExecutionEnvironmentDescriptor,
      ) => Effect.Effect<void>;
    }) => Effect.Effect<AuthorizedRemoteEnvironment, ConnectionAttemptError>;
    readonly authorizeDpop: (input: {
      readonly expectedEnvironmentId: EnvironmentId;
      /**
       * The access token is not bound to an origin, and each proof is minted
       * for the URL it signs, so a token from the relay also works on the
       * environment's LAN or tailnet address.
       */
      readonly directEndpoint?: { readonly httpBaseUrl: string; readonly wsBaseUrl: string };
      readonly readDescriptor?: true;
    }) => Effect.Effect<AuthorizedRemoteEnvironment, ConnectionAttemptError>;
    readonly rememberCheckedDescriptor: (
      httpBaseUrl: string,
      descriptor: Option.Option<ExecutionEnvironmentDescriptor>,
      keepsItsHost: boolean,
    ) => Effect.Effect<void>;
    readonly authorizeDpopHttp: (input: {
      readonly expectedEnvironmentId: EnvironmentId;
      readonly rejectedAccessToken?: string;
      readonly directEndpoint?: { readonly httpBaseUrl: string };
    }) => Effect.Effect<AuthorizedRemoteHttpEnvironment, ConnectionAttemptError>;
  }
>()("@goat/client-runtime/authorization/service/RemoteEnvironmentAuthorization") {}

const connectDisabled = () =>
  new ConnectionBlockedError({
    reason: "configuration",
    detail: `${GOAT_CONNECT_COMING_SOON.title} is coming soon. ${GOAT_CONNECT_COMING_SOON.description}`,
  });

const CACHED_ENDPOINT_SOCKET_TIMEOUT_MS = 3_000;
const BEARER_DESCRIPTOR_CACHE_TTL_MS = 10_000;

const CHECKED_DESCRIPTOR_MAX_ENTRIES = 64;
const CHECKED_DESCRIPTOR_TTL_NANOS = 5_000_000_000n;
const DPOP_AUTHORIZATION_TIMEOUT_MS = 30_000;

function mapDpopSocketError(
  error: RemoteEnvironmentAuthError | ConnectionAttemptError,
  connectionMethod: "relay" | "direct",
) {
  return error._tag === "ConnectionTransientError" ||
    error._tag === "ConnectionBlockedError" ||
    error._tag === "ConnectionAttemptSuperseded"
    ? error
    : mapRemoteDpopEnvironmentError(error, connectionMethod);
}

const fetchDescriptor = Effect.fn("clientRuntime.connection.remote.fetchDescriptor")(function* (
  httpBaseUrl: string,
  connectionMethod: ClientConnectionMethod,
) {
  const localBudget = directRequestTimeout(httpBaseUrl, connectionMethod);
  return yield* fetchRemoteEnvironmentDescriptor({
    httpBaseUrl,
    ...(connectionMethod === "direct" &&
    isNearbyAddress(httpBaseUrl) &&
    localBudget.timeoutMs === undefined
      ? { timeoutMs: 3_000 }
      : localBudget),
  }).pipe(Effect.mapError((error) => mapRemoteEnvironmentError(error, connectionMethod)));
});

export const make = Effect.gen(function* () {
  const serviceScope = yield* Scope.Scope;
  const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
  const relay = yield* ManagedRelay.ManagedRelayClient;
  const cloudSession = yield* ClientCapabilities.CloudSession;
  const deviceIdentity = yield* ClientCapabilities.RelayDeviceIdentity;
  const presentation = yield* ClientCapabilities.ClientPresentation;
  const tokenStore = yield* TokenStore.RemoteDpopAccessTokenStore;
  const httpClient = yield* HttpClient.HttpClient;
  const tokenLock = yield* Semaphore.make(1);
  const tokenOwners = new Map<
    EnvironmentId,
    { readonly accessToken: string; readonly identity: ClientCapabilities.CloudSessionIdentity }
  >();
  const pendingTokens = new Map<
    EnvironmentId,
    {
      readonly id: object;
      readonly identity: ClientCapabilities.CloudSessionIdentity;
      readonly thumbprint: string;
      readonly issued: Effect.Effect<IssuedDpopToken, ConnectionAttemptError>;
    }
  >();
  const checkedDescriptors = new Map<
    string,
    { readonly descriptor: ExecutionEnvironmentDescriptor; readonly checkedAt: bigint }
  >();
  const bearerDescriptors = yield* Ref.make<
    ReadonlyMap<
      EnvironmentId,
      {
        readonly httpBaseUrl: string;
        readonly descriptor: ExecutionEnvironmentDescriptor;
        readonly validatedAtEpochMs: number;
      }
    >
  >(new Map());

  /**
   * A saved LAN address can belong to another machine on a different network.
   */
  const verifyDirectEndpoint = Effect.fn("clientRuntime.connection.remote.verifyDirectEndpoint")(
    function* (input: {
      readonly expectedEnvironmentId: EnvironmentId;
      readonly httpBaseUrl: string;
      readonly connectionMethod: ClientConnectionMethod;
    }) {
      const now = yield* Clock.currentTimeMillis;
      const cachedDescriptor = (yield* Ref.get(bearerDescriptors)).get(input.expectedEnvironmentId);
      const canReuseDescriptor =
        cachedDescriptor?.httpBaseUrl === input.httpBaseUrl &&
        cachedDescriptor.validatedAtEpochMs + BEARER_DESCRIPTOR_CACHE_TTL_MS > now;
      if (!canReuseDescriptor) {
        const checked = checkedDescriptors.get(input.httpBaseUrl);
        checkedDescriptors.delete(input.httpBaseUrl);
        if (
          checked !== undefined &&
          checked.descriptor.environmentId === input.expectedEnvironmentId &&
          (yield* Clock.monotonicTimeNanos) - checked.checkedAt <= CHECKED_DESCRIPTOR_TTL_NANOS
        ) {
          return { descriptor: checked.descriptor, fresh: true };
        }
      }
      const descriptor = canReuseDescriptor
        ? cachedDescriptor.descriptor
        : yield* fetchDescriptor(input.httpBaseUrl, input.connectionMethod).pipe(
            Effect.provideService(HttpClient.HttpClient, httpClient),
          );
      if (descriptor.environmentId !== input.expectedEnvironmentId) {
        return yield* environmentMismatchError({
          expected: input.expectedEnvironmentId,
          actual: descriptor.environmentId,
        });
      }
      if (!canReuseDescriptor) {
        yield* Ref.update(bearerDescriptors, (current) => {
          const next = new Map(current);
          next.set(input.expectedEnvironmentId, {
            httpBaseUrl: input.httpBaseUrl,
            descriptor,
            validatedAtEpochMs: now,
          });
          return next;
        });
      }
      // Only a descriptor fetched now may stand in for the resolver's own fresh check.
      return { descriptor, fresh: !canReuseDescriptor };
    },
  );

  const authorizeBearer = Effect.fn("clientRuntime.connection.remote.authorizeBearer")(function* (
    input: Parameters<RemoteEnvironmentAuthorization["Service"]["authorizeBearer"]>[0],
  ) {
    // Reject inconsistent gateway metadata before any request can carry credentials.
    const verified = input.connectionMethod === "ssh" ? input.verifiedSshEndpoint : undefined;
    if (verified !== undefined && verified.httpBaseUrl !== input.httpBaseUrl) {
      return yield* new ConnectionBlockedError({
        reason: "configuration",
        detail: "SSH identity was verified on a different endpoint. Reconnect to verify it again.",
      });
    }
    if (
      verified !== undefined &&
      verified.descriptor.environmentId !== input.expectedEnvironmentId
    ) {
      return yield* environmentMismatchError({
        expected: input.expectedEnvironmentId,
        actual: verified.descriptor.environmentId,
      });
    }
    // The native manager can replace a forward while reusing its URL. Until it
    // provides an attachment lease, SSH must revalidate without the address cache.
    const checked = yield* input.connectionMethod === "ssh"
      ? fetchDescriptor(input.httpBaseUrl, input.connectionMethod).pipe(
          Effect.provideService(HttpClient.HttpClient, httpClient),
          Effect.map((descriptor) => ({ descriptor, fresh: true })),
        )
      : verifyDirectEndpoint(input);
    const descriptor = checked.descriptor;
    if (descriptor.environmentId !== input.expectedEnvironmentId) {
      return yield* environmentMismatchError({
        expected: input.expectedEnvironmentId,
        actual: descriptor.environmentId,
      });
    }
    yield* input.onEndpointVerified?.(descriptor) ?? Effect.void;
    const socketUrl = yield* resolveRemoteWebSocketConnectionUrl({
      wsBaseUrl: input.wsBaseUrl,
      httpBaseUrl: input.httpBaseUrl,
      bearerToken: input.bearerToken,
      clientMetadata: presentation.metadata,
      connectionMethod: input.connectionMethod,
      ...directRequestTimeout(input.httpBaseUrl, input.connectionMethod),
    }).pipe(
      Effect.mapError(mapRemoteEnvironmentError),
      Effect.provideService(HttpClient.HttpClient, httpClient),
    );
    return {
      environmentId: descriptor.environmentId,
      label: descriptor.label,
      httpBaseUrl: input.httpBaseUrl,
      socketUrl,
      httpAuthorization: {
        _tag: "Bearer" as const,
        token: input.bearerToken,
      },
      ...(checked.fresh
        ? { verifiedEndpoint: { httpBaseUrl: input.httpBaseUrl, descriptor } }
        : {}),
    };
  });

  const createDpopSocketUrl = Effect.fn("clientRuntime.connection.remote.createDpopSocketUrl")(
    function* (
      token: TokenStore.RemoteDpopAccessToken,
      timeoutMs?: number,
      directEndpoint?: { readonly httpBaseUrl: string; readonly wsBaseUrl: string },
    ) {
      const endpoint = directEndpoint ?? token.endpoint;
      return yield* resolveRemoteDpopWebSocketConnectionUrl({
        wsBaseUrl: endpoint.wsBaseUrl,
        httpBaseUrl: endpoint.httpBaseUrl,
        accessToken: token.accessToken,
        createProof: (proof) =>
          signer.createProof(proof).pipe(
            Effect.mapError(
              () =>
                new ConnectionBlockedError({
                  reason: "configuration",
                  detail: "Could not create the websocket authorization proof.",
                }),
            ),
          ),
        clientMetadata: presentation.metadata,
        connectionMethod: directEndpoint === undefined ? "relay" : "direct",
        ...(timeoutMs === undefined ? {} : { timeoutMs }),
      });
    },
    Effect.provideService(HttpClient.HttpClient, httpClient),
  );

  const sessionChanged = () =>
    new ConnectionBlockedError({
      reason: "authentication",
      detail: "Your cloud sign-in changed. Sign in again to authorize the environment.",
    });

  // A missing identity before the attempt captures one means the cloud session
  // is still loading, not a sign-out. Only a captured identity that goes away
  // or changes is evidence of one.
  const sessionPending = () =>
    new ConnectionTransientError({
      reason: "session-pending",
      detail: "Waiting for the GOAT Connect sign-in to load.",
    });

  const assertSession = Effect.fnUntraced(function* (
    identity: ClientCapabilities.CloudSessionIdentity,
  ) {
    const current = yield* cloudSession.identity;
    if (Option.isNone(current) || current.value !== identity) {
      return yield* sessionChanged();
    }
  });

  // Called under tokenLock so a late rejection cannot remove a newer credential.
  const removeRejectedToken = Effect.fnUntraced(function* (
    environmentId: EnvironmentId,
    accessToken: string,
  ) {
    const cached = yield* tokenStore.get(environmentId);
    if (Option.isSome(cached) && cached.value.accessToken === accessToken) {
      yield* tokenStore.remove(environmentId);
      tokenOwners.delete(environmentId);
    }
  });

  const obtainBootstrap = Effect.fn("relay.connection.bootstrap.obtain")(function* (
    environmentId: EnvironmentId,
    identity: ClientCapabilities.CloudSessionIdentity,
  ) {
    yield* assertSession(identity);
    const clerkToken = yield* cloudSession.clerkToken.pipe(
      Effect.withSpan("relay.connection.cloudSessionToken.resolve"),
    );
    const deviceId = yield* deviceIdentity.deviceId.pipe(
      Effect.withSpan("relay.connection.deviceIdentity.resolve"),
    );
    yield* assertSession(identity);
    const connected = yield* relay
      .connectEnvironment({
        clerkToken,
        scopes: [RelayEnvironmentConnectScope],
        environmentId,
        ...(Option.isSome(deviceId) ? { deviceId: deviceId.value } : {}),
      })
      .pipe(Effect.mapError(mapManagedRelayError));
    if (connected.environmentId !== environmentId) {
      return yield* environmentMismatchError({
        expected: environmentId,
        actual: connected.environmentId,
      });
    }
    yield* assertSession(identity);
    return connected;
  });

  const exchangeDpopToken = Effect.fn("clientRuntime.connection.remote.exchangeDpopToken")(
    function* (
      environmentId: EnvironmentId,
      thumbprint: string,
      identity: ClientCapabilities.CloudSessionIdentity,
    ) {
      const bootstrap = yield* obtainBootstrap(environmentId, identity);
      const descriptor = yield* fetchDescriptor(bootstrap.endpoint.httpBaseUrl, "relay").pipe(
        Effect.provideService(HttpClient.HttpClient, httpClient),
        Effect.withSpan("environment.authorization.descriptor"),
      );
      if (descriptor.environmentId !== environmentId) {
        return yield* environmentMismatchError({
          expected: environmentId,
          actual: descriptor.environmentId,
        });
      }
      const bootstrapProof = yield* signer
        .createProof({
          method: "POST",
          url: environmentEndpointUrl(bootstrap.endpoint.httpBaseUrl, "/oauth/token"),
        })
        .pipe(
          Effect.mapError(
            () =>
              new ConnectionBlockedError({
                reason: "configuration",
                detail: "Could not create the environment authorization proof.",
              }),
          ),
        );
      yield* assertSession(identity);
      const access = yield* exchangeRemoteDpopAccessToken({
        httpBaseUrl: bootstrap.endpoint.httpBaseUrl,
        credential: bootstrap.credential,
        dpopProof: bootstrapProof,
        clientMetadata: presentation.metadata,
      }).pipe(
        Effect.mapError(mapRemoteDpopEnvironmentError),
        Effect.provideService(HttpClient.HttpClient, httpClient),
        Effect.withSpan("environment.authorization.accessToken.exchange"),
      );
      const issuedAt = yield* Clock.currentTimeMillis;
      const token = new TokenStore.RemoteDpopAccessToken({
        environmentId: descriptor.environmentId,
        accountId: identity.accountId,
        label: descriptor.label,
        endpoint: bootstrap.endpoint,
        accessToken: access.access_token,
        expiresAtEpochMs: issuedAt + access.expires_in * 1_000,
        dpopThumbprint: thumbprint,
      });
      return { token, descriptor };
    },
  );

  const getDpopToken = Effect.fn("clientRuntime.connection.remote.getDpopToken")(function* (
    input: Parameters<RemoteEnvironmentAuthorization["Service"]["authorizeDpopHttp"]>[0],
  ) {
    if (!isGoatConnectEnabled()) return yield* connectDisabled();
    const session = yield* cloudSession.identity;
    if (Option.isNone(session)) {
      return yield* sessionPending();
    }
    const identity = session.value;
    const thumbprint = yield* signer.thumbprint.pipe(
      Effect.mapError(
        () =>
          new ConnectionBlockedError({
            reason: "configuration",
            detail: "Could not load the environment authorization key.",
          }),
      ),
      Effect.withSpan("environment.authorization.dpopKey.resolve"),
    );
    const selected = yield* tokenLock.withPermits(1)(
      Effect.gen(function* () {
        yield* assertSession(identity);
        const now = yield* Clock.currentTimeMillis;
        const cached = yield* tokenStore
          .get(input.expectedEnvironmentId)
          .pipe(Effect.withSpan("environment.authorization.accessToken.cache"));
        const owner = tokenOwners.get(input.expectedEnvironmentId);
        if (
          Option.isSome(cached) &&
          cached.value.environmentId === input.expectedEnvironmentId &&
          cached.value.accountId === identity.accountId &&
          cached.value.dpopThumbprint === thumbprint &&
          cached.value.expiresAtEpochMs > now + DPOP_ACCESS_TOKEN_REFRESH_SKEW_MS &&
          cached.value.accessToken !== input.rejectedAccessToken &&
          (owner?.accessToken !== cached.value.accessToken || owner.identity === identity)
        ) {
          tokenOwners.set(input.expectedEnvironmentId, {
            accessToken: cached.value.accessToken,
            identity,
          });
          return {
            issued: Effect.succeed<IssuedDpopToken>({ token: cached.value }),
            fromCache: true,
          };
        }
        if (input.rejectedAccessToken !== undefined) {
          yield* removeRejectedToken(input.expectedEnvironmentId, input.rejectedAccessToken);
        }
        const pending = pendingTokens.get(input.expectedEnvironmentId);
        if (pending?.identity === identity && pending.thumbprint === thumbprint) {
          return { issued: pending.issued, fromCache: false };
        }

        const id = {};
        const fiber = yield* exchangeDpopToken(
          input.expectedEnvironmentId,
          thumbprint,
          identity,
        ).pipe(
          Effect.flatMap((issued) =>
            tokenLock.withPermits(1)(
              Effect.gen(function* () {
                const { token } = issued;
                yield* assertSession(identity);
                yield* tokenStore
                  .put(token)
                  .pipe(Effect.withSpan("environment.authorization.accessToken.persist"));
                const current = yield* cloudSession.identity;
                if (Option.isNone(current) || current.value !== identity) {
                  yield* removeRejectedToken(input.expectedEnvironmentId, token.accessToken);
                  return yield* sessionChanged();
                }
                tokenOwners.set(input.expectedEnvironmentId, {
                  accessToken: token.accessToken,
                  identity,
                });
                if (pendingTokens.get(input.expectedEnvironmentId)?.id === id) {
                  pendingTokens.delete(input.expectedEnvironmentId);
                }
                return issued;
              }),
            ),
          ),
          Effect.timeoutOrElse({
            duration: DPOP_AUTHORIZATION_TIMEOUT_MS,
            orElse: () =>
              Effect.fail(
                new ConnectionTransientError({
                  reason: "timeout",
                  detail: "Timed out renewing the environment credential.",
                }),
              ),
          }),
          Effect.ensuring(
            tokenLock.withPermits(1)(
              Effect.sync(() => {
                if (pendingTokens.get(input.expectedEnvironmentId)?.id === id) {
                  pendingTokens.delete(input.expectedEnvironmentId);
                }
              }),
            ),
          ),
          // One caller's timeout must not cancel renewal for other HTTP requests.
          Effect.forkIn(serviceScope),
        );
        const issued = Fiber.join(fiber);
        pendingTokens.set(input.expectedEnvironmentId, { id, identity, thumbprint, issued });
        return { issued, fromCache: false };
      }),
    );
    yield* Effect.annotateCurrentSpan({
      "connection.remote_token_cache": selected.fromCache ? "hit" : "miss",
    });
    const issued = yield* selected.issued;
    yield* assertSession(identity);
    return { ...issued, fromCache: selected.fromCache, identity };
  });

  const httpAuthorization = (
    token: TokenStore.RemoteDpopAccessToken,
    httpBaseUrl = token.endpoint.httpBaseUrl,
  ): AuthorizedRemoteHttpEnvironment => ({
    environmentId: token.environmentId,
    label: token.label,
    httpBaseUrl,
    httpAuthorization: {
      _tag: "Dpop",
      accessToken: token.accessToken,
      expiresAtEpochMs: token.expiresAtEpochMs,
    },
  });

  const authorizeDpop = Effect.fn("clientRuntime.connection.remote.authorizeDpop")(function* (
    input: Parameters<RemoteEnvironmentAuthorization["Service"]["authorizeDpop"]>[0],
  ) {
    if (!isGoatConnectEnabled()) return yield* connectDisabled();
    const endpoint = input.directEndpoint;
    const connectionMethod = endpoint === undefined ? "relay" : "direct";
    const checked =
      endpoint === undefined
        ? undefined
        : yield* verifyDirectEndpoint({
            expectedEnvironmentId: input.expectedEnvironmentId,
            httpBaseUrl: endpoint.httpBaseUrl,
            connectionMethod: "direct",
          });
    const authorized = (
      token: TokenStore.RemoteDpopAccessToken,
      socketUrl: string,
      descriptor?: ExecutionEnvironmentDescriptor,
    ) => ({
      ...httpAuthorization(token, endpoint?.httpBaseUrl),
      socketUrl,
      ...(descriptor === undefined ? {} : { descriptor }),
      ...(endpoint !== undefined && checked?.fresh === true
        ? {
            verifiedEndpoint: { httpBaseUrl: endpoint.httpBaseUrl, descriptor: checked.descriptor },
          }
        : {}),
    });
    const openSocket = Effect.fnUntraced(function* (issued: IssuedDpopToken, timeoutMs?: number) {
      const socket = createDpopSocketUrl(issued.token, timeoutMs, endpoint).pipe(Effect.result);
      const known = endpoint === undefined ? issued.descriptor : checked?.descriptor;
      if (!input.readDescriptor || known !== undefined) {
        return Result.map(yield* socket, (socketUrl) =>
          authorized(issued.token, socketUrl, input.readDescriptor ? known : undefined),
        );
      }
      const reading = yield* fetchDescriptor(issued.token.endpoint.httpBaseUrl, "relay").pipe(
        Effect.provideService(HttpClient.HttpClient, httpClient),
        Effect.forkChild,
      );
      const result = yield* socket;
      if (Result.isFailure(result)) {
        yield* Fiber.interrupt(reading);
        return Result.fail(result.failure);
      }
      const descriptor = yield* Fiber.join(reading);
      if (descriptor.environmentId !== input.expectedEnvironmentId) {
        return yield* environmentMismatchError({
          expected: input.expectedEnvironmentId,
          actual: descriptor.environmentId,
        });
      }
      return Result.succeed(authorized(issued.token, result.success, descriptor));
    });
    let selected = yield* getDpopToken(input);
    if (selected.fromCache) {
      const cachedSocket = yield* openSocket(selected, CACHED_ENDPOINT_SOCKET_TIMEOUT_MS);
      if (Result.isSuccess(cachedSocket)) {
        yield* assertSession(selected.identity);
        return cachedSocket.success;
      }
      if (cachedSocket.failure._tag === "ConnectionBlockedError") {
        return yield* mapDpopSocketError(cachedSocket.failure, connectionMethod);
      }
      // An unreachable direct address says nothing about the token, so keep
      // it for the GOAT Connect route rather than forcing a relay round trip.
      if (endpoint !== undefined && cachedSocket.failure._tag !== "EnvironmentAuthInvalidError") {
        return yield* mapDpopSocketError(cachedSocket.failure, connectionMethod);
      }
      yield* assertSession(selected.identity);
      selected = yield* getDpopToken({
        ...input,
        rejectedAccessToken: selected.token.accessToken,
      });
    }
    const socket = yield* openSocket(selected);
    if (Result.isFailure(socket)) {
      if (endpoint === undefined || socket.failure._tag === "ConnectionBlockedError") {
        yield* tokenLock.withPermits(1)(
          removeRejectedToken(input.expectedEnvironmentId, selected.token.accessToken),
        );
      }
      return yield* mapDpopSocketError(socket.failure, connectionMethod);
    }
    yield* assertSession(selected.identity);
    return socket.success;
  });

  return RemoteEnvironmentAuthorization.of({
    authorizeBearer,
    // Untraced because route and host checks run on every health probe.
    rememberCheckedDescriptor: Effect.fnUntraced(function* (httpBaseUrl, descriptor, keepsItsHost) {
      checkedDescriptors.delete(httpBaseUrl);
      if (Option.isNone(descriptor) || !keepsItsHost) return;
      const checkedAt = yield* Clock.monotonicTimeNanos;
      for (const [url, checked] of checkedDescriptors) {
        if (checkedAt - checked.checkedAt > CHECKED_DESCRIPTOR_TTL_NANOS)
          checkedDescriptors.delete(url);
      }
      if (checkedDescriptors.size >= CHECKED_DESCRIPTOR_MAX_ENTRIES) {
        const oldest = checkedDescriptors.keys().next();
        if (!oldest.done) checkedDescriptors.delete(oldest.value);
      }
      checkedDescriptors.set(httpBaseUrl, { descriptor: descriptor.value, checkedAt });
    }),
    authorizeDpop: Effect.fn("environment.authorization")(function (input) {
      return authorizeDpop(input);
    }),
    // The relay tracer must wrap span creation, not just the token request.
    authorizeDpopHttp: Effect.fnUntraced(function* (input) {
      if (!isGoatConnectEnabled()) return yield* connectDisabled();
      if (input.directEndpoint !== undefined)
        yield* verifyDirectEndpoint({
          expectedEnvironmentId: input.expectedEnvironmentId,
          httpBaseUrl: input.directEndpoint.httpBaseUrl,
          connectionMethod: "direct",
        });
      return yield* getDpopToken(input).pipe(
        Effect.map(({ token }) => httpAuthorization(token, input.directEndpoint?.httpBaseUrl)),
        Effect.withSpan("environment.authorization.http"),
        withRelayClientTracing,
      );
    }),
  });
});

export const layer = Layer.effect(RemoteEnvironmentAuthorization, make);
