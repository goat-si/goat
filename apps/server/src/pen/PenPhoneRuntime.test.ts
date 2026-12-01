// @effect-diagnostics nodeBuiltinImport:off -- tests speak the Pen v1.3 local delivery protocol over loopback sockets.
import * as NodeCrypto from "node:crypto";
import type * as NodeHttp from "node:http";

import * as NodeCryptoLayer from "@effect/platform-node/NodeCrypto";
import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat/contracts";
import { DEFAULT_PEN_RELAYS, decodePairQr, pairingCode } from "@goat/pen-protocol/client/pairing";
import { base32 } from "@goat/pen-protocol/identity";
import { encodeKey32 } from "@goat/pen-protocol/service";
import type { PenMembershipView } from "@goat/ssh/penMembershipWatch";
import * as Clock from "effect/Clock";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import { connectionOf } from "../auth/connectionContext.ts";
import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as SessionStore from "../auth/SessionStore.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { createGuardedHttpServer } from "../httpResponseErrorGuard.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as PenEnablement from "./PenEnablement.ts";
import { dial, hello, http, member, PIN, prove, response } from "./penDaemon.testkit.ts";
import { layerPenPhoneRoutes, layerPenRouteGate, layerPenSessionRoute } from "./PenHttp.ts";
import { PenMembershipWatch } from "./PenMembershipWatch.ts";
import * as PenPhoneRuntime from "./PenPhoneRuntime.ts";
import { PenRegistrar, type PenRegistrationClient } from "./PenRegistrar.ts";
import { MainHttpServer } from "./PenRuntime.ts";
import * as PenSessions from "./PenSessions.ts";

const MESH_ID = PIN.meshId;
const SELF_ID = base32(
  NodeCrypto.createHash("sha256").update("self-node").digest().subarray(0, 16),
);
const SERVER_NOISE_PUB = encodeKey32(
  NodeCrypto.createHash("sha256").update("server-noise").digest(),
);

const daemonMac = (key: Uint8Array, nd: Buffer, ng: Buffer, json: string) =>
  NodeCrypto.createHmac("sha256", key)
    .update("pen-svc/1 pen", "ascii")
    .update(nd)
    .update(ng)
    .update(json, "latin1")
    .digest()
    .toString("base64url");

const proveClient = (
  port: number,
  key: Uint8Array,
  client: { readonly id: string; readonly noisePub: string },
  after = "",
) =>
  Effect.gen(function* () {
    const conn = yield* dial(port);
    const { nd, line } = hello();
    conn.socket.write(line);
    const [ngText] = (yield* conn.line()).split(" ");
    const ng = Buffer.from(ngText ?? "", "base64url");
    const json = JSON.stringify({
      v: 1,
      mesh: MESH_ID,
      self: SELF_ID,
      client: { id: client.id, noisePub: client.noisePub },
      stream: "goat",
    });
    conn.socket.write(json + " " + daemonMac(key, nd, ng, json) + "\n" + after);
    return conn;
  });

const provePairing = (
  port: number,
  key: Uint8Array,
  pairing: { readonly invite: string; readonly noisePub: string; readonly sas: string },
  after = "",
) =>
  Effect.gen(function* () {
    const conn = yield* dial(port);
    const { nd, line } = hello();
    conn.socket.write(line);
    const [ngText] = (yield* conn.line()).split(" ");
    const ng = Buffer.from(ngText ?? "", "base64url");
    const json = JSON.stringify({
      v: 1,
      mesh: MESH_ID,
      self: SELF_ID,
      pairing: { invite: pairing.invite, noisePub: pairing.noisePub, sas: pairing.sas },
      stream: "goat",
    });
    conn.socket.write(json + " " + daemonMac(key, nd, ng, json) + "\n" + after);
    return conn;
  });

const readyView = (
  gen: number,
  relays?: ReadonlyArray<{
    readonly url: string;
    readonly uplink: "up" | "connecting" | "replaced";
  }>,
): PenMembershipView => ({
  kind: "ready",
  snapshot: {
    gen,
    mesh: MESH_ID,
    self: SELF_ID,
    members: [{ nodeId: SELF_ID, noisePub: SERVER_NOISE_PUB, name: "mac-studio", online: true }],
    revoked: [],
    ...(relays === undefined ? {} : { relays }),
  },
});

const callMain = (
  port: number,
  method: string,
  path: string,
  headers: Record<string, string> = {},
  body = "",
) =>
  Effect.gen(function* () {
    const conn = yield* dial(port);
    conn.socket.write(http(method, path, headers, body));
    return yield* response(conn);
  });

const harness = (options?: { readonly devUrl?: URL }) =>
  Effect.gen(function* () {
    const mainDeferred = yield* Deferred.make<NodeHttp.Server>();
    let mainPort = 0;
    const seen: Array<string> = [];
    const stateChanges = yield* Queue.unbounded<void>();
    const pairResultArmed = yield* Queue.unbounded<void>();
    const published = yield* PubSub.sliding<PenMembershipView>({ capacity: 1, replay: 1 });
    let currentView: PenMembershipView = { kind: "unavailable", reason: "stale" };
    yield* PubSub.publish(published, currentView);

    const pushView = (view: PenMembershipView) =>
      Effect.sync(() => {
        currentView = view;
      }).pipe(Effect.andThen(PubSub.publish(published, view)), Effect.asVoid);

    const watchService = PenMembershipWatch.of({
      current: Effect.sync(() => currentView),
      changes: Stream.fromPubSub(published),
      marks: Effect.succeed({ closed: 0, left: 0 }),
    });

    interface RecordedReg {
      readonly port: number;
      readonly key: Uint8Array;
      readonly lost: Deferred.Deferred<void>;
      readonly clientSyncs: Array<{
        readonly gen: number;
        readonly clients: ReadonlyArray<PenRegistrationClient>;
      }>;
      readonly invites: Array<{
        readonly id: string;
        readonly psk: string;
        readonly expiresAt: number;
      }>;
      readonly cancelled: Array<string>;
    }
    const registrations: Array<RecordedReg> = [];

    const registrarService = PenRegistrar.of({
      register: (input) =>
        Effect.gen(function* () {
          const lost = yield* Deferred.make<void>();
          yield* Effect.addFinalizer(() => Deferred.succeed(lost, undefined).pipe(Effect.asVoid));
          const record: RecordedReg = {
            port: input.port,
            key: input.key,
            lost,
            clientSyncs: [],
            invites: [],
            cancelled: [],
          };
          registrations.push(record);
          return {
            id: "phonereg123",
            lost,
            setClients: (args) =>
              Effect.sync(() => {
                record.clientSyncs.push(args);
              }),
            setInvite: (args) =>
              Effect.sync(() => {
                record.invites.push(args);
              }),
            cancelInvite: (args) =>
              Effect.sync(() => {
                record.cancelled.push(args.id);
              }),
          };
        }),
    });

    const baseConfig = ServerConfig.layerTest(process.cwd(), { prefix: "goat-pen-phone-" });
    const configLayer =
      options?.devUrl === undefined
        ? baseConfig
        : Layer.effect(
            ServerConfig.ServerConfig,
            Effect.map(ServerConfig.ServerConfig, (cfg) => ({ ...cfg, devUrl: options.devUrl })),
          ).pipe(Layer.provide(baseConfig));

    const services = Layer.mergeAll(
      PenEnablement.layer,
      PenSessions.layer,
      EnvironmentAuth.layer,
      SessionStore.layer,
      ServerSecretStore.layer,
      SqlitePersistence.layerMemory,
      Layer.succeed(MainHttpServer, { server: mainDeferred }),
      Layer.succeed(PenMembershipWatch, watchService),
      Layer.succeed(PenRegistrar, registrarService),
      Layer.succeed(ServerEnvironment.ServerEnvironmentIdentity, {
        getEnvironmentId: Effect.succeed(EnvironmentId.make("pen-phone-env")),
      }),
    ).pipe(
      Layer.provideMerge(PenEnablement.layer),
      Layer.provideMerge(SessionStore.layer),
      Layer.provideMerge(ServerSecretStore.layer),
      Layer.provideMerge(SqlitePersistence.layerMemory),
      Layer.provideMerge(
        Layer.succeed(ServerEnvironment.ServerEnvironmentIdentity, {
          getEnvironmentId: Effect.succeed(EnvironmentId.make("pen-phone-env")),
        }),
      ),
      Layer.provideMerge(configLayer),
    );

    const phoneLayer = Layer.effect(
      PenPhoneRuntime.PenPhoneRuntime,
      PenPhoneRuntime.make({
        penExecutable: Effect.succeed("/fake/bin/pen"),
        stateDir: "/fake/pen-home",
        onStateChanged: Queue.offer(stateChanges, undefined).pipe(Effect.asVoid),
        onPairResultArmed: Queue.offer(pairResultArmed, undefined).pipe(Effect.asVoid),
      }),
    );

    const fullLayer = Layer.mergeAll(services, phoneLayer).pipe(Layer.provideMerge(services));

    const recordRoute = (name: string) =>
      Effect.map(HttpServerRequest.HttpServerRequest, (request) => {
        seen.push(`${name}:${connectionOf(request)?.kind ?? "none"}`);
        return HttpServerResponse.text(name);
      });

    const built = yield* Layer.build(
      HttpRouter.serve(
        Layer.mergeAll(
          layerPenRouteGate,
          layerPenSessionRoute,
          layerPenPhoneRoutes,
          HttpRouter.add("GET", "/.well-known/goat/environment", recordRoute("env")),
          HttpRouter.add("GET", "/api/auth/session", recordRoute("auth")),
          HttpRouter.add("GET", "/api/projects", recordRoute("projects")),
          HttpRouter.add("GET", "/api/orchestration/shell", recordRoute("shell")),
          HttpRouter.add("POST", "/mcp", recordRoute("mcp")),
          HttpRouter.add("GET", "/ws", recordRoute("ws")),
        ),
        { disableListenLog: true, disableLogger: true },
      ).pipe(
        Layer.provideMerge(fullLayer),
        Layer.provideMerge(
          NodeHttpServer.layer(
            () => {
              const server = createGuardedHttpServer();
              server.once("listening", () => {
                const address = server.address();
                mainPort = typeof address === "object" && address !== null ? address.port : 0;
                Deferred.doneUnsafe(mainDeferred, Effect.succeed(server));
              });
              return server;
            },
            { port: 0, host: "127.0.0.1" },
          ),
        ),
      ),
    );
    const phone = built.mapUnsafe.get(
      PenPhoneRuntime.PenPhoneRuntime.key,
    ) as PenPhoneRuntime.PenPhoneRuntime["Service"];
    const auth = built.mapUnsafe.get(
      EnvironmentAuth.EnvironmentAuth.key,
    ) as EnvironmentAuth.EnvironmentAuth["Service"];
    const sessionStore = built.mapUnsafe.get(
      SessionStore.SessionStore.key,
    ) as SessionStore.SessionStore["Service"];
    yield* Deferred.await(mainDeferred);
    if (options?.devUrl === undefined) {
      // Wait for initial unavailable view reconciliation.
      yield* Queue.take(stateChanges);
    }
    return {
      phone,
      auth,
      sessionStore,
      mainPort,
      seen,
      pushView,
      stateChanges,
      pairResultArmed,
      registrations,
    };
  });

it.layer(Layer.mergeAll(NodeServices.layer, NodeCryptoLayer.layer))(
  "PenPhoneRuntime v1.3 phone target",
  (it) => {
    it.effect(
      "enrolls a phone client, issues a bound pen-client session, enforces route isolation, and keeps member links closed",
      () =>
        Effect.gen(function* () {
          const h = yield* harness();
          expect(PenEnablement.PEN_TARGET_ENABLED).toBe(false);
          expect(yield* h.phone.endpoint).toBeUndefined();

          // Become ready without relays -> falls back to DEFAULT_PEN_RELAYS.
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          expect(yield* h.phone.endpoint).toEqual({
            nodeId: SELF_ID,
            serverNoisePub: SERVER_NOISE_PUB,
            relays: [...DEFAULT_PEN_RELAYS],
          });
          expect(h.registrations).toHaveLength(1);
          const reg = h.registrations[0]!;
          expect(reg.clientSyncs).toEqual([{ gen: 1, clients: [] }]);

          // Relay update refreshes endpoint without restarting registration.
          yield* h.pushView(
            readyView(2, [
              { url: "https://relay-a.example.com:443/", uplink: "up" },
              { url: "http://insecure.invalid", uplink: "up" },
            ]),
          );
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(1);
          expect(yield* h.phone.endpoint).toEqual({
            nodeId: SELF_ID,
            serverNoisePub: SERVER_NOISE_PUB,
            relays: ["wss://relay-a.example.com"],
          });

          // Main listener enrollment requires authentication and orchestration:read.
          const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
          expect(
            (yield* callMain(
              h.mainPort,
              "POST",
              "/api/pen/clients/enroll",
              { "content-type": "application/json" },
              JSON.stringify({ noisePub: phoneNoisePub, label: "iPhone 16" }),
            )).status,
          ).toBe(401);

          const mainSession = yield* h.auth.issueSession({
            scopes: ["orchestration:read"],
          });
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${mainSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneNoisePub, label: "iPhone 16" }),
          );
          expect(enrollRes.status).toBe(200);
          const enrolled = JSON.parse(enrollRes.body) as {
            deviceId: string;
            nodeId: string;
            serverNoisePub: string;
            relays: Array<string>;
          };
          expect(enrolled.deviceId).toMatch(/^[a-z2-7]{26}$/u);
          expect(enrolled.nodeId).toBe(SELF_ID);
          expect(enrolled.serverNoisePub).toBe(SERVER_NOISE_PUB);
          expect(enrolled.relays).toEqual(["wss://relay-a.example.com"]);
          expect(reg.clientSyncs).toHaveLength(2);
          expect(reg.clientSyncs[1]).toEqual({
            gen: 2,
            clients: [{ id: enrolled.deviceId, noisePub: phoneNoisePub }],
          });

          // Re-enrolling same noisePub reuses the exact same deviceId.
          const enrollAgain = yield* h.phone.enrollClient({
            noisePub: phoneNoisePub,
            label: "iPhone 16 Pro",
          });
          expect(enrollAgain.deviceId).toBe(enrolled.deviceId);

          // Invalid noisePub fails with 400.
          const badEnroll = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${mainSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: "not-a-valid-key" }),
          );
          expect(badEnroll.status).toBe(400);

          // Member delivery identity is refused by the phone listener at handshake.
          const memberConn = yield* prove(reg.port, member("a"), {
            key: reg.key,
            self: SELF_ID,
            after: http("GET", "/.well-known/goat/environment"),
          });
          yield* Deferred.await(memberConn.closed);
          expect(memberConn.received()).toBe("");

          // Proven phone client calls POST /api/pen/client/session to get a bound bearer token.
          const client = { id: enrolled.deviceId, noisePub: phoneNoisePub };
          const sessionRes = yield* proveClient(
            reg.port,
            reg.key,
            client,
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(sessionRes.status).toBe(200);
          const issued = JSON.parse(sessionRes.body) as {
            token: string;
            expiresAt: string;
            scopes: Array<string>;
            environmentId: string;
            label: string;
          };
          expect(issued.environmentId).toBe("pen-phone-env");
          expect(issued.scopes).toContain("orchestration:read");

          const bearer = { authorization: `Bearer ${issued.token}` };
          // Admitted phone routes succeed with the bound token.
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              client,
              http("GET", "/api/auth/session", bearer),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(200);
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              client,
              http("GET", "/api/projects", bearer),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(200);
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              client,
              http("GET", "/ws?orchestrationProtocol=2&frameParts=1", {
                ...bearer,
                connection: "Upgrade",
                upgrade: "websocket",
                "sec-websocket-key": "dGhlIHNhbXBsZSBub25jZQ==",
                "sec-websocket-version": "13",
              }),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(200);

          // Off-table routes (/mcp, /api/pen/pair) are 404.
          expect(
            (yield* proveClient(reg.port, reg.key, client, http("POST", "/mcp", bearer)).pipe(
              Effect.flatMap(response),
            )).status,
          ).toBe(404);
          expect(
            (yield* proveClient(reg.port, reg.key, client, http("POST", "/api/pen/pair")).pipe(
              Effect.flatMap(response),
            )).status,
          ).toBe(404);

          // Wrong client identity cannot use the token (401).
          const otherClient = {
            id: member("z"),
            noisePub: encodeKey32(NodeCrypto.randomBytes(32)),
          };
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              otherClient,
              http("GET", "/api/projects", bearer),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(401);

          // Bound phone token cannot be used on the main listener.
          expect(
            (yield* callMain(
              h.mainPort,
              "POST",
              "/api/pen/clients/enroll",
              { ...bearer, "content-type": "application/json" },
              JSON.stringify({ noisePub: otherClient.noisePub }),
            )).status,
          ).toBe(401);

          // Unenrolled client cannot mint a session (403).
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              otherClient,
              http("POST", "/api/pen/client/session"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(403);

          // Registration loss tears down endpoint.
          yield* Deferred.succeed(reg.lost, undefined);
          yield* Queue.take(h.stateChanges);
          expect(yield* h.phone.endpoint).toBeUndefined();
        }).pipe(Effect.scoped),
    );

    it.effect(
      "runs the full QR pairing lifecycle: invite -> submit -> 204 poll -> SAS approve -> 200 & decline -> 409",
      () =>
        Effect.gen(function* () {
          const h = yield* harness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const person = yield* h.auth.issueSession({
            scopes: ["orchestration:read"],
          });
          const personHeaders = {
            authorization: `Bearer ${person.token}`,
            "content-type": "application/json",
          };

          // Mint invite on main listener.
          const inviteRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/invite",
            personHeaders,
          );
          expect(inviteRes.status).toBe(200);
          const minted = JSON.parse(inviteRes.body) as {
            inviteId: string;
            pairUrl: string;
            expiresAtSeconds: number;
            nodeId: string;
            serverNoisePub: string;
            relays: Array<string>;
          };
          expect(reg.invites).toHaveLength(1);
          expect(reg.invites[0]!.id).toBe(minted.inviteId);

          // QR URL decodes cleanly with decodePairQr.
          const nowSec = Math.floor((yield* Clock.currentTimeMillis) / 1000);
          const decodedQr = decodePairQr(minted.pairUrl, {
            compiledRelays: DEFAULT_PEN_RELAYS,
            nowSeconds: nowSec,
          });
          expect(decodedQr.nodeId).toBe(SELF_ID);

          const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
          const sasBytes = NodeCrypto.randomBytes(32);
          const sasBase64 = encodeKey32(sasBytes);
          const expectedCode = pairingCode(sasBytes);
          const pairing = {
            invite: minted.inviteId,
            noisePub: phoneNoisePub,
            sas: sasBase64,
          };

          // Pairing connection cannot reach non-pairing routes (404).
          expect(
            (yield* provePairing(
              reg.port,
              reg.key,
              pairing,
              http("GET", "/.well-known/goat/environment"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(404);
          expect(
            (yield* provePairing(
              reg.port,
              reg.key,
              pairing,
              http("POST", "/api/pen/client/session"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(404);

          // POST /api/pen/pair returns 202.
          const submitRes = yield* provePairing(
            reg.port,
            reg.key,
            pairing,
            http(
              "POST",
              "/api/pen/pair",
              { "content-type": "application/json" },
              JSON.stringify({ name: "Jun's iPhone", platform: "ios", appVersion: "1.0.0" }),
            ),
          ).pipe(Effect.flatMap(response));
          expect(submitRes.status).toBe(202);

          // GET /api/pen/pair/result holds up to 25 s and returns 204 if not yet approved.
          const pollTimeoutFiber = yield* provePairing(
            reg.port,
            reg.key,
            pairing,
            http("GET", "/api/pen/pair/result"),
          ).pipe(Effect.flatMap(response), Effect.forkChild);
          yield* Queue.take(h.pairResultArmed);
          yield* TestClock.adjust("25 seconds");
          const timedOutPoll = yield* Fiber.join(pollTimeoutFiber);
          expect(timedOutPoll.status).toBe(204);

          // Wrong SAS is rejected with 409 without burning the invite.
          const wrongCode = expectedCode === "000000" ? "111111" : "000000";
          const badApprove = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/approve",
            personHeaders,
            JSON.stringify({ inviteId: minted.inviteId, sas: wrongCode }),
          );
          expect(badApprove.status).toBe(409);

          // Start a second poll and approve with the real 6-digit SAS code.
          const pollApproveFiber = yield* provePairing(
            reg.port,
            reg.key,
            pairing,
            http("GET", "/api/pen/pair/result"),
          ).pipe(Effect.flatMap(response), Effect.forkChild);
          yield* Queue.take(h.pairResultArmed);

          const approveRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/approve",
            personHeaders,
            JSON.stringify({ inviteId: minted.inviteId, sas: expectedCode }),
          );
          expect(approveRes.status).toBe(200);
          const approved = JSON.parse(approveRes.body) as {
            deviceId: string;
            environmentId: string;
            label: string;
          };
          expect(approved.deviceId).toMatch(/^[a-z2-7]{26}$/u);
          expect(approved.environmentId).toBe("pen-phone-env");
          expect(reg.cancelled).toContain(minted.inviteId);

          const pollResult = yield* Fiber.join(pollApproveFiber);
          expect(pollResult.status).toBe(200);
          expect(JSON.parse(pollResult.body)).toEqual(approved);

          // Newly paired phone can immediately open a client session.
          const sessionRes = yield* proveClient(
            reg.port,
            reg.key,
            { id: approved.deviceId, noisePub: phoneNoisePub },
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(sessionRes.status).toBe(200);

          // Decline path resolves GET /api/pen/pair/result with 409.
          const secondInvite = yield* h.phone.mintPairInvite();
          const secondPairing = {
            invite: secondInvite.inviteId,
            noisePub: encodeKey32(NodeCrypto.randomBytes(32)),
            sas: encodeKey32(NodeCrypto.randomBytes(32)),
          };
          expect(
            (yield* provePairing(
              reg.port,
              reg.key,
              secondPairing,
              http("POST", "/api/pen/pair", { "content-type": "application/json" }, "{}"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(202);
          const pollDeclineFiber = yield* provePairing(
            reg.port,
            reg.key,
            secondPairing,
            http("GET", "/api/pen/pair/result"),
          ).pipe(Effect.flatMap(response), Effect.forkChild);
          yield* Queue.take(h.pairResultArmed);
          const declineRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/decline",
            personHeaders,
            JSON.stringify({ inviteId: secondInvite.inviteId }),
          );
          expect(declineRes.status).toBe(200);
          const declinedPoll = yield* Fiber.join(pollDeclineFiber);
          expect(declinedPoll.status).toBe(409);
          expect(JSON.parse(declinedPoll.body)).toEqual({ reason: "Pairing was declined." });
        }).pipe(Effect.scoped),
    );

    it.effect("does not register in dev mode unless GOAT_DEV_PEN_PHONE=on", () =>
      Effect.gen(function* () {
        const h = yield* harness({ devUrl: new URL("http://127.0.0.1:5173") });
        yield* h.pushView(readyView(1));
        expect(h.registrations).toHaveLength(0);
        expect(yield* h.phone.endpoint).toBeUndefined();
      }).pipe(Effect.scoped),
    );
  },
);
