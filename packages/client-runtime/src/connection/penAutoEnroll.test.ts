import { EnvironmentId, type ServerConfig, type ServerPenClientEndpoint } from "@goat/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import * as ClientCapabilities from "../platform/capabilities.ts";
import { layerRemoteHttpClient } from "../rpc/http.ts";
import {
  BearerConnectionProfile,
  HubProxyConnectionProfile,
  PenConnectionCredential,
  PenConnectionProfile,
  type ConnectionCatalogEntry,
  type ConnectionCredential,
  type ConnectionRegistration,
} from "./catalog.ts";
import { ConnectionCredentialStore } from "./credentialStore.ts";
import {
  BearerConnectionTarget,
  ConnectionBlockedError,
  HubProxyConnectionTarget,
  PenConnectionTarget,
  hubProxyConnectionId,
  penClientConnectionId,
  type PreparedConnection,
} from "./model.ts";
import {
  enrollEnvironmentOverPen,
  penAutoEnrollAttemptKey,
  penEndpointMatchesEntry,
  watchPenAutoEnroll,
} from "./penAutoEnroll.ts";
import { PenTransportRegistry, makePenTransportRegistry } from "./penTransport.ts";
import { EnvironmentRegistry } from "./registry.ts";
import { connectionRoutes } from "./routes.ts";
import { makeHarness } from "./registry.testkit.ts";

const ENVIRONMENT_ID = EnvironmentId.make("env-auto-1");
const NODE_ID = "bcdefghijklmnopqrstuvwxyza";
const ENDPOINT: ServerPenClientEndpoint = {
  nodeId: NODE_ID,
  serverNoisePub: "E".repeat(43),
  relays: ["wss://pen-relay.pos090001.workers.dev"],
};

const BEARER_ENTRY: ConnectionCatalogEntry = {
  target: new BearerConnectionTarget({
    environmentId: ENVIRONMENT_ID,
    label: "Work Mac",
    connectionId: "lan-1",
  }),
  profile: Option.some(
    new BearerConnectionProfile({
      connectionId: "lan-1",
      environmentId: ENVIRONMENT_ID,
      label: "Work Mac",
      httpBaseUrl: "http://192.168.1.50:3773/",
      wsBaseUrl: "ws://192.168.1.50:3773/",
    }),
  ),
  enabled: true,
};

const PREPARED_DIRECT: PreparedConnection = {
  environmentId: ENVIRONMENT_ID,
  label: "Work Mac",
  httpBaseUrl: "http://192.168.1.50:3773/",
  socketUrl: "ws://192.168.1.50:3773/ws",
  httpAuthorization: { _tag: "Bearer", token: "active-session-token" },
  target: BEARER_ENTRY.target,
};

const deterministicRandom = (seed: number) => (length: number) => {
  const bytes = new Uint8Array(length);
  for (let i = 0; i < length; i += 1) bytes[i] = (seed + i * 29) & 0xff;
  return bytes;
};

describe("Pen auto-enrollment", () => {
  it.effect(
    "enrolls a fresh X25519 key over the active session and registers PenConnectionTarget",
    () =>
      Effect.gen(function* () {
        const enrolledRequests: Array<{
          readonly url: string;
          readonly auth: string | null;
          readonly body: Record<string, unknown>;
        }> = [];
        const registered = yield* Ref.make<Array<ConnectionRegistration>>([]);
        const credentials = new Map<string, ConnectionCredential>();

        const layer = Layer.mergeAll(
          layerRemoteHttpClient((async (input: RequestInfo | URL, init?: RequestInit) => {
            const headers = new Headers(init?.headers);
            const rawBody =
              typeof init?.body === "string"
                ? init.body
                : init?.body instanceof Uint8Array
                  ? new TextDecoder().decode(init.body)
                  : "{}";
            enrolledRequests.push({
              url: String(input),
              auth: headers.get("authorization"),
              body: JSON.parse(rawBody) as Record<string, unknown>,
            });
            return new Response(JSON.stringify({ deviceId: "pen-dev-42" }), {
              status: 200,
              headers: { "content-type": "application/json" },
            });
          }) as typeof fetch),
          Layer.succeed(ClientCapabilities.ClientPresentation, {
            metadata: {
              surface: "mobile",
              label: "Jun's iPhone",
            },
          }),
          Layer.succeed(ConnectionCredentialStore, {
            get: (id) => Effect.sync(() => Option.fromUndefinedOr(credentials.get(id))),
            put: (id, cred) =>
              Effect.sync(() => {
                credentials.set(id, cred);
              }),
            remove: (id) =>
              Effect.sync(() => {
                credentials.delete(id);
              }),
          }),
          Layer.succeed(EnvironmentRegistry, {
            register: (registration: ConnectionRegistration) =>
              Ref.update(registered, (list) => [...list, registration]).pipe(Effect.as(true)),
          } as unknown as EnvironmentRegistry["Service"]),
        );

        const didEnroll = yield* enrollEnvironmentOverPen({
          environmentId: ENVIRONMENT_ID,
          entry: BEARER_ENTRY,
          prepared: PREPARED_DIRECT,
          endpoint: ENDPOINT,
          random: deterministicRandom(11),
        }).pipe(Effect.provide(layer));

        expect(didEnroll).toBe(true);
        expect(enrolledRequests).toHaveLength(1);
        const firstRequest = enrolledRequests[0];
        expect(firstRequest?.url).toBe("http://192.168.1.50:3773/api/pen/clients/enroll");
        expect(firstRequest?.auth).toBe("Bearer active-session-token");
        expect(firstRequest?.body["label"]).toBe("Jun's iPhone");
        const enrolledNoisePub = firstRequest?.body["noisePub"];
        expect(typeof enrolledNoisePub).toBe("string");
        expect(typeof enrolledNoisePub === "string" ? enrolledNoisePub.length : 0).toBe(43);

        const saved = yield* Ref.get(registered);
        expect(saved).toHaveLength(1);
        const reg = saved[0]!;
        expect(reg._tag).toBe("PenConnectionRegistration");
        if (reg._tag === "PenConnectionRegistration") {
          expect(reg.target.connectionId).toBe(penClientConnectionId(NODE_ID));
          expect(reg.profile.nodeId).toBe(NODE_ID);
          expect(reg.profile.serverNoisePub).toBe(ENDPOINT.serverNoisePub);
          expect(reg.profile.relays).toEqual(ENDPOINT.relays);
          expect(reg.profile.deviceId).toBe("pen-dev-42");
          expect(reg.credential.clientPublicKey).toBe(enrolledRequests[0]?.body["noisePub"]);
          expect(reg.credential.clientSecretKey.length).toBe(43);
          expect(reg.credential.deviceId).toBe("pen-dev-42");
        }
      }),
  );

  it.effect(
    "skips enrollment when entry already has a matching Pen route and reuses existing key when relays change",
    () =>
      Effect.gen(function* () {
        const connectionId = penClientConnectionId(NODE_ID);
        const existingCredential = new PenConnectionCredential({
          clientSecretKey: "S".repeat(43),
          clientPublicKey: "P".repeat(43),
          deviceId: "pen-dev-old",
        });
        const existingEntry: ConnectionCatalogEntry = {
          ...BEARER_ENTRY,
          alternateRoutes: [
            {
              target: new PenConnectionTarget({
                environmentId: ENVIRONMENT_ID,
                label: "Work Mac",
                connectionId,
              }),
              profile: Option.some(
                new PenConnectionProfile({
                  connectionId,
                  environmentId: ENVIRONMENT_ID,
                  label: "Work Mac",
                  nodeId: NODE_ID,
                  serverNoisePub: ENDPOINT.serverNoisePub,
                  relays: [...ENDPOINT.relays],
                  deviceId: "pen-dev-old",
                }),
              ),
            },
          ],
        };

        expect(penEndpointMatchesEntry(existingEntry, ENDPOINT)).toBe(true);
        const updatedEndpoint: ServerPenClientEndpoint = {
          ...ENDPOINT,
          relays: ["wss://158-180-76-7.sslip.io"],
        };
        expect(penEndpointMatchesEntry(existingEntry, updatedEndpoint)).toBe(false);
        expect(penAutoEnrollAttemptKey(ENVIRONMENT_ID, ENDPOINT)).not.toBe(
          penAutoEnrollAttemptKey(ENVIRONMENT_ID, updatedEndpoint),
        );

        let postedNoisePub: unknown;
        const registered = yield* Ref.make<Array<ConnectionRegistration>>([]);
        const layer = Layer.mergeAll(
          layerRemoteHttpClient((async (_input: RequestInfo | URL, init?: RequestInit) => {
            const rawBody =
              typeof init?.body === "string"
                ? init.body
                : init?.body instanceof Uint8Array
                  ? new TextDecoder().decode(init.body)
                  : "{}";
            postedNoisePub = (JSON.parse(rawBody) as Record<string, unknown>)["noisePub"];
            return new Response(JSON.stringify({ deviceId: "pen-dev-new" }), {
              status: 200,
              headers: { "content-type": "application/json" },
            });
          }) as typeof fetch),
          Layer.succeed(ClientCapabilities.ClientPresentation, { metadata: { surface: "mobile" } }),
          Layer.succeed(ConnectionCredentialStore, {
            get: () => Effect.succeedSome(existingCredential),
            put: () => Effect.void,
            remove: () => Effect.void,
          }),
          Layer.succeed(EnvironmentRegistry, {
            register: (registration: ConnectionRegistration) =>
              Ref.update(registered, (list) => [...list, registration]).pipe(Effect.as(true)),
          } as unknown as EnvironmentRegistry["Service"]),
        );

        // Matching endpoint is a no-op.
        expect(
          yield* enrollEnvironmentOverPen({
            environmentId: ENVIRONMENT_ID,
            entry: existingEntry,
            prepared: PREPARED_DIRECT,
            endpoint: ENDPOINT,
          }).pipe(Effect.provide(layer)),
        ).toBe(false);

        // Changed relays re-enroll with the existing client keypair.
        expect(
          yield* enrollEnvironmentOverPen({
            environmentId: ENVIRONMENT_ID,
            entry: existingEntry,
            prepared: PREPARED_DIRECT,
            endpoint: updatedEndpoint,
          }).pipe(Effect.provide(layer)),
        ).toBe(true);
        expect(postedNoisePub).toBe(existingCredential.clientPublicKey);
      }),
  );

  it.effect("watchPenAutoEnroll deduplicates failed attempts so a 404 host is never spammed", () =>
    Effect.gen(function* () {
      let enrollCalls = 0;
      const firstEnrollAttempted = yield* Deferred.make<void>();
      const configWithPen = {
        environment: {
          environmentId: ENVIRONMENT_ID,
          label: "Work Mac",
          platform: { os: "darwin", arch: "arm64" },
          capabilities: {},
        },
        penClientEndpoint: ENDPOINT,
      } as unknown as ServerConfig;

      const harness = yield* makeHarness(
        [BEARER_ENTRY.target],
        [Option.getOrThrow(BEARER_ENTRY.profile)],
        [],
        {
          directEndpoints: [],
          configEvents: Stream.make(
            { version: 1 as const, type: "snapshot" as const, config: configWithPen },
            { version: 1 as const, type: "snapshot" as const, config: { ...configWithPen } },
          ),
        },
      );

      const httpLayer = layerRemoteHttpClient((async () => {
        enrollCalls += 1;
        Deferred.doneUnsafe(firstEnrollAttempted, Exit.void);
        return new Response("Not Found", { status: 404 });
      }) as typeof fetch);

      const envLayer = Layer.mergeAll(
        harness.layer,
        httpLayer,
        Layer.succeed(ConnectionCredentialStore, {
          get: () => Effect.succeedNone,
          put: () => Effect.void,
          remove: () => Effect.void,
        }),
        Layer.succeed(ClientCapabilities.ClientPresentation, { metadata: { surface: "mobile" } }),
      );

      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry;
        yield* registry.start;
        const watcher = yield* watchPenAutoEnroll.pipe(Effect.forkScoped);
        yield* Deferred.await(firstEnrollAttempted);
        yield* Fiber.interrupt(watcher);
        expect(enrollCalls).toBe(1);
      }).pipe(Effect.provide(envLayer));
    }),
  );

  it.effect(
    "retries Pen auto-enrollment after the 60s cooldown following a transient failure and succeeds",
    () =>
      Effect.gen(function* () {
        let primaryEndpointCalls = 0;
        const cooldownVerified = yield* Deferred.make<void>();
        const allowRetrySnapshot = yield* Deferred.make<void>();
        const retryCompleted = yield* Deferred.make<void>();

        const configWithEndpoint = (endpoint: ServerPenClientEndpoint) =>
          ({
            environment: {
              environmentId: ENVIRONMENT_ID,
              label: "Work Mac",
              platform: { os: "darwin", arch: "arm64" },
              capabilities: {},
            },
            penClientEndpoint: endpoint,
          }) as unknown as ServerConfig;

        const probeEndpoint: ServerPenClientEndpoint = {
          ...ENDPOINT,
          relays: ["wss://158-180-76-7.sslip.io"],
        };
        const configEvents = Stream.concat(
          Stream.make(
            {
              version: 1 as const,
              type: "snapshot" as const,
              config: configWithEndpoint(ENDPOINT),
            },
            // Immediate duplicate during the 60s cooldown must be skipped.
            {
              version: 1 as const,
              type: "snapshot" as const,
              config: configWithEndpoint(ENDPOINT),
            },
            // Distinct endpoint processed in strict FIFO order proves the duplicate above finished.
            {
              version: 1 as const,
              type: "snapshot" as const,
              config: configWithEndpoint(probeEndpoint),
            },
          ),
          Stream.concat(
            Stream.fromEffect(Deferred.await(allowRetrySnapshot)).pipe(
              Stream.map(() => ({
                version: 1 as const,
                type: "snapshot" as const,
                config: configWithEndpoint(ENDPOINT),
              })),
            ),
            Stream.never,
          ),
        );

        const harness = yield* makeHarness(
          [BEARER_ENTRY.target],
          [Option.getOrThrow(BEARER_ENTRY.profile)],
          [],
          {
            directEndpoints: [],
            configEvents,
          },
        );

        let sawProbeAttempt = false;
        const httpLayer = layerRemoteHttpClient((async () => {
          if (primaryEndpointCalls === 0) {
            primaryEndpointCalls += 1;
            return new Response("Service Unavailable", { status: 503 });
          }
          if (!sawProbeAttempt) {
            sawProbeAttempt = true;
            Deferred.doneUnsafe(cooldownVerified, Exit.void);
            return new Response("Not Found", { status: 404 });
          }
          primaryEndpointCalls += 1;
          Deferred.doneUnsafe(retryCompleted, Exit.void);
          return new Response(JSON.stringify({ deviceId: "pen-dev-recovered" }), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        }) as typeof fetch);

        const envLayer = Layer.mergeAll(
          harness.layer,
          httpLayer,
          Layer.succeed(ConnectionCredentialStore, {
            get: () => Effect.succeedNone,
            put: () => Effect.void,
            remove: () => Effect.void,
          }),
          Layer.succeed(ClientCapabilities.ClientPresentation, { metadata: { surface: "mobile" } }),
        );

        yield* Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry;
          yield* registry.start;
          const watcher = yield* watchPenAutoEnroll.pipe(Effect.forkScoped);

          yield* Deferred.await(cooldownVerified);
          expect(primaryEndpointCalls).toBe(1);

          yield* TestClock.adjust("60 seconds");
          yield* Deferred.succeed(allowRetrySnapshot, undefined);
          yield* Deferred.await(retryCompleted);

          // Wait until the successful enrollment commits into registry.entries.
          const enrolledEntry = yield* SubscriptionRef.changes(registry.entries).pipe(
            Stream.map((entries) => entries.get(ENVIRONMENT_ID)),
            Stream.filter(
              (entry): entry is ConnectionCatalogEntry =>
                entry !== undefined && penEndpointMatchesEntry(entry, ENDPOINT),
            ),
            Stream.runHead,
          );
          expect(Option.isSome(enrolledEntry)).toBe(true);
          expect(primaryEndpointCalls).toBe(2);

          yield* Fiber.interrupt(watcher);
        }).pipe(Effect.provide(envLayer));
      }),
  );

  it.effect(
    "re-enrolls automatically and clears refusal when a previously enrolled Pen route gets auth-refused and reconnects over Direct/HubProxy",
    () =>
      Effect.gen(function* () {
        let enrollCalls = 0;
        const firstEnrolled = yield* Deferred.make<void>();
        const secondEnrolled = yield* Deferred.make<void>();
        const configWithPen = {
          environment: {
            environmentId: ENVIRONMENT_ID,
            label: "Work Mac",
            platform: { os: "darwin", arch: "arm64" },
            capabilities: {},
          },
          penClientEndpoint: ENDPOINT,
        } as unknown as ServerConfig;

        let penRefuseActive = false;
        const penTransport = makePenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused");
          },
        });
        const hubEnvId = EnvironmentId.make("hub-env-1");
        const hubRouteConnectionId = hubProxyConnectionId(hubEnvId, "node-1");
        const hubTarget = new HubProxyConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "Work Mac",
          connectionId: hubRouteConnectionId,
        });
        const hubProfile = new HubProxyConnectionProfile({
          connectionId: hubRouteConnectionId,
          environmentId: ENVIRONMENT_ID,
          label: "Work Mac",
          hubEnvironmentId: hubEnvId,
          hubConnectionId: "hub-conn-1",
          nodeId: "node-1",
        });

        const harness = yield* makeHarness([hubTarget], [hubProfile], [], {
          directEndpoints: [],
          configEvents: Stream.make({
            version: 1 as const,
            type: "snapshot" as const,
            config: configWithPen,
          }),
          prepareRoute: (target) => {
            if (penRefuseActive && target._tag === "PenConnectionTarget") {
              penTransport.markAuthRefused(NODE_ID);
              return new ConnectionBlockedError({
                reason: "authentication",
                detail: "Work Mac refused this device's Pen key.",
                hop: "server",
                via: "direct",
                httpStatus: 403,
              });
            }
            return undefined;
          },
        });

        const credentials = new Map<string, ConnectionCredential>();

        const httpLayer = layerRemoteHttpClient((async () => {
          enrollCalls += 1;
          const deviceId = `pen-dev-${enrollCalls}`;
          if (enrollCalls === 1) Deferred.doneUnsafe(firstEnrolled, Exit.void);
          if (enrollCalls === 2) {
            penRefuseActive = false;
            Deferred.doneUnsafe(secondEnrolled, Exit.void);
          }
          return new Response(JSON.stringify({ deviceId }), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        }) as typeof fetch);

        const envLayer = Layer.mergeAll(
          harness.layer,
          httpLayer,
          Layer.succeed(PenTransportRegistry, penTransport),
          Layer.succeed(ConnectionCredentialStore, {
            get: (id) => Effect.sync(() => Option.fromUndefinedOr(credentials.get(id))),
            put: (id, cred) =>
              Effect.sync(() => {
                credentials.set(id, cred);
              }),
            remove: (id) =>
              Effect.sync(() => {
                credentials.delete(id);
              }),
          }),
          Layer.succeed(ClientCapabilities.ClientPresentation, { metadata: { surface: "mobile" } }),
        );

        yield* Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry;
          yield* registry.start;
          const watcher = yield* watchPenAutoEnroll.pipe(Effect.forkScoped);

          // Initial enrollment succeeds and installs the Pen route.
          yield* Deferred.await(firstEnrolled);
          const firstEntry = yield* SubscriptionRef.changes(registry.entries).pipe(
            Stream.map((entries) => entries.get(ENVIRONMENT_ID)),
            Stream.filter(
              (entry): entry is ConnectionCatalogEntry =>
                entry !== undefined && penEndpointMatchesEntry(entry, ENDPOINT),
            ),
            Stream.runHead,
          );
          expect(Option.isSome(firstEntry)).toBe(true);
          expect(enrollCalls).toBe(1);

          // Simulate Pen route returning 403 auth refusal -> driver falls back to Direct -> self-heals!
          penRefuseActive = true;
          yield* registry.reconnect(ENVIRONMENT_ID);

          // Self-healing auto-enroll bypasses penEndpointMatchesEntry + succeeded cache and re-enrolls.
          yield* Deferred.await(secondEnrolled);
          const healedEntry = yield* SubscriptionRef.changes(registry.entries).pipe(
            Stream.map((entries) => entries.get(ENVIRONMENT_ID)),
            Stream.filter((entry): entry is ConnectionCatalogEntry => {
              if (entry === undefined) return false;
              const penRoute = connectionRoutes(entry).find(
                (route) => route.target._tag === "PenConnectionTarget",
              );
              const profile = penRoute ? Option.getOrNull(penRoute.profile) : null;
              return profile?._tag === "PenConnectionProfile" && profile.deviceId === "pen-dev-2";
            }),
            Stream.runHead,
          );
          expect(Option.isSome(healedEntry)).toBe(true);
          expect(enrollCalls).toBe(2);
          expect(penTransport.isAuthRefused(NODE_ID)).toBe(false);

          yield* Fiber.interrupt(watcher);
        }).pipe(Effect.provide(envLayer));
      }),
  );

  it.effect(
    "throttles repeated forced re-enroll attempts to once per 60s when the node keeps refusing the phone key",
    () =>
      Effect.gen(function* () {
        let primaryEnrollCalls = 0;
        const firstEnrolled = yield* Deferred.make<void>();
        const forcedReenrolled = yield* Deferred.make<void>();
        const cooldownVerified = yield* Deferred.make<void>();
        const allowPostCooldownSnapshot = yield* Deferred.make<void>();
        const postCooldownReenrolled = yield* Deferred.make<void>();

        const configWithEndpoint = (endpoint: ServerPenClientEndpoint) =>
          ({
            environment: {
              environmentId: ENVIRONMENT_ID,
              label: "Work Mac",
              platform: { os: "darwin", arch: "arm64" },
              capabilities: {},
            },
            penClientEndpoint: endpoint,
          }) as unknown as ServerConfig;

        const probeEndpoint: ServerPenClientEndpoint = {
          ...ENDPOINT,
          relays: ["wss://158-180-76-7.sslip.io"],
        };

        let penRefuseActive = false;
        let forcedReenrollFinished = false;
        let sawProbeAfterCooldownCheck = false;
        const penTransport = makePenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused");
          },
        });
        const hubEnvId = EnvironmentId.make("hub-env-cooldown");
        const hubRouteConnectionId = hubProxyConnectionId(hubEnvId, "node-1");
        const hubTarget = new HubProxyConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "Work Mac",
          connectionId: hubRouteConnectionId,
        });
        const hubProfile = new HubProxyConnectionProfile({
          connectionId: hubRouteConnectionId,
          environmentId: ENVIRONMENT_ID,
          label: "Work Mac",
          hubEnvironmentId: hubEnvId,
          hubConnectionId: "hub-conn-cooldown",
          nodeId: "node-1",
        });

        const harness = yield* makeHarness([hubTarget], [hubProfile], [], {
          directEndpoints: [],
          configEvents: Stream.suspend(() =>
            !forcedReenrollFinished
              ? Stream.make({
                  version: 1 as const,
                  type: "snapshot" as const,
                  config: configWithEndpoint(ENDPOINT),
                })
              : Stream.concat(
                  Stream.make(
                    // Immediate snapshot after forced re-enroll while still refused must be cooled down.
                    {
                      version: 1 as const,
                      type: "snapshot" as const,
                      config: configWithEndpoint(ENDPOINT),
                    },
                    // Distinct probe endpoint proves the previous snapshot finished in FIFO order.
                    {
                      version: 1 as const,
                      type: "snapshot" as const,
                      config: configWithEndpoint(probeEndpoint),
                    },
                  ),
                  Stream.concat(
                    Stream.fromEffect(Deferred.await(allowPostCooldownSnapshot)).pipe(
                      Stream.map(() => ({
                        version: 1 as const,
                        type: "snapshot" as const,
                        config: configWithEndpoint(ENDPOINT),
                      })),
                    ),
                    Stream.never,
                  ),
                ),
          ),
          prepareRoute: (target) => {
            if (penRefuseActive && target._tag === "PenConnectionTarget") {
              penTransport.markAuthRefused(NODE_ID);
              return new ConnectionBlockedError({
                reason: "authentication",
                detail: "Work Mac refused this device's Pen key.",
                hop: "server",
                via: "direct",
                httpStatus: 403,
              });
            }
            return undefined;
          },
        });

        const credentials = new Map<string, ConnectionCredential>();

        const httpLayer = layerRemoteHttpClient((async () => {
          if (forcedReenrollFinished && !sawProbeAfterCooldownCheck) {
            sawProbeAfterCooldownCheck = true;
            Deferred.doneUnsafe(cooldownVerified, Exit.void);
            return new Response("Not Found", { status: 404 });
          }
          primaryEnrollCalls += 1;
          const deviceId = `pen-dev-cd-${primaryEnrollCalls}`;
          if (primaryEnrollCalls === 1) Deferred.doneUnsafe(firstEnrolled, Exit.void);
          if (primaryEnrollCalls === 2) {
            forcedReenrollFinished = true;
            Deferred.doneUnsafe(forcedReenrolled, Exit.void);
          }
          if (primaryEnrollCalls === 3) {
            penRefuseActive = false;
            Deferred.doneUnsafe(postCooldownReenrolled, Exit.void);
          }
          return new Response(JSON.stringify({ deviceId }), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        }) as typeof fetch);

        const envLayer = Layer.mergeAll(
          harness.layer,
          httpLayer,
          Layer.succeed(PenTransportRegistry, penTransport),
          Layer.succeed(ConnectionCredentialStore, {
            get: (id) => Effect.sync(() => Option.fromUndefinedOr(credentials.get(id))),
            put: (id, cred) =>
              Effect.sync(() => {
                credentials.set(id, cred);
              }),
            remove: (id) =>
              Effect.sync(() => {
                credentials.delete(id);
              }),
          }),
          Layer.succeed(ClientCapabilities.ClientPresentation, { metadata: { surface: "mobile" } }),
        );

        yield* Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry;
          yield* registry.start;
          const watcher = yield* watchPenAutoEnroll.pipe(Effect.forkScoped);

          // Initial enrollment succeeds.
          yield* Deferred.await(firstEnrolled);
          const firstEntry = yield* SubscriptionRef.changes(registry.entries).pipe(
            Stream.map((entries) => entries.get(ENVIRONMENT_ID)),
            Stream.filter(
              (entry): entry is ConnectionCatalogEntry =>
                entry !== undefined && penEndpointMatchesEntry(entry, ENDPOINT),
            ),
            Stream.runHead,
          );
          expect(Option.isSome(firstEntry)).toBe(true);
          expect(primaryEnrollCalls).toBe(1);

          // Node refuses Pen auth persistently -> first forced re-enroll fires immediately.
          penRefuseActive = true;
          yield* registry.reconnect(ENVIRONMENT_ID);
          yield* Deferred.await(forcedReenrolled);

          // After forced re-enroll commits, Pen is still refused -> falls back to HubProxy,
          // where the immediate snapshot for ENDPOINT is skipped during the 60s cooldown.
          yield* Deferred.await(cooldownVerified);
          expect(primaryEnrollCalls).toBe(2);

          // After 60s cooldown elapses, the next snapshot triggers a fresh forced re-enroll.
          yield* TestClock.adjust("60 seconds");
          yield* Deferred.succeed(allowPostCooldownSnapshot, undefined);
          yield* Deferred.await(postCooldownReenrolled);
          expect(primaryEnrollCalls).toBe(3);

          yield* Fiber.interrupt(watcher);
        }).pipe(Effect.provide(envLayer));
      }),
  );
});
