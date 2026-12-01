// @effect-diagnostics nodeBuiltinImport:off -- tests speak the Pen v1.3 local delivery protocol over loopback sockets.
import * as NodeCrypto from "node:crypto";
import type * as NodeHttp from "node:http";
import * as NodePath from "node:path";

import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer";
import { EnvironmentId } from "@goat/contracts";
import { base32 } from "@goat/pen-protocol/identity";
import { encodeKey32 } from "@goat/pen-protocol/service";
import type { PenMembershipView } from "@goat/ssh/penMembershipWatch";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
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
import { dial, hello, http, PIN, response } from "./penDaemon.testkit.ts";
import { layerPenPhoneRoutes, layerPenRouteGate, layerPenSessionRoute } from "./PenHttp.ts";
import { PenMembershipWatch } from "./PenMembershipWatch.ts";
import type { PlatformProbe } from "./penPlatformGate.ts";
import * as PenPhoneRuntime from "./PenPhoneRuntime.ts";
import { PenRegistrar, PenRegistrationError, type PenRegistrationClient } from "./PenRegistrar.ts";
import { MainHttpServer } from "./PenRuntime.ts";
import * as PenSessions from "./PenSessions.ts";

export const MESH_ID = PIN.meshId;
export const SELF_ID = base32(
  NodeCrypto.createHash("sha256").update("self-node").digest().subarray(0, 16),
);
export const SERVER_NOISE_PUB = encodeKey32(
  NodeCrypto.createHash("sha256").update("server-noise").digest(),
);
export const TEST_EXE = "/fake/bin/pen";
export const TEST_STATE_DIR = "/fake/pen-home";
export const TEST_UID = 501;
export const TEST_RELAYS = [
  { url: "https://relay-a.example.com:443/", uplink: "up" as const },
] as const;

export const safeProbeFor = (state: { safe: boolean } = { safe: true }): PlatformProbe => ({
  platform: "darwin",
  uid: TEST_UID,
  realpath: async (path) => path,
  inspect: async (path) => {
    if (!state.safe) return { uid: 502, mode: 0o040777, kind: "directory" };
    if (path === TEST_EXE) return { uid: 0, mode: 0o100755, kind: "file" };
    if (path === TEST_STATE_DIR) return { uid: TEST_UID, mode: 0o040700, kind: "directory" };
    if (path === NodePath.join(TEST_STATE_DIR, "control.sock"))
      return { uid: TEST_UID, mode: 0o140600, kind: "socket" };
    return { uid: 0, mode: 0o040755, kind: "directory" };
  },
});

const encodeProofJson = Schema.encodeSync(Schema.fromJsonString(Schema.Unknown));

const daemonMac = (key: Uint8Array, nd: Buffer, ng: Buffer, json: string) =>
  NodeCrypto.createHmac("sha256", key)
    .update("pen-svc/1 pen", "ascii")
    .update(nd)
    .update(ng)
    .update(json, "latin1")
    .digest()
    .toString("base64url");

export const proveClient = (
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
    const json = encodeProofJson({
      v: 1,
      mesh: MESH_ID,
      self: SELF_ID,
      client: { id: client.id, noisePub: client.noisePub },
      stream: "goat",
    });
    conn.socket.write(json + " " + daemonMac(key, nd, ng, json) + "\n" + after);
    return conn;
  });

export const provePairing = (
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
    const json = encodeProofJson({
      v: 1,
      mesh: MESH_ID,
      self: SELF_ID,
      pairing: { invite: pairing.invite, noisePub: pairing.noisePub, sas: pairing.sas },
      stream: "goat",
    });
    conn.socket.write(json + " " + daemonMac(key, nd, ng, json) + "\n" + after);
    return conn;
  });

export const readyView = (
  gen: number,
  relays:
    | ReadonlyArray<{
        readonly url: string;
        readonly uplink: "up" | "connecting" | "replaced";
      }>
    | undefined = TEST_RELAYS,
): PenMembershipView => ({
  kind: "ready",
  selfName: "mac-studio",
  snapshot: {
    gen,
    mesh: MESH_ID,
    self: SELF_ID,
    members: [{ nodeId: SELF_ID, noisePub: SERVER_NOISE_PUB, name: "mac-studio", online: true }],
    revoked: [],
    ...(relays === undefined ? {} : { relays }),
  },
});

export const callMain = (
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

export const phoneHarness = (options?: {
  readonly devUrl?: URL;
  readonly probe?: PlatformProbe;
  readonly initialClientsJson?: string;
}) =>
  Effect.gen(function* () {
    const mainDeferred = yield* Deferred.make<NodeHttp.Server>();
    let mainPort = 0;
    const seen: Array<string> = [];
    const stateChanges = yield* Queue.unbounded<void>();
    const clientsChanges = yield* Queue.unbounded<void>();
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
      replaced: boolean;
      failNextSetClients: boolean;
      readonly markReplaced: () => Effect.Effect<void>;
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
            replaced: false,
            failNextSetClients: false,
            markReplaced: () =>
              Effect.sync(() => {
                record.replaced = true;
              }).pipe(Effect.andThen(Deferred.succeed(lost, undefined)), Effect.asVoid),
            clientSyncs: [],
            invites: [],
            cancelled: [],
          };
          registrations.push(record);
          return {
            id: "phonereg123",
            lost,
            wasReplaced: () => record.replaced,
            setClients: (args) =>
              Effect.suspend(() => {
                if (record.failNextSetClients) {
                  record.failNextSetClients = false;
                  return Effect.fail(
                    new PenRegistrationError({ reason: "simulated sync failure" }),
                  );
                }
                record.clientSyncs.push(args);
                return Effect.void;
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
      PenSessions.layer,
      Layer.succeed(MainHttpServer, { server: mainDeferred }),
      Layer.succeed(PenMembershipWatch, watchService),
      Layer.succeed(PenRegistrar, registrarService),
    ).pipe(
      Layer.provideMerge(EnvironmentAuth.layer),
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
      Effect.gen(function* () {
        if (options?.initialClientsJson !== undefined) {
          const secrets = yield* ServerSecretStore.ServerSecretStore;
          yield* secrets.set(
            PenPhoneRuntime.PEN_PHONE_CLIENTS_SECRET,
            new TextEncoder().encode(options.initialClientsJson),
          );
        }
        return yield* PenPhoneRuntime.make({
          penExecutable: Effect.succeed(TEST_EXE),
          stateDir: TEST_STATE_DIR,
          probe: options?.probe ?? safeProbeFor(),
          onStateChanged: Queue.offer(stateChanges, undefined).pipe(Effect.asVoid),
          onClientsChanged: Queue.offer(clientsChanges, undefined).pipe(Effect.asVoid),
          onPairResultArmed: Queue.offer(pairResultArmed, undefined).pipe(Effect.asVoid),
        });
      }),
    );

    const fullLayer = phoneLayer.pipe(Layer.provideMerge(services));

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
      clientsChanges,
      pairResultArmed,
      registrations,
    };
  });
