import { vi } from "vite-plus/test";

vi.mock("@goat2/client/goat-connect", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat2/client/goat-connect")>()),
  isGoatConnectEnabled: () => true,
}));

import { EnvironmentId } from "@goat2/contracts";
import { RelayEnvironmentConnectScope, RelayEnvironmentStatusScope } from "@goat2/contracts/relay";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as TestClock from "effect/testing/TestClock";

import { RELAY_GATEWAY_TIMEOUT_MESSAGE, relayRequestFailureDetail } from "./errorPresentation.ts";
import * as ManagedRelay from "./managedRelay.ts";
import * as RpcHttp from "../rpc/http.ts";

function layerManagedRelayTest(
  fetchFn: typeof globalThis.fetch,
  relayUrl = "https://relay.example.test",
  accessTokenStore?: ManagedRelay.ManagedRelayAccessTokenStore,
) {
  const layerHttpClient = RpcHttp.layerRemoteHttpClient(fetchFn);
  const layerSigner = Layer.succeed(
    ManagedRelay.ManagedRelayDpopSigner,
    ManagedRelay.ManagedRelayDpopSigner.of({
      thumbprint: Effect.succeed("client-thumbprint"),
      createProof: (input: ManagedRelay.ManagedRelayDpopProofInput) =>
        Effect.succeed(`proof:${input.url}`),
    }),
  );
  return ManagedRelay.layer({
    relayUrl,
    clientId: "goat-mobile",
    ...(accessTokenStore ? { accessTokenStore } : {}),
  }).pipe(Layer.provide(layerSigner), Layer.provide(layerHttpClient));
}

function clerkToken(subject: string, nonce: string): string {
  const encode = (value: unknown) =>
    btoa(JSON.stringify(value)).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
  return `${encode({ alg: "none" })}.${encode({ sub: subject, nonce })}.signature`;
}

describe("ManagedRelayClient", () => {
  it.effect("rejects unsafe relay URLs before sending credentials", () => {
    let requestCount = 0;
    const fetchFn = (() => {
      requestCount += 1;
      return Promise.resolve(Response.json({}));
    }) satisfies typeof globalThis.fetch;

    return Effect.gen(function* () {
      const relayClient = yield* ManagedRelay.ManagedRelayClient;
      const error = yield* relayClient
        .listEnvironments({ clerkToken: "clerk-token" })
        .pipe(Effect.flip);

      expect(error).toMatchObject({
        _tag: "ManagedRelayUrlInvalidError",
        relayUrl: "http://relay.example.test",
        message: "Relay URL must be a secure absolute HTTPS origin.",
      });
      expect(requestCount).toBe(0);
    }).pipe(Effect.provide(layerManagedRelayTest(fetchFn, "http://relay.example.test")));
  });

  it.effect("uses a cached token while another scope waits for an exchange", () => {
    const exchangeStarted = Promise.withResolvers<void>();
    const releaseExchange = Promise.withResolvers<void>();
    let tokenExchangeCount = 0;
    const statusTokens: Array<string | null> = [];
    let persistedTokens: ReadonlyArray<ManagedRelay.ManagedRelayAccessTokenCacheEntry> = [
      {
        accountId: "user-1",
        clientId: "goat-mobile",
        relayUrl: "https://relay.example.test",
        thumbprint: "client-thumbprint",
        scopes: [RelayEnvironmentStatusScope],
        accessToken: "cached-status-token",
        expiresAtMillis: Number.MAX_SAFE_INTEGER,
      },
    ];
    const accessTokenStore: ManagedRelay.ManagedRelayAccessTokenStore = {
      load: Effect.sync(() => persistedTokens),
      save: (entries) =>
        Effect.sync(() => {
          persistedTokens = entries;
        }),
      clear: Effect.sync(() => {
        persistedTokens = [];
      }),
    };
    const fetchFn = ((input, init) => {
      if (String(input).endsWith("/v1/client/dpop-token")) {
        tokenExchangeCount += 1;
        exchangeStarted.resolve();
        return releaseExchange.promise.then(() =>
          Response.json({
            access_token: "expanded-scope-token",
            issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
            token_type: "DPoP",
            expires_in: 1_800,
            scope: `${RelayEnvironmentStatusScope} ${RelayEnvironmentConnectScope}`,
          }),
        );
      }
      statusTokens.push(new Headers(init?.headers).get("authorization"));
      return Promise.resolve(
        Response.json({
          environmentId: "env-1",
          endpoint: {
            httpBaseUrl: "https://desktop.example.test/",
            wsBaseUrl: "wss://desktop.example.test/ws",
            providerKind: "cloudflare_tunnel",
          },
          status: "online",
          checkedAt: "2026-09-04T00:00:00.000Z",
        }),
      );
    }) satisfies typeof globalThis.fetch;

    return Effect.gen(function* () {
      const relayClient = yield* ManagedRelay.ManagedRelayClient;
      const statusInput = {
        clerkToken: clerkToken("user-1", "session-1"),
        scopes: [RelayEnvironmentStatusScope],
        environmentId: EnvironmentId.make("env-1"),
      } as const;
      const expandedScopeInput = {
        ...statusInput,
        scopes: [RelayEnvironmentStatusScope, RelayEnvironmentConnectScope],
      } as const;
      const firstMiss = yield* relayClient
        .getEnvironmentStatus(expandedScopeInput)
        .pipe(Effect.forkChild);
      yield* Effect.promise(() => exchangeStarted.promise);
      const secondMiss = yield* relayClient
        .getEnvironmentStatus(expandedScopeInput)
        .pipe(Effect.forkChild);

      const status = yield* relayClient.getEnvironmentStatus(statusInput);
      expect(status.status).toBe("online");
      expect(statusTokens).toEqual(["DPoP cached-status-token"]);

      releaseExchange.resolve();
      yield* Fiber.join(firstMiss);
      yield* Fiber.join(secondMiss);
      expect(tokenExchangeCount).toBe(1);
      expect(persistedTokens.map((token) => token.accessToken)).toEqual([
        "cached-status-token",
        "expanded-scope-token",
      ]);
      yield* relayClient.resetTokenCache;
      expect(persistedTokens).toEqual([]);
      yield* relayClient.getEnvironmentStatus(expandedScopeInput);
      expect(tokenExchangeCount).toBe(2);
    }).pipe(
      Effect.ensuring(Effect.sync(() => releaseExchange.resolve())),
      Effect.provide(layerManagedRelayTest(fetchFn, undefined, accessTokenStore)),
    );
  });

  it.effect("reuses a persisted token across runtimes and Clerk session token rotation", () => {
    let tokenExchangeCount = 0;
    let persistedTokens: ReadonlyArray<ManagedRelay.ManagedRelayAccessTokenCacheEntry> = [];
    const accessTokenStore: ManagedRelay.ManagedRelayAccessTokenStore = {
      load: Effect.sync(() => persistedTokens),
      save: (entries) =>
        Effect.sync(() => {
          persistedTokens = entries;
        }),
      clear: Effect.sync(() => {
        persistedTokens = [];
      }),
    };
    const fetchFn = ((input) => {
      const url = String(input);
      if (url.endsWith("/v1/client/dpop-token")) {
        tokenExchangeCount += 1;
        return Promise.resolve(
          Response.json({
            access_token: "persisted-relay-token",
            issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
            token_type: "DPoP",
            expires_in: 1_800,
            scope: RelayEnvironmentStatusScope,
          }),
        );
      }
      return Promise.resolve(
        Response.json({
          environmentId: "env-1",
          endpoint: {
            httpBaseUrl: "https://desktop.example.test/",
            wsBaseUrl: "wss://desktop.example.test/ws",
            providerKind: "cloudflare_tunnel",
          },
          status: "online",
          checkedAt: "2026-06-05T20:00:00.000Z",
          descriptor: {
            environmentId: "env-1",
            label: "Desktop",
            platform: { os: "darwin", arch: "arm64" },
            serverVersion: "0.0.0-test",
            capabilities: { repositoryIdentity: true },
          },
        }),
      );
    }) satisfies typeof globalThis.fetch;
    const statusInput = (token: string) =>
      ({
        clerkToken: token,
        scopes: [RelayEnvironmentStatusScope],
        environmentId: EnvironmentId.make("env-1"),
      }) as const;

    return Effect.gen(function* () {
      yield* Effect.gen(function* () {
        const relayClient = yield* ManagedRelay.ManagedRelayClient;
        yield* relayClient.getEnvironmentStatus(statusInput(clerkToken("user-1", "session-1")));
      }).pipe(Effect.provide(layerManagedRelayTest(fetchFn, undefined, accessTokenStore)));

      expect(tokenExchangeCount).toBe(1);
      expect(persistedTokens).toHaveLength(1);

      yield* Effect.gen(function* () {
        const relayClient = yield* ManagedRelay.ManagedRelayClient;
        yield* relayClient.getEnvironmentStatus(statusInput(clerkToken("user-1", "session-2")));
      }).pipe(Effect.provide(layerManagedRelayTest(fetchFn, undefined, accessTokenStore)));

      expect(tokenExchangeCount).toBe(1);
    });
  });

  it.effect.each(["invalid_bearer", "stale_epoch"] as const)(
    "refreshes a persisted DPoP token once for %s",
    (reason) => {
      let tokenExchangeCount = 0;
      const statusTokens: Array<string | null> = [];
      let persistedTokens: ReadonlyArray<ManagedRelay.ManagedRelayAccessTokenCacheEntry> = [
        {
          accountId: "user-1",
          clientId: "goat-mobile",
          relayUrl: "https://relay.example.test",
          thumbprint: "client-thumbprint",
          scopes: [RelayEnvironmentStatusScope],
          accessToken: "stale-relay-token",
          expiresAtMillis: Number.MAX_SAFE_INTEGER,
        },
      ];
      const accessTokenStore: ManagedRelay.ManagedRelayAccessTokenStore = {
        load: Effect.sync(() => persistedTokens),
        save: (entries) =>
          Effect.sync(() => {
            persistedTokens = entries;
          }),
        clear: Effect.sync(() => {
          persistedTokens = [];
        }),
      };
      const fetchFn = ((input, init) => {
        const url = String(input);
        if (url.endsWith("/v1/client/dpop-token")) {
          tokenExchangeCount += 1;
          return Promise.resolve(
            Response.json({
              access_token: "fresh-relay-token",
              issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
              token_type: "DPoP",
              expires_in: 1_800,
              scope: RelayEnvironmentStatusScope,
            }),
          );
        }

        const authorization = new Headers(init?.headers).get("authorization");
        statusTokens.push(authorization);
        if (authorization === "DPoP stale-relay-token") {
          return Promise.resolve(
            Response.json(
              reason === "invalid_bearer"
                ? {
                    _tag: "RelayAuthInvalidError",
                    code: "auth_invalid",
                    reason: "invalid_bearer",
                    traceId: "trace-stale-token",
                  }
                : {
                    _tag: "RelayAccountEpochStaleError",
                    code: "account_epoch_stale",
                    credentialKind: "dpop",
                    action: "refresh_token",
                    traceId: "trace-stale-token",
                  },
              { status: 401 },
            ),
          );
        }
        return Promise.resolve(
          Response.json({
            environmentId: "env-1",
            endpoint: {
              httpBaseUrl: "https://desktop.example.test/",
              wsBaseUrl: "wss://desktop.example.test/ws",
              providerKind: "cloudflare_tunnel",
            },
            status: "online",
            checkedAt: "2026-06-05T20:00:00.000Z",
            descriptor: {
              environmentId: "env-1",
              label: "Desktop",
              platform: { os: "darwin", arch: "arm64" },
              serverVersion: "0.0.0-test",
              capabilities: { repositoryIdentity: true },
            },
          }),
        );
      }) satisfies typeof globalThis.fetch;

      return Effect.gen(function* () {
        const relayClient = yield* ManagedRelay.ManagedRelayClient;
        const result = yield* relayClient.getEnvironmentStatus({
          clerkToken: clerkToken("user-1", "session-1"),
          scopes: [RelayEnvironmentStatusScope],
          environmentId: EnvironmentId.make("env-1"),
        });

        expect(result.status).toBe("online");
        expect(statusTokens).toEqual(["DPoP stale-relay-token", "DPoP fresh-relay-token"]);
        expect(tokenExchangeCount).toBe(1);
        expect(persistedTokens).toMatchObject([
          {
            accessToken: "fresh-relay-token",
          },
        ]);
      }).pipe(Effect.provide(layerManagedRelayTest(fetchFn, undefined, accessTokenStore)));
    },
  );

  it.effect("does not persist tokens when the Clerk subject cannot be decoded", () => {
    let persistedTokens: ReadonlyArray<ManagedRelay.ManagedRelayAccessTokenCacheEntry> = [];
    const accessTokenStore: ManagedRelay.ManagedRelayAccessTokenStore = {
      load: Effect.succeed([]),
      save: (entries) =>
        Effect.sync(() => {
          persistedTokens = entries;
        }),
      clear: Effect.void,
    };
    const fetchFn = ((input) => {
      const url = String(input);
      if (url.endsWith("/v1/client/dpop-token")) {
        return Promise.resolve(
          Response.json({
            access_token: "relay-token",
            issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
            token_type: "DPoP",
            expires_in: 1_800,
            scope: RelayEnvironmentStatusScope,
          }),
        );
      }
      return Promise.resolve(
        Response.json({
          environmentId: "env-1",
          endpoint: {
            httpBaseUrl: "https://desktop.example.test/",
            wsBaseUrl: "wss://desktop.example.test/ws",
            providerKind: "cloudflare_tunnel",
          },
          status: "online",
          checkedAt: "2026-06-05T20:00:00.000Z",
          descriptor: {
            environmentId: "env-1",
            label: "Desktop",
            platform: { os: "darwin", arch: "arm64" },
            serverVersion: "0.0.0-test",
            capabilities: { repositoryIdentity: true },
          },
        }),
      );
    }) satisfies typeof globalThis.fetch;

    return Effect.gen(function* () {
      const relayClient = yield* ManagedRelay.ManagedRelayClient;
      yield* relayClient.getEnvironmentStatus({
        clerkToken: "not-a-jwt",
        scopes: [RelayEnvironmentStatusScope],
        environmentId: EnvironmentId.make("env-1"),
      });

      expect(persistedTokens).toEqual([]);
    }).pipe(Effect.provide(layerManagedRelayTest(fetchFn, undefined, accessTokenStore)));
  });

  it.effect("explains a relay deadline 504 on link and keeps its trace ID", () => {
    const fetchFn = (() =>
      Promise.resolve(
        Response.json(
          { error: "relay_request_deadline_exceeded" },
          {
            status: 504,
            headers: {
              traceparent: "00-4684d7d140f34f0393d42744d240e207-0baf648c44f4bce6-01",
            },
          },
        ),
      )) satisfies typeof globalThis.fetch;

    return Effect.gen(function* () {
      const relayClient = yield* ManagedRelay.ManagedRelayClient;
      const error = yield* relayClient
        .linkEnvironment({
          clerkToken: "clerk-token",
          payload: {
            proof: "link-proof",
            notificationsEnabled: true,
            liveActivitiesEnabled: true,
            managedTunnelsEnabled: true,
          },
        })
        .pipe(Effect.flip);

      expect(error).toMatchObject({
        _tag: "ManagedRelayRequestFailedError",
        status: 504,
        traceId: "4684d7d140f34f0393d42744d240e207",
      });
      expect(
        error._tag === "ManagedRelayRequestFailedError" ? relayRequestFailureDetail(error) : null,
      ).toBe(RELAY_GATEWAY_TIMEOUT_MESSAGE);
    }).pipe(Effect.provide(layerManagedRelayTest(fetchFn)));
  });

  it.effect("accepts generic DPoP errors from relays without the optional reason", () => {
    const fetchFn = (() =>
      Promise.resolve(
        Response.json(
          {
            _tag: "RelayAuthInvalidError",
            code: "auth_invalid",
            reason: "invalid_dpop",
            traceId: "trace-old-relay",
          },
          { status: 401 },
        ),
      )) satisfies typeof globalThis.fetch;

    return Effect.gen(function* () {
      const relayClient = yield* ManagedRelay.ManagedRelayClient;
      const error = yield* relayClient
        .listEnvironments({ clerkToken: "clerk-token" })
        .pipe(Effect.flip);

      expect(error).toMatchObject({
        _tag: "ManagedRelayRequestFailedError",
        traceId: "trace-old-relay",
        relayError: {
          _tag: "RelayAuthInvalidError",
          reason: "invalid_dpop",
        },
      });
      if (
        error._tag === "ManagedRelayRequestFailedError" &&
        error.relayError?._tag === "RelayAuthInvalidError"
      ) {
        expect(error.relayError.dpopFailureReason).toBeUndefined();
      }
    }).pipe(Effect.provide(layerManagedRelayTest(fetchFn)));
  });
});

it.effect(
  "connect cooldown spans targets and manual requests, isolates accounts, and survives a stale-token refresh",
  () => {
    let exchanges = 0;
    let connects = 0;
    const fetchFn: typeof globalThis.fetch = (input) => {
      if (String(input).endsWith("/v1/client/dpop-token"))
        return Promise.resolve(
          Response.json({
            access_token: `token-${++exchanges}`,
            issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
            token_type: "DPoP",
            expires_in: 1800,
            scope: RelayEnvironmentConnectScope,
          }),
        );
      connects++;
      if (connects === 1)
        return Promise.resolve(
          Response.json(
            {
              _tag: "RelayAccountEpochStaleError",
              code: "account_epoch_stale",
              credentialKind: "dpop",
              action: "refresh_token",
              traceId: "fixture",
            },
            { status: 401 },
          ),
        );
      return Promise.resolve(
        Response.json(
          {
            _tag: "RelayRateLimitExceededError",
            code: "rate_limit_exceeded",
            operation: "connect",
            retryAfterSeconds: 60,
            traceId: "fixture",
          },
          { status: 429, headers: { "retry-after": "60" } },
        ),
      );
    };
    return Effect.gen(function* () {
      const client = yield* ManagedRelay.ManagedRelayClient;
      const connect = (account: string, target: string) =>
        client
          .connectEnvironment({
            clerkToken: clerkToken(account, "session"),
            environmentId: EnvironmentId.make(target),
            scopes: [RelayEnvironmentConnectScope],
          })
          .pipe(Effect.flip);
      expect(yield* connect("owner", "a")).toMatchObject({ status: 429, retryAfterMillis: 60000 });
      expect(exchanges).toBe(2);
      expect(connects).toBe(2);
      expect(yield* connect("owner", "b")).toMatchObject({
        status: 429,
        retryAfterMillis: 60000,
        cause: {
          _tag: "RelayRateLimitExceededError",
          operation: "connect",
          retryAfterSeconds: 60,
          traceId: "fixture",
        },
      });
      yield* connect("owner", "a");
      expect(exchanges).toBe(2);
      expect(connects).toBe(2);
      yield* connect("other", "a");
      expect(exchanges).toBe(3);
      expect(connects).toBe(3);
      yield* TestClock.adjust("60 seconds");
      yield* connect("owner", "b");
      expect(connects).toBe(4);
      expect(exchanges).toBe(3);
    }).pipe(Effect.provide(layerManagedRelayTest(fetchFn)));
  },
);

it.effect("suspension denial does not exchange the accepted DPoP token again", () => {
  let exchanges = 0;
  let connects = 0;
  const fetchFn: typeof globalThis.fetch = (input) => {
    if (String(input).endsWith("/v1/client/dpop-token")) {
      exchanges++;
      return Promise.resolve(
        Response.json({
          access_token: "accepted-token",
          issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
          token_type: "DPoP",
          expires_in: 1800,
          scope: RelayEnvironmentConnectScope,
        }),
      );
    }
    connects++;
    return Promise.resolve(
      Response.json(
        {
          _tag: "RelayAccountAccessDeniedError",
          code: "account_access_denied",
          reason: "suspended",
          traceId: "fixture",
        },
        { status: 403 },
      ),
    );
  };
  return Effect.gen(function* () {
    const client = yield* ManagedRelay.ManagedRelayClient;
    for (const environmentId of ["a", "b"])
      expect(
        yield* client
          .connectEnvironment({
            clerkToken: clerkToken("owner", "session"),
            environmentId: EnvironmentId.make(environmentId),
            scopes: [RelayEnvironmentConnectScope],
          })
          .pipe(Effect.flip),
      ).toMatchObject({
        _tag: "ManagedRelayRequestFailedError",
        relayError: {
          _tag: "RelayAccountAccessDeniedError",
          code: "account_access_denied",
          reason: "suspended",
          traceId: "fixture",
        },
      });
    expect(exchanges).toBe(1);
    expect(connects).toBe(2);
  }).pipe(Effect.provide(layerManagedRelayTest(fetchFn)));
});

it.effect(
  "readmission uses the retained signer only for the intended account and cannot leak into a later request",
  () => {
    const bodies: URLSearchParams[] = [];
    const fetchFn = (async (input, init) => {
      const request = new Request(input, init);
      if (!request.url.endsWith("/v1/client/dpop-token")) {
        return Response.json({
          environmentId: "env-1",
          endpoint: {
            httpBaseUrl: "https://desktop.example.test/",
            wsBaseUrl: "wss://desktop.example.test/ws",
            providerKind: "cloudflare_tunnel",
          },
          status: "online",
          checkedAt: "2026-09-04T00:00:00.000Z",
        });
      }
      bodies.push(new URLSearchParams(await request.text()));
      return Promise.resolve(
        Response.json({
          access_token: "readmitted",
          issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
          token_type: "DPoP",
          expires_in: 1800,
          scope: "environment:status",
        }),
      );
    }) satisfies typeof globalThis.fetch;
    return Effect.gen(function* () {
      const client = yield* ManagedRelay.ManagedRelayClient;
      expect(
        (yield* client
          .requestKeyReadmission({
            accountId: "original",
            clerkToken: clerkToken("other", "fresh"),
          })
          .pipe(Effect.result))._tag,
      ).toBe("Failure");
      expect(bodies).toEqual([]);
      yield* client.resetTokenCache;
      yield* client.requestKeyReadmission({
        accountId: "original",
        clerkToken: clerkToken("original", "fresh-mfa"),
      });
      expect(bodies).toHaveLength(1);
      expect(bodies[0]?.get("readmitClientKey")).toBe("true");
      expect(bodies[0]?.get("subject_token")).toBe(clerkToken("original", "fresh-mfa"));
      yield* client.resetTokenCache;
      yield* client.getEnvironmentStatus({
        clerkToken: clerkToken("original", "later"),
        scopes: [RelayEnvironmentStatusScope],
        environmentId: EnvironmentId.make("env-1"),
      });
      expect(bodies[1]?.get("readmitClientKey")).toBe("false");
    }).pipe(Effect.provide(layerManagedRelayTest(fetchFn)));
  },
);
