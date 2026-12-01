// @effect-diagnostics nodeBuiltinImport:off -- tests generate Pen keys and talk over loopback sockets.
import * as NodeCrypto from "node:crypto";
import type * as NodeHttp from "node:http";
import * as NodePath from "node:path";

import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer";
import { expect, it } from "@effect/vitest";
import {
  AuthStandardClientScopes,
  EnvironmentId,
  HUB_PROXY_NODE_SCOPE_CEILING,
} from "@goat/contracts";
import { base32 } from "@goat/pen-protocol/identity";
import { encodeKey32 } from "@goat/pen-protocol/service";
import type { PenMembershipView } from "@goat/ssh/penMembershipWatch";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { FetchHttpClient, HttpClient, HttpClientRequest, HttpRouter } from "effect/http";

import { penClientConnection } from "../auth/connectionContext.testkit.ts";
import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as SessionStore from "../auth/SessionStore.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { createGuardedHttpServer } from "../httpResponseErrorGuard.ts";
import * as PenEnablement from "../pen/PenEnablement.ts";
import {
  dial,
  hello,
  http as rawHttp,
  PIN,
  response as rawResponse,
} from "../pen/penDaemon.testkit.ts";
import { layerPenPhoneRoutes, layerPenRouteGate } from "../pen/PenHttp.ts";
import { PenMembershipWatch } from "../pen/PenMembershipWatch.ts";
import type { PlatformProbe } from "../pen/penPlatformGate.ts";
import * as PenPhoneRuntime from "../pen/PenPhoneRuntime.ts";
import { PenRegistrar } from "../pen/PenRegistrar.ts";
import { MainHttpServer } from "../pen/PenRuntime.ts";
import * as PenSessions from "../pen/PenSessions.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as HubProxyHttp from "./http.ts";
import { HubProxyNodes } from "./HubProxyNodes.ts";
import * as HubProxySessions from "./HubProxySessions.ts";
import { PEN_ENROLLMENTS_SECRET_NAME } from "./penEnrollmentTracker.ts";
import {
  authLayer,
  makeNodes,
  makeSecrets,
  makeSessions,
  makeSsh,
  NODE_TOKEN,
  phoneScopes,
  readScopes,
  serve,
  sshNode,
  startHub,
} from "./testFixtures.ts";

const encodeEnrollmentFixture = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));

const SELF_ID = base32(
  NodeCrypto.createHash("sha256").update("linked-node-self").digest().subarray(0, 16),
);
const SERVER_NOISE_PUB = encodeKey32(
  NodeCrypto.createHash("sha256").update("linked-node-noise").digest(),
);
const TEST_EXE = "/fake/bin/pen";
const TEST_STATE_DIR = "/fake/pen-home";

const safeProbe: PlatformProbe = {
  platform: "darwin",
  uid: 501,
  realpath: async (path) => path,
  inspect: async (path) => {
    if (path === TEST_EXE) return { uid: 0, mode: 0o100755, kind: "file" };
    if (path === TEST_STATE_DIR) return { uid: 501, mode: 0o040700, kind: "directory" };
    if (path === NodePath.join(TEST_STATE_DIR, "control.sock"))
      return { uid: 501, mode: 0o140600, kind: "socket" };
    return { uid: 0, mode: 0o040755, kind: "directory" };
  },
};

const daemonMac = (key: Uint8Array, nd: Buffer, ng: Buffer, json: string) =>
  NodeCrypto.createHmac("sha256", key)
    .update("pen-svc/1 pen", "ascii")
    .update(nd)
    .update(ng)
    .update(json, "latin1")
    .digest()
    .toString("base64url");

const startLinkedPenNode = Effect.fnUntraced(function* (prefix: string) {
  const mainDeferred = yield* Deferred.make<NodeHttp.Server>();
  let nodePort = 0;
  const stateChanges = yield* Queue.unbounded<void>();
  const clientsChanges = yield* Queue.unbounded<void>();
  const published = yield* PubSub.sliding<PenMembershipView>({ capacity: 1, replay: 1 });
  const ready: PenMembershipView = {
    kind: "ready",
    selfName: "node-1",
    snapshot: {
      gen: 1,
      mesh: PIN.meshId,
      self: SELF_ID,
      members: [{ nodeId: SELF_ID, noisePub: SERVER_NOISE_PUB, name: "node-1", online: true }],
      revoked: [],
      relays: [{ url: "https://relay.example.com/", uplink: "up" }],
    },
  };
  yield* PubSub.publish(published, ready);

  let penPort = 0;
  let penKey: Uint8Array = new Uint8Array(32);
  const nodeConfig = ServerConfig.layerTest(process.cwd(), { prefix });
  const nodeServices = Layer.mergeAll(
    PenSessions.layer,
    Layer.succeed(MainHttpServer, { server: mainDeferred }),
    Layer.succeed(PenMembershipWatch, {
      current: Effect.succeed(ready),
      changes: Stream.fromPubSub(published),
      marks: Effect.succeed({ closed: 0, left: 0 }),
    }),
    Layer.succeed(PenRegistrar, {
      register: (input) =>
        Effect.gen(function* () {
          penPort = input.port;
          penKey = input.key;
          return {
            id: `${prefix}reg`,
            lost: yield* Deferred.make<void>(),
            setClients: () => Effect.void,
            setInvite: () => Effect.void,
            cancelInvite: () => Effect.void,
          };
        }),
    }),
  ).pipe(
    Layer.provideMerge(EnvironmentAuth.layer),
    Layer.provideMerge(PenEnablement.layer),
    Layer.provideMerge(SessionStore.layer),
    Layer.provideMerge(ServerSecretStore.layer),
    Layer.provideMerge(SqlitePersistence.layerMemory),
    Layer.provideMerge(
      Layer.succeed(ServerEnvironment.ServerEnvironmentIdentity, {
        getEnvironmentId: Effect.succeed(EnvironmentId.make(`${prefix}env`)),
      }),
    ),
    Layer.provideMerge(nodeConfig),
  );
  const nodePhoneLayer = Layer.effect(
    PenPhoneRuntime.PenPhoneRuntime,
    PenPhoneRuntime.make({
      penExecutable: Effect.succeed(TEST_EXE),
      stateDir: TEST_STATE_DIR,
      probe: safeProbe,
      onStateChanged: Queue.offer(stateChanges, undefined).pipe(Effect.asVoid),
      onClientsChanged: Queue.offer(clientsChanges, undefined).pipe(Effect.asVoid),
    }),
  );
  const nodeBuilt = yield* Layer.build(
    HttpRouter.serve(Layer.mergeAll(layerPenRouteGate, layerPenPhoneRoutes), {
      disableListenLog: true,
      disableLogger: true,
    }).pipe(
      Layer.provideMerge(nodePhoneLayer.pipe(Layer.provideMerge(nodeServices))),
      Layer.provideMerge(
        NodeHttpServer.layer(
          () => {
            const server = createGuardedHttpServer();
            server.once("listening", () => {
              const addr = server.address();
              nodePort = typeof addr === "object" && addr !== null ? addr.port : 0;
              Deferred.doneUnsafe(mainDeferred, Effect.succeed(server));
            });
            return server;
          },
          { port: 0, host: "127.0.0.1" },
        ),
      ),
    ),
  );
  yield* Deferred.await(mainDeferred);
  yield* Queue.take(stateChanges);

  const nodeAuth = nodeBuilt.mapUnsafe.get(
    EnvironmentAuth.EnvironmentAuth.key,
  ) as EnvironmentAuth.EnvironmentAuth["Service"];
  const nodeSessionStore = nodeBuilt.mapUnsafe.get(
    SessionStore.SessionStore.key,
  ) as SessionStore.SessionStore["Service"];
  const nodePhone = nodeBuilt.mapUnsafe.get(
    PenPhoneRuntime.PenPhoneRuntime.key,
  ) as PenPhoneRuntime.PenPhoneRuntime["Service"];

  const requestPenSession = (deviceId: string, noisePub: string) =>
    Effect.gen(function* () {
      const conn = yield* dial(penPort);
      const { nd, line } = hello();
      conn.socket.write(line);
      const [ngText] = (yield* conn.line()).split(" ");
      const ng = Buffer.from(ngText ?? "", "base64url");
      const proofJson = JSON.stringify({
        v: 1,
        mesh: PIN.meshId,
        self: SELF_ID,
        client: { id: deviceId, noisePub },
        stream: "goat",
      });
      conn.socket.write(
        proofJson +
          " " +
          daemonMac(penKey, nd, ng, proofJson) +
          "\n" +
          rawHttp("POST", "/api/pen/client/session"),
      );
      return yield* rawResponse(conn);
    });

  return {
    nodeBaseUrl: `http://127.0.0.1:${nodePort}`,
    nodeAuth,
    nodeSessionStore,
    nodePhone,
    clientsChanges,
    requestPenSession,
  };
});

it.effect(
  "forwards POST api/pen/clients/enroll for person hub:proxy + orchestration:read sessions, refuses outside_client, and caps body at 4 KiB",
  () =>
    Effect.gen(function* () {
      const hub = yield* startHub();
      const allowed = yield* hub.auth.issueSession({ scopes: phoneScopes });
      const noRead = yield* hub.auth.issueSession({ scopes: ["hub:proxy"] });
      const noProxy = yield* hub.auth.issueSession({ scopes: ["orchestration:read"] });
      const outside = yield* hub.sessionStore.issue({
        subject: "agent-token",
        method: "bearer-access-token",
        scopes: [...phoneScopes],
        principalKind: "outside_client",
      });
      const url = `${hub.baseUrl}hub/nodes/node-1/api/pen/clients/enroll`;

      const postJson = (body: string, token?: string) =>
        Effect.gen(function* () {
          const client = yield* HttpClient.HttpClient;
          const res = yield* client.execute(
            HttpClientRequest.post(url).pipe(
              HttpClientRequest.setHeaders({
                ...(token ? { authorization: `Bearer ${token}` } : {}),
                "content-type": "application/json",
              }),
              HttpClientRequest.bodyText(body, "application/json"),
            ),
          );
          return { status: res.status, headers: res.headers, text: yield* res.text };
        }).pipe(Effect.provide(FetchHttpClient.layer));

      const body = JSON.stringify({
        noisePub: "ddddddddddddddddddddddddddddddddddddddddddd",
        label: "iPhone",
      });
      expect((yield* postJson(body)).status).toBe(401);
      expect((yield* postJson(body, noProxy.token)).status).toBe(403);
      expect((yield* postJson(body, noRead.token)).status).toBe(403);
      expect((yield* postJson(body, outside.token)).status).toBe(403);

      const ok = yield* postJson(body, allowed.token);
      expect(ok.status).toBe(200);
      expect(ok.headers["cache-control"]).toBe("no-store");
      expect(ok.headers["set-cookie"]).toBeUndefined();
      expect(ok.headers["location"]).toBeUndefined();
      expect(JSON.parse(ok.text)).toEqual({
        deviceId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
        nodeId: "bbbbbbbbbbbbbbbbbbbbbbbbbb",
        serverNoisePub: "ccccccccccccccccccccccccccccccccccccccccccc",
        relays: ["wss://relay.example.com"],
        echoed: {
          noisePub: "ddddddddddddddddddddddddddddddddddddddddddd",
          label: "iPhone",
        },
      });
      expect(hub.node.requests.at(-1)).toEqual({
        url: "/api/pen/clients/enroll",
        authorization: `Bearer ${NODE_TOKEN}`,
      });

      const oversized = JSON.stringify({ noisePub: "a".repeat(4_100) });
      expect((yield* postJson(oversized, allowed.token)).status).toBe(413);
    }).pipe(Effect.scoped, Effect.provide(authLayer)),
);

it.effect(
  "enrolling through HubProxy for a read-only linked enrollment grants ONLY orchestration:read and proxied_person on the node",
  () =>
    Effect.gen(function* () {
      const { nodeBaseUrl, nodeAuth, nodeSessionStore, requestPenSession } =
        yield* startLinkedPenNode("goat-linked-node-");

      // Node gave the Hub a broad linked token, but the hub's enrollment only lists readScopes
      // (and we also test a read-only hub client calling through a broader enrollment).
      const nodeLinkedToken = yield* nodeAuth.issueSession({
        scopes: [...AuthStandardClientScopes],
      });

      const nodes = yield* makeNodes({
        ...sshNode,
        routes: [{ kind: "linked", baseUrl: nodeBaseUrl }],
      });
      const secrets = makeSecrets();
      yield* secrets.service.set(
        HubProxySessions.enrollmentSecretName("node-1"),
        new TextEncoder().encode(
          yield* encodeEnrollmentFixture({
            version: 1,
            nodeId: "node-1",
            baseUrl: nodeBaseUrl,
            token: nodeLinkedToken.token,
            scopes: readScopes,
            expiresAt: null,
          }),
        ),
      );
      const sessions = yield* makeSessions(
        nodes.service,
        makeSsh(`${nodeBaseUrl}/`).service,
        secrets.service,
      );
      yield* nodes.subscribed;

      const hubAuth = yield* EnvironmentAuth.EnvironmentAuth;
      yield* hubAuth.setCloudLinkTrust("test-account");
      const hubBaseUrl = yield* serve(HubProxyHttp.layer).pipe(
        Effect.provideService(HubProxyNodes, nodes.service),
        Effect.provideService(HubProxySessions.HubProxySessions, sessions),
        Effect.provide(FetchHttpClient.layer),
      );

      // Even a full-scope Hub person session is limited by the read-only linked enrollment!
      const hubFullPerson = yield* hubAuth.issueSession({
        scopes: ["hub:proxy", ...AuthStandardClientScopes],
      });
      const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
      const enrollRes = yield* Effect.gen(function* () {
        const client = yield* HttpClient.HttpClient;
        const res = yield* client.execute(
          HttpClientRequest.post(`${hubBaseUrl}hub/nodes/node-1/api/pen/clients/enroll`).pipe(
            HttpClientRequest.setHeaders({
              authorization: `Bearer ${hubFullPerson.token}`,
              "content-type": "application/json",
            }),
            HttpClientRequest.bodyText(
              JSON.stringify({ noisePub: phoneNoisePub, label: "Hub-enrolled Phone" }),
              "application/json",
            ),
          ),
        );
        return { status: res.status, text: yield* res.text };
      }).pipe(Effect.provide(FetchHttpClient.layer));

      expect(enrollRes.status).toBe(200);
      const enrolled = JSON.parse(enrollRes.text) as { deviceId: string };

      // Connect directly to the node's Pen listener as that phone and mint a session.
      const sessionRes = yield* requestPenSession(enrolled.deviceId, phoneNoisePub);
      expect(sessionRes.status).toBe(200);
      const issued = JSON.parse(sessionRes.body) as { token: string; scopes: Array<string> };
      expect(issued.scopes).toEqual(["orchestration:read"]);
      const verified = yield* nodeSessionStore.verify(
        issued.token,
        penClientConnection({
          meshId: PIN.meshId,
          self: SELF_ID,
          clientId: enrolled.deviceId,
          noisePub: phoneNoisePub,
        }).context,
      );
      expect(verified.principalKind).toBe("proxied_person");
    }).pipe(Effect.scoped, Effect.provide(authLayer)),
);

it.effect("GET /snapshot returns 404 when cached shell body is not a valid shell object", () =>
  Effect.gen(function* () {
    const hub = yield* startHub();
    const session = yield* hub.auth.issueSession({ scopes: phoneScopes });
    const opened = yield* hub.sessions.open("node-1", phoneScopes);
    const snapshotUrl = `${hub.baseUrl}hub/nodes/node-1/snapshot`;
    const getSnapshot = Effect.gen(function* () {
      const client = yield* HttpClient.HttpClient;
      const res = yield* client.execute(
        HttpClientRequest.get(snapshotUrl).pipe(
          HttpClientRequest.setHeaders({ authorization: `Bearer ${session.token}` }),
        ),
      );
      return { status: res.status, text: yield* res.text };
    }).pipe(Effect.provide(FetchHttpClient.layer));

    for (const badBody of ["123", "[]", "null", "{}"]) {
      yield* hub.sessions.recordSnapshot("node-1", badBody, opened.generation);
      expect((yield* getSnapshot).status).toBe(404);
    }

    yield* hub.sessions.recordSnapshot(
      "node-1",
      JSON.stringify({ snapshotSequence: 7, projects: [], threads: [] }),
      opened.generation,
    );
    const ok = yield* getSnapshot;
    expect(ok.status).toBe(200);
    expect(JSON.parse(ok.text)).toMatchObject({
      nodeId: "node-1",
      shell: { snapshotSequence: 7 },
    });
  }).pipe(Effect.scoped, Effect.provide(authLayer)),
);

it.effect(
  "revoking a Hub session automatically revokes hub-enrolled phone clients on the node while forbidding hubs from deleting directly enrolled devices",
  () =>
    Effect.gen(function* () {
      const {
        nodeBaseUrl,
        nodeAuth,
        nodeSessionStore,
        nodePhone,
        clientsChanges,
        requestPenSession,
      } = yield* startLinkedPenNode("goat-revoke-node-");

      // Directly enroll a person phone on the node (NOT enrolled by the hub).
      const directAdmin = yield* nodeAuth.issueSession({
        scopes: [...AuthStandardClientScopes],
      });
      const directPhoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
      const directEnrollRes = yield* Effect.gen(function* () {
        const client = yield* HttpClient.HttpClient;
        const res = yield* client.execute(
          HttpClientRequest.post(`${nodeBaseUrl}/api/pen/clients/enroll`).pipe(
            HttpClientRequest.setHeaders({
              authorization: `Bearer ${directAdmin.token}`,
              "content-type": "application/json",
            }),
            HttpClientRequest.bodyText(
              JSON.stringify({ noisePub: directPhoneNoisePub, label: "Direct Person Phone" }),
              "application/json",
            ),
          ),
        );
        return { status: res.status, text: yield* res.text };
      }).pipe(Effect.provide(FetchHttpClient.layer));
      expect(directEnrollRes.status).toBe(200);
      yield* Queue.take(clientsChanges);
      const directPhone = JSON.parse(directEnrollRes.text) as { deviceId: string };

      // Node issues the Hub a realistic linked token (HUB_PROXY_NODE_SCOPE_CEILING, no settings:write).
      const nodeLinkedToken = yield* nodeAuth.issueSession({
        scopes: [...HUB_PROXY_NODE_SCOPE_CEILING],
      });
      // Also test a hub-proxy subject session attempting to delete the direct device.
      const nodeHubProxySession = yield* nodeSessionStore.issue({
        subject: "hub-proxy",
        method: "bearer-access-token",
        scopes: [...HUB_PROXY_NODE_SCOPE_CEILING],
      });

      const nodes = yield* makeNodes({
        ...sshNode,
        routes: [{ kind: "linked", baseUrl: nodeBaseUrl }],
      });
      const secrets = makeSecrets();
      yield* secrets.service.set(
        HubProxySessions.enrollmentSecretName("node-1"),
        new TextEncoder().encode(
          yield* encodeEnrollmentFixture({
            version: 1,
            nodeId: "node-1",
            baseUrl: nodeBaseUrl,
            token: nodeLinkedToken.token,
            scopes: HUB_PROXY_NODE_SCOPE_CEILING,
            expiresAt: null,
          }),
        ),
      );
      const sessions = yield* makeSessions(
        nodes.service,
        makeSsh(`${nodeBaseUrl}/`).service,
        secrets.service,
      );
      yield* nodes.subscribed;

      const hubAuth = yield* EnvironmentAuth.EnvironmentAuth;
      const hubSessionStore = yield* SessionStore.SessionStore;
      yield* hubAuth.setCloudLinkTrust("test-account");
      const hubBaseUrl = yield* serve(HubProxyHttp.layer).pipe(
        Effect.provideService(HubProxyNodes, nodes.service),
        Effect.provideService(HubProxySessions.HubProxySessions, sessions),
        Effect.provide(FetchHttpClient.layer),
      );

      // A hub session (linked or hub-proxy) CANNOT delete a directly enrolled person device.
      for (const hubToken of [nodeLinkedToken.token, nodeHubProxySession.token]) {
        const forbiddenDelete = yield* Effect.gen(function* () {
          const client = yield* HttpClient.HttpClient;
          const res = yield* client.execute(
            HttpClientRequest.delete(`${nodeBaseUrl}/api/pen/clients/${directPhone.deviceId}`).pipe(
              HttpClientRequest.setHeaders({ authorization: `Bearer ${hubToken}` }),
            ),
          );
          return res.status;
        }).pipe(Effect.provide(FetchHttpClient.layer));
        expect(forbiddenDelete).toBe(403);
      }

      // Phone enrolls through HubProxy under hubSession.
      const hubSession = yield* hubAuth.issueSession({
        scopes: ["hub:proxy", ...AuthStandardClientScopes],
      });
      const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
      const enrollRes = yield* Effect.gen(function* () {
        const client = yield* HttpClient.HttpClient;
        const res = yield* client.execute(
          HttpClientRequest.post(`${hubBaseUrl}hub/nodes/node-1/api/pen/clients/enroll`).pipe(
            HttpClientRequest.setHeaders({
              authorization: `Bearer ${hubSession.token}`,
              "content-type": "application/json",
            }),
            HttpClientRequest.bodyText(
              JSON.stringify({ noisePub: phoneNoisePub, label: "Hub-enrolled Phone" }),
              "application/json",
            ),
          ),
        );
        return { status: res.status, text: yield* res.text };
      }).pipe(Effect.provide(FetchHttpClient.layer));
      expect(enrollRes.status).toBe(200);
      yield* Queue.take(clientsChanges);
      const enrolled = JSON.parse(enrollRes.text) as { deviceId: string };

      // Phone authenticates directly on the node over Pen -> 200.
      const sessionBeforeRevoke = yield* requestPenSession(enrolled.deviceId, phoneNoisePub);
      expect(sessionBeforeRevoke.status).toBe(200);
      const issued = JSON.parse(sessionBeforeRevoke.body) as { token: string };

      // Hub owner revokes the phone's Hub session -> Hub automatically sends DELETE to the node.
      expect(yield* hubSessionStore.revoke(hubSession.sessionId)).toBe(true);
      yield* Queue.take(clientsChanges);

      // Node removed ONLY the hub-enrolled client, preserving the directly enrolled person device.
      const remaining = yield* nodePhone.listClients();
      expect(remaining.map((c) => c.id)).toEqual([directPhone.deviceId]);

      // Live Pen session was revoked on the node.
      const verifyAfterRevoke = yield* Effect.exit(
        nodeSessionStore.verify(
          issued.token,
          penClientConnection({
            meshId: PIN.meshId,
            self: SELF_ID,
            clientId: enrolled.deviceId,
            noisePub: phoneNoisePub,
          }).context,
        ),
      );
      expect(Exit.isFailure(verifyAfterRevoke)).toBe(true);

      // Subsequent POST /api/pen/client/session for the hub-enrolled phone returns 403.
      const sessionAfterRevoke = yield* requestPenSession(enrolled.deviceId, phoneNoisePub);
      expect(sessionAfterRevoke.status).toBe(403);

      // Direct person phone still authenticates cleanly.
      const directSession = yield* requestPenSession(directPhone.deviceId, directPhoneNoisePub);
      expect(directSession.status).toBe(200);
    }).pipe(Effect.scoped, Effect.provide(authLayer)),
);

it.effect(
  "replays persisted Pen enrollments across a Hub restart so revoking the Hub session still deletes the phone on the node",
  () =>
    Effect.gen(function* () {
      const node = yield* startLinkedPenNode("goat-restart-node-");
      const nodeLinkedToken = yield* node.nodeAuth.issueSession({
        scopes: [...HUB_PROXY_NODE_SCOPE_CEILING],
      });

      const nodes = yield* makeNodes({
        ...sshNode,
        routes: [{ kind: "linked", baseUrl: node.nodeBaseUrl }],
      });
      const secrets = makeSecrets();
      const enrollmentCleared = yield* Queue.unbounded<void>();
      const trackedSecrets = {
        ...secrets.service,
        remove: (name: string) =>
          secrets.service
            .remove(name)
            .pipe(
              Effect.tap(() =>
                name === PEN_ENROLLMENTS_SECRET_NAME
                  ? Queue.offer(enrollmentCleared, undefined)
                  : Effect.void,
              ),
            ),
      };
      yield* secrets.service.set(
        HubProxySessions.enrollmentSecretName("node-1"),
        new TextEncoder().encode(
          yield* encodeEnrollmentFixture({
            version: 1,
            nodeId: "node-1",
            baseUrl: node.nodeBaseUrl,
            token: nodeLinkedToken.token,
            scopes: HUB_PROXY_NODE_SCOPE_CEILING,
            expiresAt: null,
          }),
        ),
      );

      const hubAuth = yield* EnvironmentAuth.EnvironmentAuth;
      const hubSessionStore = yield* SessionStore.SessionStore;
      yield* hubAuth.setCloudLinkTrust("test-account");

      // Hub instance #1: enroll phone through HubProxy.
      const firstHubScope = yield* Scope.make();
      const firstSessions = yield* makeSessions(
        nodes.service,
        makeSsh(`${node.nodeBaseUrl}/`).service,
        trackedSecrets,
      ).pipe(Effect.provideService(Scope.Scope, firstHubScope));
      yield* nodes.subscribed;
      const hubBaseUrl = yield* serve(HubProxyHttp.layer).pipe(
        Effect.provideService(HubProxyNodes, nodes.service),
        Effect.provideService(HubProxySessions.HubProxySessions, firstSessions),
        Effect.provide(FetchHttpClient.layer),
        Effect.provideService(Scope.Scope, firstHubScope),
      );

      const hubSession = yield* hubAuth.issueSession({
        scopes: ["hub:proxy", ...AuthStandardClientScopes],
      });
      const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
      const enrollRes = yield* Effect.gen(function* () {
        const client = yield* HttpClient.HttpClient;
        const res = yield* client.execute(
          HttpClientRequest.post(`${hubBaseUrl}hub/nodes/node-1/api/pen/clients/enroll`).pipe(
            HttpClientRequest.setHeaders({
              authorization: `Bearer ${hubSession.token}`,
              "content-type": "application/json",
            }),
            HttpClientRequest.bodyText(
              JSON.stringify({ noisePub: phoneNoisePub, label: "Restarted Hub Phone" }),
              "application/json",
            ),
          ),
        );
        return { status: res.status, text: yield* res.text };
      }).pipe(Effect.provide(FetchHttpClient.layer));
      expect(enrollRes.status).toBe(200);
      yield* Queue.take(node.clientsChanges);
      const enrolled = JSON.parse(enrollRes.text) as { deviceId: string };
      expect(secrets.values.has(PEN_ENROLLMENTS_SECRET_NAME)).toBe(true);
      expect((yield* node.requestPenSession(enrolled.deviceId, phoneNoisePub)).status).toBe(200);

      // Simulate Hub process shutdown & restart with the same ServerSecretStore + SessionStore.
      yield* Scope.close(firstHubScope, Exit.void);
      const restartedNodes = yield* makeNodes({
        ...sshNode,
        routes: [{ kind: "linked", baseUrl: node.nodeBaseUrl }],
      });
      yield* makeSessions(
        restartedNodes.service,
        makeSsh(`${node.nodeBaseUrl}/`).service,
        trackedSecrets,
      );
      yield* restartedNodes.subscribed;

      // Revoking the Hub session on the restarted Hub immediately sends DELETE to the node.
      expect(yield* hubSessionStore.revoke(hubSession.sessionId)).toBe(true);
      yield* Queue.take(node.clientsChanges);
      yield* Queue.take(enrollmentCleared);

      expect(yield* node.nodePhone.listClients()).toEqual([]);
      expect((yield* node.requestPenSession(enrolled.deviceId, phoneNoisePub)).status).toBe(403);
      expect(secrets.values.has(PEN_ENROLLMENTS_SECRET_NAME)).toBe(false);
    }).pipe(Effect.scoped, Effect.provide(authLayer)),
);

it.effect("unenrolling a linked node sends DELETE to revoke hub-enrolled phones on the node", () =>
  Effect.gen(function* () {
    const node = yield* startLinkedPenNode("goat-unenroll-node-");
    const nodeLinkedToken = yield* node.nodeAuth.issueSession({
      scopes: [...HUB_PROXY_NODE_SCOPE_CEILING],
    });

    const nodes = yield* makeNodes({
      ...sshNode,
      routes: [{ kind: "linked", baseUrl: node.nodeBaseUrl }],
    });
    const secrets = makeSecrets();
    const enrollmentCleared = yield* Queue.unbounded<void>();
    const trackedSecrets = {
      ...secrets.service,
      remove: (name: string) =>
        secrets.service
          .remove(name)
          .pipe(
            Effect.tap(() =>
              name === PEN_ENROLLMENTS_SECRET_NAME
                ? Queue.offer(enrollmentCleared, undefined)
                : Effect.void,
            ),
          ),
    };
    yield* secrets.service.set(
      HubProxySessions.enrollmentSecretName("node-1"),
      new TextEncoder().encode(
        yield* encodeEnrollmentFixture({
          version: 1,
          nodeId: "node-1",
          baseUrl: node.nodeBaseUrl,
          token: nodeLinkedToken.token,
          scopes: HUB_PROXY_NODE_SCOPE_CEILING,
          expiresAt: null,
        }),
      ),
    );
    const sessions = yield* makeSessions(
      nodes.service,
      makeSsh(`${node.nodeBaseUrl}/`).service,
      trackedSecrets,
    );
    yield* nodes.subscribed;

    const hubAuth = yield* EnvironmentAuth.EnvironmentAuth;
    yield* hubAuth.setCloudLinkTrust("test-account");
    const hubBaseUrl = yield* serve(HubProxyHttp.layer).pipe(
      Effect.provideService(HubProxyNodes, nodes.service),
      Effect.provideService(HubProxySessions.HubProxySessions, sessions),
      Effect.provide(FetchHttpClient.layer),
    );

    const hubSession = yield* hubAuth.issueSession({
      scopes: ["hub:proxy", ...AuthStandardClientScopes],
    });
    const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
    const enrollRes = yield* Effect.gen(function* () {
      const client = yield* HttpClient.HttpClient;
      const res = yield* client.execute(
        HttpClientRequest.post(`${hubBaseUrl}hub/nodes/node-1/api/pen/clients/enroll`).pipe(
          HttpClientRequest.setHeaders({
            authorization: `Bearer ${hubSession.token}`,
            "content-type": "application/json",
          }),
          HttpClientRequest.bodyText(
            JSON.stringify({ noisePub: phoneNoisePub, label: "Unenroll Phone" }),
            "application/json",
          ),
        ),
      );
      return { status: res.status, text: yield* res.text };
    }).pipe(Effect.provide(FetchHttpClient.layer));
    expect(enrollRes.status).toBe(200);
    yield* Queue.take(node.clientsChanges);
    const enrolled = JSON.parse(enrollRes.text) as { deviceId: string };
    expect((yield* node.requestPenSession(enrolled.deviceId, phoneNoisePub)).status).toBe(200);

    // Unenrolling the node sends DELETE with the outgoing credential before dropping tracking.
    expect(yield* sessions.unenroll("node-1")).toBe(true);
    yield* Queue.take(node.clientsChanges);
    yield* Queue.take(enrollmentCleared);

    expect(yield* node.nodePhone.listClients()).toEqual([]);
    expect((yield* node.requestPenSession(enrolled.deviceId, phoneNoisePub)).status).toBe(403);
    expect(secrets.values.has(PEN_ENROLLMENTS_SECRET_NAME)).toBe(false);
  }).pipe(Effect.scoped, Effect.provide(authLayer)),
);
