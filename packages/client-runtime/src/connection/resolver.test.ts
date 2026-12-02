import { HUB_PROXY_VCS_BRANCH_HEADER } from "@goat/contracts";
import { vi } from "vite-plus/test";
import { HubProxyConnectionTarget } from "./model.ts";
import { HubProxyConnectionProfile } from "./catalog.ts";

vi.mock("@goat/shared/goatConnect", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat/shared/goatConnect")>()),
  isGoatConnectEnabled: () => true,
}));

import {
  EnvironmentId,
  ORCHESTRATION_PROTOCOL_VERSION,
  type DesktopSshEnvironmentTarget,
  type DesktopSshPreparationProgress,
} from "@goat/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";

import * as ConnectionResolver from "./resolver.ts";
import {
  BearerConnectionCredential,
  BearerConnectionProfile,
  SshConnectionProfile,
  type ConnectionProfile,
} from "./catalog.ts";
import * as ConnectionCredentialStore from "./credentialStore.ts";
import {
  EMPTY_CONNECTION_CATALOG_DOCUMENT,
  putConnectionCredentialInCatalog,
} from "../platform/storageDocument.ts";
import {
  BearerConnectionTarget,
  ConnectionBlockedError,
  ConnectionTransientError,
  PrimaryConnectionTarget,
  SshConnectionTarget,
} from "./model.ts";
import {
  PullRequestRoutingPermissions,
  pullRequestRoutingConnectionKey,
  makePullRequestRoutingPermissions,
} from "./pullRequestRoutingPermissions.ts";

import {
  ENDPOINT,
  ENVIRONMENT_ID,
  SSH_TARGET,
  catalogEntry,
  makeDependencies,
} from "./resolver.testkit.ts";

describe("ConnectionResolver", () => {
  it.effect.each(["managed", "refused", "ordinary"] as const)(
    "checks Pen admission before SSH preparation: %s",
    (scenario) =>
      Effect.gen(function* () {
        const events: string[] = [];
        const managed = scenario !== "ordinary";
        const meshId = "a".repeat(26);
        const nodeId = "b".repeat(26);
        const connectionId = managed ? `ssh:pen:${meshId}:${nodeId}` : "ssh:ordinary";
        const target = new SshConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          connectionId,
        });
        const profile = new SshConnectionProfile({
          connectionId,
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          target: SSH_TARGET,
        });
        const layer = yield* makeDependencies({
          admit: (owner) =>
            Effect.gen(function* () {
              events.push(`admit:${owner.meshId}:${owner.nodeId}`);
              if (scenario === "refused")
                return yield* new ConnectionBlockedError({
                  reason: "configuration",
                  detail: "refused",
                });
            }),
          prepareSsh: (input) =>
            Effect.sync(() => {
              events.push("prepare");
              expect(input.installation).toBe(managed ? "existing-only" : undefined);
              expect(input.penNodeId).toBe(managed ? nodeId : undefined);
              return {
                bootstrap: { target: SSH_TARGET, ...ENDPOINT, pairingToken: null },
                bearerToken: "token",
              };
            }),
        });
        const resolver = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layer));
        const result = resolver.prepare(catalogEntry(target, Option.some(profile)));
        if (scenario === "refused") {
          expect(yield* Effect.flip(result)).toMatchObject({ detail: "refused" });
          expect(events).toEqual([`admit:${meshId}:${nodeId}`]);
        } else {
          yield* result;
          expect(events).toEqual(managed ? [`admit:${meshId}:${nodeId}`, "prepare"] : ["prepare"]);
        }
      }),
  );

  it.effect.each(["compatible", "older-runtime", "restarted"] as const)(
    "uses verified SSH discovery for the protocol gate (%s)",
    (scenario) =>
      Effect.gen(function* () {
        let attempts = 0;
        const target = new SshConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          connectionId: "ssh-1",
        });
        const profile = new SshConnectionProfile({
          connectionId: target.connectionId,
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          target: SSH_TARGET,
        });
        const layerBroker = yield* makeDependencies({
          fetch: () => Promise.reject(new Error("Duplicate descriptor request")),
          prepareSsh: () =>
            Effect.sync(() => {
              attempts += 1;
              return {
                bootstrap: {
                  target: SSH_TARGET,
                  httpBaseUrl: ENDPOINT.httpBaseUrl,
                  wsBaseUrl: ENDPOINT.wsBaseUrl,
                  pairingToken: null,
                },
                bearerToken: "ssh-token",
                verifiedEndpoint: {
                  httpBaseUrl: ENDPOINT.httpBaseUrl,
                  descriptor: {
                    environmentId: ENVIRONMENT_ID,
                    label: "SSH",
                    platform: { os: "linux", arch: "arm64" },
                    serverVersion: "0.0.0-test",
                    instanceId: `instance-${attempts}`,
                    ...(scenario === "older-runtime" || (scenario === "restarted" && attempts > 1)
                      ? {}
                      : { orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION }),
                    capabilities: { repositoryIdentity: true },
                  },
                },
              };
            }),
          authorizeBearer: (input) =>
            Effect.succeed({
              environmentId: input.expectedEnvironmentId,
              label: "SSH",
              httpBaseUrl: input.httpBaseUrl,
              socketUrl: `${ENDPOINT.wsBaseUrl}/ws`,
              httpAuthorization: { _tag: "Bearer" as const, token: input.bearerToken },
              ...(input.verifiedSshEndpoint === undefined
                ? {}
                : { verifiedEndpoint: input.verifiedSshEndpoint }),
            }),
        });
        const broker = yield* ConnectionResolver.ConnectionResolver.pipe(
          Effect.provide(layerBroker),
        );
        const entry = catalogEntry(target, Option.some(profile));
        if (scenario === "older-runtime") {
          expect(yield* broker.prepare(entry).pipe(Effect.flip)).toMatchObject({
            reason: "unsupported",
          });
          // The update path still receives discovery, even when normal RPC is unsupported.
          expect((yield* broker.prepareForUpdate(entry)).descriptor.instanceId).toBe("instance-2");
        } else {
          expect((yield* broker.prepare(entry)).socketUrl).toContain("orchestrationProtocol=");
          if (scenario === "restarted") {
            expect(yield* broker.prepare(entry).pipe(Effect.flip)).toMatchObject({
              reason: "unsupported",
            });
          }
        }
      }),
  );

  it.effect("blocks an old host during discovery before opening orchestration RPC", () =>
    Effect.gen(function* () {
      const layerBroker = yield* makeDependencies({ descriptorProtocolVersion: null });
      const broker = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layerBroker));
      const target = new PrimaryConnectionTarget({
        environmentId: ENVIRONMENT_ID,
        label: "Primary",
        httpBaseUrl: "http://127.0.0.1:3777",
        wsBaseUrl: "ws://127.0.0.1:3777",
      });

      const error = yield* Effect.flip(broker.prepare(catalogEntry(target)));

      expect(error).toMatchObject({ reason: "unsupported" });
      expect(error.message).toContain("Update GOAT on Compatible environment");
    }),
  );

  it.effect("prepares a primary environment without remote capabilities", () =>
    Effect.gen(function* () {
      const layerBroker = yield* makeDependencies();
      const broker = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layerBroker));
      const target = new PrimaryConnectionTarget({
        environmentId: ENVIRONMENT_ID,
        label: "Primary",
        httpBaseUrl: "http://127.0.0.1:3777",
        wsBaseUrl: "ws://127.0.0.1:3777",
      });

      expect(yield* broker.prepare(catalogEntry(target))).toEqual({
        environmentId: ENVIRONMENT_ID,
        label: "Primary",
        httpBaseUrl: "http://127.0.0.1:3777",
        socketUrl: `ws://127.0.0.1:3777/ws?clientSurface=web&clientDeviceType=desktop&connectionMethod=direct&orchestrationProtocol=${ORCHESTRATION_PROTOCOL_VERSION}`,
        httpAuthorization: null,
        target,
        // The shell reads the server's build and shell flags here before the socket opens.
        descriptor: {
          environmentId: ENVIRONMENT_ID,
          label: "Compatible environment",
          platform: { os: "linux", arch: "x64" },
          serverVersion: "0.0.0-test",
          orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
          capabilities: { repositoryIdentity: true },
        },
      });
    }),
  );

  it.effect("delegates SSH launch to the platform gateway before remote authorization", () =>
    Effect.gen(function* () {
      const preparedTargets = yield* Ref.make<ReadonlyArray<DesktopSshEnvironmentTarget>>([]);
      const connectionMethods = yield* Ref.make<ReadonlyArray<string>>([]);
      const answered = yield* Ref.make(false);
      const phases: DesktopSshPreparationProgress[] = [];
      const phase: DesktopSshPreparationProgress = {
        operationId: "resolver-flight",
        phase: "uploading",
        hostAnswered: true,
        remainingMs: 800_000,
      };
      const attemptContext = { supervisorId: "resolver-owner", attemptId: 2, routeId: "ssh-1" };
      const target = new SshConnectionTarget({
        environmentId: ENVIRONMENT_ID,
        label: "SSH",
        connectionId: "ssh-1",
      });
      const profile = new SshConnectionProfile({
        connectionId: "ssh-1",
        environmentId: ENVIRONMENT_ID,
        label: "SSH",
        target: SSH_TARGET,
      });
      const layerBroker = yield* makeDependencies({
        prepareSsh: (input) =>
          Ref.update(preparedTargets, (values) => [...values, input.target]).pipe(
            Effect.andThen(Effect.sync(() => expect(input.attemptContext).toEqual(attemptContext))),
            Effect.andThen(input.onHostAnswered ?? Effect.void),
            Effect.andThen(input.onPreparationProgress?.(phase) ?? Effect.void),
            Effect.as({
              bootstrap: {
                target: input.target,
                httpBaseUrl: "http://127.0.0.1:4010",
                wsBaseUrl: "ws://127.0.0.1:4010",
                pairingToken: null,
              },
              bearerToken: "ssh-bearer",
            }),
          ),
        authorizeBearer: (input) =>
          Ref.update(connectionMethods, (methods) => [...methods, input.connectionMethod]).pipe(
            Effect.as({
              environmentId: input.expectedEnvironmentId,
              label: "SSH",
              httpBaseUrl: input.httpBaseUrl,
              socketUrl: "wss://environment.example.test/ws?wsTicket=bearer",
              httpAuthorization: {
                _tag: "Bearer" as const,
                token: input.bearerToken,
              },
            }),
          ),
      });
      const broker = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layerBroker));

      expect(
        (yield* broker.prepare(
          catalogEntry(target, Option.some(profile)),
          Ref.set(answered, true),
          {
            attemptContext,
            onPreparationProgress: (progress) =>
              Effect.sync(() => {
                phases.push(progress);
              }),
          },
        )).socketUrl,
      ).toContain("wsTicket=bearer");
      expect(yield* Ref.get(answered)).toBe(true);
      expect(phases).toEqual([phase]);
      expect(yield* Ref.get(preparedTargets)).toEqual([SSH_TARGET]);
      expect(yield* Ref.get(connectionMethods)).toEqual(["ssh"]);
    }),
  );

  it.effect("offers the saved SSH token on each connect and saves the one it gets back", () =>
    Effect.gen(function* () {
      const offeredTokens = yield* Ref.make<ReadonlyArray<string | undefined>>([]);
      const target = new SshConnectionTarget({
        environmentId: ENVIRONMENT_ID,
        label: "SSH",
        connectionId: "ssh-1",
      });
      const profile = new SshConnectionProfile({
        connectionId: "ssh-1",
        environmentId: ENVIRONMENT_ID,
        label: "SSH",
        target: SSH_TARGET,
      });
      const layerBroker = yield* makeDependencies({
        credentials: [["ssh-1", new BearerConnectionCredential({ token: "revoked-token" })]],
        // The host accepts only the token it paired last; anything else pairs again.
        prepareSsh: (input) =>
          Ref.update(offeredTokens, (tokens) => [...tokens, input.bearerToken]).pipe(
            Effect.as({
              bootstrap: {
                target: input.target,
                httpBaseUrl: "http://127.0.0.1:4010",
                wsBaseUrl: "ws://127.0.0.1:4010",
                pairingToken: null,
              },
              bearerToken: "paired-token",
            }),
          ),
      });
      const broker = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layerBroker));
      const entry = catalogEntry(target, Option.some(profile));

      const first = yield* broker.prepare(entry);
      const second = yield* broker.prepare(entry);

      expect(yield* Ref.get(offeredTokens)).toEqual(["revoked-token", "paired-token"]);
      expect(first.httpAuthorization).toMatchObject({ token: "paired-token" });
      expect(second.httpAuthorization).toMatchObject({ token: "paired-token" });
    }),
  );

  it.effect.each(["add", "remove"] as const)(
    "saves a grant %s even if the SSH token stays the same",
    (change) =>
      Effect.gen(function* () {
        const grant = { key: "fixture-host-runtime", scopes: ["orchestration:read"] };
        const target = new SshConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          connectionId: "ssh-1",
        });
        const profile = new SshConnectionProfile({
          connectionId: target.connectionId,
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          target: SSH_TARGET,
        });
        const layerBroker = yield* makeDependencies({
          credentials: [
            [
              target.connectionId,
              new BearerConnectionCredential({
                token: "paired-token",
                ...(change === "remove" ? { sshPairingGrant: grant } : {}),
              }),
            ],
          ],
          prepareSsh: () =>
            Effect.succeed({
              bootstrap: {
                target: SSH_TARGET,
                httpBaseUrl: ENDPOINT.httpBaseUrl,
                wsBaseUrl: ENDPOINT.wsBaseUrl,
                pairingToken: null,
              },
              bearerToken: "paired-token",
              ...(change === "add" ? { sshPairingGrant: grant } : {}),
            }),
        });
        const broker = yield* ConnectionResolver.ConnectionResolver.pipe(
          Effect.provide(layerBroker),
        );
        yield* broker.prepare(catalogEntry(target, Option.some(profile)));
        const credentials = yield* ConnectionCredentialStore.ConnectionCredentialStore.pipe(
          Effect.provide(layerBroker),
        );
        const saved = Option.getOrThrow(yield* credentials.get(target.connectionId));
        expect(saved._tag).toBe("BearerConnectionCredential");
        if (saved._tag === "BearerConnectionCredential") {
          expect(saved.sshPairingGrant).toEqual(change === "add" ? grant : undefined);
        }
      }),
  );

  it.effect("does not overwrite a newer pairing when an older reconnect removes metadata", () =>
    Effect.gen(function* () {
      const target = new SshConnectionTarget({
        environmentId: ENVIRONMENT_ID,
        label: "SSH",
        connectionId: "ssh:fixture",
      });
      const profile = new SshConnectionProfile({
        connectionId: target.connectionId,
        environmentId: ENVIRONMENT_ID,
        label: "SSH",
        target: SSH_TARGET,
      });
      const grant = { key: "fixture-host-runtime", scopes: ["orchestration:read"] };
      const newer = new BearerConnectionCredential({
        token: "new-fixture-token",
        sshPairingGrant: grant,
      });
      let document: typeof EMPTY_CONNECTION_CATALOG_DOCUMENT = {
        ...EMPTY_CONNECTION_CATALOG_DOCUMENT,
        targets: [target],
        credentials: [
          {
            connectionId: target.connectionId,
            credential: new BearerConnectionCredential({
              token: "old-fixture-token",
              sshPairingGrant: grant,
            }),
          },
        ],
      };
      const layerBroker = yield* makeDependencies({
        credentialStore: {
          get: () => Effect.sync(() => Option.some(document.credentials[0]!.credential)),
          put: (connectionId, credential, expectedToken) =>
            Effect.sync(() => {
              const next = putConnectionCredentialInCatalog(
                document,
                connectionId,
                credential,
                expectedToken,
              );
              document = { ...next, targets: [target], credentials: [...next.credentials] };
            }),
          remove: () => Effect.die("unused"),
        },
        prepareSsh: () =>
          Effect.sync(() => {
            document = {
              ...document,
              credentials: [{ connectionId: target.connectionId, credential: newer }],
            };
            return {
              bootstrap: {
                target: SSH_TARGET,
                httpBaseUrl: ENDPOINT.httpBaseUrl,
                wsBaseUrl: ENDPOINT.wsBaseUrl,
                pairingToken: null,
              },
              bearerToken: "old-fixture-token",
            };
          }),
      });
      const broker = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layerBroker));
      yield* broker.prepare(catalogEntry(target, Option.some(profile)));
      expect(document.credentials[0]!.credential).toEqual(newer);
    }),
  );

  it.effect.each(["unchanged", "changed", "revocation-failed"] as const)(
    "handles %s SSH routing consent before saving or authorizing",
    (scenario) =>
      Effect.gen(function* () {
        const calls: string[] = [];
        const target = new SshConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          connectionId: "ssh-1",
        });
        const profile = new SshConnectionProfile({
          connectionId: target.connectionId,
          environmentId: ENVIRONMENT_ID,
          label: "SSH",
          target: SSH_TARGET,
        });
        const entry = catalogEntry(target, Option.some(profile));
        const preparedTarget =
          scenario === "unchanged"
            ? SSH_TARGET
            : { ...SSH_TARGET, hostname: "replacement.example.test" };
        const failure = new ConnectionTransientError({
          reason: "remote-unavailable",
          detail: "Could not persist routing consent.",
        });
        const permissions = yield* makePullRequestRoutingPermissions({
          read: Effect.succeed([
            {
              environmentId: ENVIRONMENT_ID,
              connectionKey: pullRequestRoutingConnectionKey(entry)!,
              permission: "read-write",
            },
          ]),
          write: () =>
            Effect.sync(() => {
              calls.push("revoke");
            }).pipe(
              Effect.andThen(scenario === "revocation-failed" ? Effect.fail(failure) : Effect.void),
            ),
        });
        let savedProfile: ConnectionProfile = profile;
        const layerBroker = yield* makeDependencies({
          profileStore: {
            get: () => Effect.sync(() => Option.some(savedProfile)),
            put: (value) =>
              Effect.sync(() => {
                calls.push("profile");
                savedProfile = value;
              }),
            remove: () => Effect.die("unused"),
          },
          prepareSsh: () =>
            Effect.succeed({
              bootstrap: {
                target: preparedTarget,
                httpBaseUrl: "http://127.0.0.1:4010",
                wsBaseUrl: "ws://127.0.0.1:4010",
                pairingToken: null,
              },
              bearerToken: "ssh-bearer",
            }),
          authorizeBearer: (input) =>
            Effect.sync(() => {
              calls.push("authorize");
              return {
                environmentId: input.expectedEnvironmentId,
                label: "SSH",
                httpBaseUrl: input.httpBaseUrl,
                socketUrl: "ws://127.0.0.1:4010/ws?wsTicket=ssh",
                httpAuthorization: { _tag: "Bearer" as const, token: input.bearerToken },
              };
            }),
        });
        const broker = yield* ConnectionResolver.ConnectionResolver.pipe(
          Effect.provide(layerBroker),
        );
        const prepare = broker
          .prepare(entry)
          .pipe(Effect.provideService(PullRequestRoutingPermissions, permissions));
        if (scenario === "revocation-failed") {
          expect(yield* Effect.flip(prepare)).toBe(failure);
          expect(savedProfile).toBe(profile);
          expect(calls).toEqual(["revoke"]);
        } else {
          expect((yield* prepare).socketUrl).toContain("wsTicket=ssh");
          expect(savedProfile).toMatchObject({ target: preparedTarget });
          expect(calls).toEqual(
            scenario === "unchanged"
              ? ["profile", "authorize"]
              : ["revoke", "profile", "authorize"],
          );
        }
        expect(yield* permissions.get(entry)).toBe(scenario === "changed" ? "off" : "read-write");
      }),
  );
});

describe("hub proxy preparation", () => {
  const target = new HubProxyConnectionTarget({
    environmentId: ENVIRONMENT_ID,
    label: "Node",
    connectionId: "hub:hub:node",
  });
  const profile = new HubProxyConnectionProfile({
    connectionId: target.connectionId,
    environmentId: ENVIRONMENT_ID,
    label: "Node",
    hubEnvironmentId: EnvironmentId.make("hub"),
    hubConnectionId: "primary",
    nodeId: "node/path",
  });
  const descriptor = {
    environmentId: ENVIRONMENT_ID,
    label: "Node",
    platform: { os: "linux", arch: "x64" },
    serverVersion: "0.0.0-test",
    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
    capabilities: {},
  };

  it.effect.each([false, true])(
    "keeps node and relay branch support separate (%s)",
    (relaySupported) =>
      Effect.gen(function* () {
        const layer = yield* makeDependencies({
          hubAuth: {
            resolve: () =>
              Effect.succeed({ httpBaseUrl: "https://hub.test/", authorization: null }),
          },
          fetch: ((url) =>
            Promise.resolve(
              String(url).includes("websocket-ticket")
                ? Response.json({ ticket: "hub-ticket", expiresAt: "2026-10-20T00:00:00.000Z" })
                : Response.json(
                    { ...descriptor, capabilities: { vcsBranchStatus: true } },
                    { headers: relaySupported ? { [HUB_PROXY_VCS_BRANCH_HEADER]: "1" } : {} },
                  ),
            )) satisfies typeof fetch,
        });
        const resolver = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layer));
        const prepared = yield* resolver.prepare(catalogEntry(target, Option.some(profile)));
        expect(prepared.hubVcsBranchSupported).toBe(relaySupported);
      }),
  );

  it.effect.each([null, { _tag: "Bearer" as const, token: "hub-token" }])(
    "authenticates the descriptor and ticket exactly once, reuses the descriptor and preserves the node prefix (%j)",
    (authorization) =>
      Effect.gen(function* () {
        const requests: { url: string; init: RequestInit }[] = [];
        const layer = yield* makeDependencies({
          hubAuth: {
            resolve: () => Effect.succeed({ httpBaseUrl: "https://hub.test/", authorization }),
          },
          fetch: ((url, init) => {
            requests.push({ url: String(url), init: init ?? {} });
            return Promise.resolve(
              String(url).includes("websocket-ticket")
                ? Response.json({ ticket: "hub-ticket", expiresAt: "2026-10-20T00:00:00.000Z" })
                : Response.json(descriptor),
            );
          }) satisfies typeof fetch,
        });
        const resolver = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layer));
        const prepared = yield* resolver.prepare(catalogEntry(target, Option.some(profile)));
        expect(prepared.httpBaseUrl).toBe("https://hub.test/hub/nodes/node%2Fpath/");
        expect(prepared.httpAuthorization).toEqual(authorization);
        expect(prepared.descriptor).toMatchObject(descriptor);
        expect(requests.map((request) => request.url)).toEqual([
          "https://hub.test/hub/nodes/node%2Fpath/.well-known/goat/environment",
          "https://hub.test/hub/nodes/node%2Fpath/api/auth/websocket-ticket",
        ]);
        for (const request of requests) {
          expect(new Headers(request.init.headers).get("authorization")).toBe(
            authorization === null ? null : "Bearer hub-token",
          );
          if (authorization === null) expect(request.init.credentials).toBe("include");
        }
        const socket = new URL(prepared.socketUrl);
        expect(socket.pathname).toBe("/hub/nodes/node%2Fpath/ws");
        expect(socket.searchParams.get("wsTicket")).toBe("hub-ticket");
        expect(socket.searchParams.get("connectionMethod")).toBe("direct");
        expect(socket.searchParams.get("clientSurface")).toBe("web");
        expect(socket.searchParams.get("orchestrationProtocol")).toBe(
          String(ORCHESTRATION_PROTOCOL_VERSION),
        );
      }),
  );

  it.effect(
    "fetches the descriptor and websocket ticket concurrently and attaches descriptor",
    () =>
      Effect.gen(function* () {
        let releaseDescriptor!: () => void;
        let releaseTicket!: () => void;
        const descriptorGate = new Promise<void>((resolve) => {
          releaseDescriptor = resolve;
        });
        const ticketGate = new Promise<void>((resolve) => {
          releaseTicket = resolve;
        });
        let inFlight = 0;
        const layer = yield* makeDependencies({
          hubAuth: {
            resolve: () =>
              Effect.succeed({ httpBaseUrl: "https://hub.test/", authorization: null }),
          },
          fetch: (async (url) => {
            inFlight += 1;
            if (inFlight === 2) {
              releaseDescriptor();
              releaseTicket();
            }
            if (String(url).includes("websocket-ticket")) {
              await ticketGate;
              return Response.json({ ticket: "hub-ticket", expiresAt: "2026-10-20T00:00:00.000Z" });
            }
            await descriptorGate;
            return Response.json(descriptor);
          }) satisfies typeof fetch,
        });
        const resolver = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layer));
        const { prepared } = yield* resolver.prepareForUpdate(
          catalogEntry(target, Option.some(profile)),
        );
        expect(inFlight).toBe(2);
        expect(prepared.descriptor).toMatchObject(descriptor);
      }),
  );

  it.effect("forwards an authorized descriptor on bearer connections without refetching it", () =>
    Effect.gen(function* () {
      const bearerTarget = new BearerConnectionTarget({
        environmentId: ENVIRONMENT_ID,
        label: "Bearer",
        connectionId: "bearer-1",
      });
      const bearerProfile = new BearerConnectionProfile({
        connectionId: bearerTarget.connectionId,
        environmentId: ENVIRONMENT_ID,
        label: "Bearer",
        httpBaseUrl: ENDPOINT.httpBaseUrl,
        wsBaseUrl: ENDPOINT.wsBaseUrl,
      });
      const bearerDescriptor = {
        ...descriptor,
        platform: { os: "linux" as const, arch: "x64" as const },
        capabilities: { repositoryIdentity: true, shellThreadFamilies: true },
      };
      const layer = yield* makeDependencies({
        credentials: [
          [bearerTarget.connectionId, new BearerConnectionCredential({ token: "tok" })],
        ],
        fetch: () => Promise.reject(new Error("Unexpected descriptor refetch")),
        authorizeBearer: (input) =>
          Effect.succeed({
            environmentId: input.expectedEnvironmentId,
            label: "Bearer",
            httpBaseUrl: input.httpBaseUrl,
            socketUrl: `${ENDPOINT.wsBaseUrl}/ws?wsTicket=bearer`,
            httpAuthorization: { _tag: "Bearer" as const, token: input.bearerToken },
            descriptor: bearerDescriptor,
          }),
      });
      const resolver = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layer));
      const prepared = yield* resolver.prepare(
        catalogEntry(bearerTarget, Option.some(bearerProfile)),
      );
      expect(prepared.descriptor).toEqual(bearerDescriptor);
    }),
  );

  it.effect("refuses an identity mismatch before opening a socket", () =>
    Effect.gen(function* () {
      const layer = yield* makeDependencies({
        hubAuth: {
          resolve: () => Effect.succeed({ httpBaseUrl: "https://hub.test", authorization: null }),
        },
        fetch: ((url) =>
          Promise.resolve(
            String(url).includes("websocket-ticket")
              ? Response.json({ ticket: "hub-ticket", expiresAt: "2026-10-20T00:00:00.000Z" })
              : Response.json({ ...descriptor, environmentId: "wrong-node" }),
          )) satisfies typeof fetch,
      });
      const resolver = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layer));
      expect(
        yield* Effect.flip(resolver.prepare(catalogEntry(target, Option.some(profile)))),
      ).toMatchObject({ _tag: "ConnectionBlockedError", reason: "configuration" });
    }),
  );

  it.effect.each([401, 403, 503])("classifies hub status %i", (status) =>
    Effect.gen(function* () {
      const layer = yield* makeDependencies({
        hubAuth: {
          resolve: () => Effect.succeed({ httpBaseUrl: "https://hub.test", authorization: null }),
        },
        fetch: (() =>
          Promise.resolve(
            Response.json({ message: "Unavailable" }, { status }),
          )) satisfies typeof fetch,
      });
      const resolver = yield* ConnectionResolver.ConnectionResolver.pipe(Effect.provide(layer));
      expect(
        yield* Effect.flip(resolver.prepare(catalogEntry(target, Option.some(profile)))),
      ).toMatchObject({
        _tag: status === 503 ? "ConnectionTransientError" : "ConnectionBlockedError",
      });
    }),
  );
});
