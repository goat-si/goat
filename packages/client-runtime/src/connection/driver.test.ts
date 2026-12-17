import {
  ORCHESTRATION_PROTOCOL_VERSION,
  EnvironmentId,
  type DesktopSshPreparationProgress,
  type ServerConfig,
} from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as TestClock from "effect/testing/TestClock";
import { RemoteEnvironmentAuthorization } from "../authorization/service.ts";
import * as RpcHttp from "../rpc/http.ts";
import { makeHostDouble } from "../goat2/testing/hostDouble.ts";

import * as ClientCapabilities from "../platform/capabilities.ts";
import type { WsRpcProtocolClient } from "../rpc/protocol.ts";
import * as RpcSession from "../rpc/session.ts";
import type { ConnectionCatalogEntry } from "./catalog.ts";
import { unansweredRequestCheckInterval } from "./connectedLease.ts";
import * as Driver from "./driver.ts";
import * as Resolver from "./resolver.ts";
import { hubProxyRefusal } from "./hubProxyHttp.ts";
import {
  BearerConnectionTarget,
  ConnectionAttemptSuperseded,
  ConnectionBlockedError,
  ConnectionTransientError,
  HubProxyConnectionTarget,
  Goat2PenConnectionTarget,
  PrimaryConnectionTarget,
  SshConnectionTarget,
  type PreparedConnection,
} from "./model.ts";

const target = new SshConnectionTarget({
  environmentId: EnvironmentId.make("ssh-fixture"),
  label: "Fixture",
  connectionId: "ssh:fixture",
});
const entry: ConnectionCatalogEntry = { target, profile: Option.none(), enabled: true };
const prepared: PreparedConnection = {
  target,
  environmentId: target.environmentId,
  label: target.label,
  httpBaseUrl: "http://127.0.0.1:1234",
  socketUrl: "ws://127.0.0.1:1234/ws",
  httpAuthorization: null,
};
const client = {} as WsRpcProtocolClient;
const session: RpcSession.RpcSession = {
  client,
  initialConfig: Effect.never,
  subscribeServerConfig: (input) => client.subscribeServerConfig(input ?? {}),
  ready: Effect.void,
  probe: Effect.void,
  inboundFrames: Effect.succeed(0),
  closed: Effect.never,
};

/** Desktop's primary: signed in by bearer, so the driver never asks for its session. */
const bearerOnly = Layer.succeed(ClientCapabilities.PrimaryEnvironmentAuth, {
  bearerToken: Effect.succeedNone,
});

function driverWith(
  prepare: Resolver.ConnectionResolver["Service"]["prepare"],
  options?: RpcSession.RpcSessionOptions,
) {
  return (options === undefined ? Driver.make : Driver.makeWithOptions(options)).pipe(
    Effect.provide(
      Layer.mergeAll(
        Layer.mock(RemoteEnvironmentAuthorization)({
          rememberCheckedDescriptor: () => Effect.void,
        }),
        Layer.mock(Resolver.ConnectionResolver)({ prepare }),
        Layer.mock(RpcSession.RpcSessionFactory)({ connect: () => Effect.succeed(session) }),
        bearerOnly,
        RpcHttp.layerRemoteHttpClient(() => Promise.reject(new Error("No HTTP request expected."))),
      ),
    ),
  );
}

const STUDIO = new PrimaryConnectionTarget({
  environmentId: EnvironmentId.make("studio"),
  label: "Mac Studio",
  httpBaseUrl: "http://127.0.0.1:3773",
  wsBaseUrl: "ws://127.0.0.1:3773",
});
const studioEntry: ConnectionCatalogEntry = {
  target: STUDIO,
  profile: Option.none(),
  enabled: true,
};
const cookieTab: PreparedConnection = {
  target: STUDIO,
  environmentId: STUDIO.environmentId,
  label: STUDIO.label,
  httpBaseUrl: "http://127.0.0.1:3773",
  socketUrl: "ws://127.0.0.1:3773/ws",
  httpAuthorization: null,
};
const droppedSocket = new ConnectionTransientError({
  reason: "transport",
  detail: "Mac Studio could not establish a WebSocket connection.",
  hop: "server",
});

/** A primary attempt whose socket fails, over a server at that address whose descriptor says `answeringId`. */
function refusedSocket(options: {
  readonly prepared?: PreparedConnection;
  readonly failure?: ConnectionTransientError;
  readonly sessionEnded?: (httpBaseUrl: string) => Effect.Effect<boolean>;
  readonly answeringId?: string;
}) {
  const descriptorReads: string[] = [];
  const driver = Driver.make.pipe(
    Effect.provide(
      Layer.mergeAll(
        Layer.mock(RemoteEnvironmentAuthorization)({
          rememberCheckedDescriptor: () => Effect.void,
        }),
        Layer.mock(Resolver.ConnectionResolver)({
          prepare: () => Effect.succeed(options.prepared ?? cookieTab),
        }),
        Layer.mock(RpcSession.RpcSessionFactory)({
          connect: () => Effect.fail(options.failure ?? droppedSocket),
        }),
        Layer.succeed(ClientCapabilities.PrimaryEnvironmentAuth, {
          bearerToken: Effect.succeedNone,
          ...(options.sessionEnded === undefined ? {} : { sessionEnded: options.sessionEnded }),
        }),
        RpcHttp.layerRemoteHttpClient((input) => {
          descriptorReads.push(String(input));
          return Promise.resolve(
            Response.json({
              environmentId: options.answeringId ?? STUDIO.environmentId,
              label: "Mac Studio",
              platform: { os: "darwin", arch: "arm64" },
              serverVersion: "1",
              capabilities: {},
            }),
          );
        }),
      ),
    ),
  );
  return { driver, descriptorReads };
}

const answering = (answer: boolean) => {
  const reads: string[] = [];
  const sessionEnded = (httpBaseUrl: string) =>
    Effect.sync(() => {
      reads.push(httpBaseUrl);
      return answer;
    });
  return { reads, sessionEnded };
};

describe("GOAT 2 Pen route", () => {
  it.effect("fails clearly without a Pen platform capability without resolving a v1 endpoint", () =>
    Effect.gen(function* () {
      const target = new Goat2PenConnectionTarget({
        environmentId: EnvironmentId.make("pen-fixture"), label: "Pen fixture",
        connectionId: "pen-fixture", nodeId: "node", noisePub: "public-key",
        relays: ["relay"], phoneKeyRef: "key-reference",
      });
      const driver = yield* driverWith(() => Effect.die("v1 resolver must not run"));
      const error = yield* driver.connect({ target, profile: Option.none(), enabled: true }, () => Effect.void).pipe(Effect.scoped, Effect.flip);
      expect(error).toMatchObject({ _tag: "ConnectionBlockedError", reason: "unsupported", detail: "Pen connections are unavailable on this client." });
    }),
  );

  it.effect("connects the GOAT 2 phone wire without sending v1 RPC frames", () =>
    Effect.gen(function* () {
      const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
      const host = makeHostDouble();
      const driver = yield* driverWith(() => Effect.die("v1 resolver must not run")).pipe(Effect.provide(Layer.succeed(ClientCapabilities.Goat2PenSocket, { open: () => host.socket })));
      yield* Effect.scoped(Effect.gen(function* () {
        const lease = yield* driver.connect({ target, profile: Option.none(), enabled: true }, () => Effect.void);
        expect((yield* lease.session.initialConfig).environment.environmentId).toBe("machine");
        expect(host.sent).toEqual([]);
      }));
    }),
  );

  it.effect("a Pen session carries the platform's pingInterval, so its lease scales the unanswered-request check to it", () =>
    Effect.gen(function* () {
      const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
      const pingIntervalOf = (options?: RpcSession.RpcSessionOptions) =>
        Effect.gen(function* () {
          const host = makeHostDouble();
          const driver = yield* driverWith(() => Effect.die("v1 resolver must not run"), options).pipe(Effect.provide(Layer.succeed(ClientCapabilities.Goat2PenSocket, { open: () => host.socket })));
          return yield* Effect.scoped(Effect.gen(function* () {
            const lease = yield* driver.connect({ target, profile: Option.none(), enabled: true }, () => Effect.void);
            yield* lease.session.initialConfig;
            return { pingInterval: lease.session.pingInterval, has: "pingInterval" in lease.session };
          }));
        });
      const mobile = yield* pingIntervalOf({ pingInterval: "45 seconds" });
      expect(mobile.pingInterval).toBe("45 seconds");
      // 45 s keepalive: one check every 31.5 s, where the session without it was checked every 3.5 s.
      expect(Duration.toMillis(unansweredRequestCheckInterval(mobile.pingInterval))).toBe(31_500);
      const desktop = yield* pingIntervalOf();
      expect(desktop).toEqual({ pingInterval: undefined, has: false });
      expect(Duration.toMillis(unansweredRequestCheckInterval(desktop.pingInterval))).toBe(3_500);
    }),
  );

  it.effect("opens the socket through the Pen platform capability with the target, never the v1 resolver", () =>
    Effect.gen(function* () {
      const target = new Goat2PenConnectionTarget({
        environmentId: EnvironmentId.make("pen-fixture"), label: "Pen fixture",
        connectionId: "pen-fixture", nodeId: "node", noisePub: "public-key",
        relays: ["relay"], phoneKeyRef: "key-reference",
      });
      const opened: Array<Goat2PenConnectionTarget> = [];
      // A Pen socket that never opens: it reports an error and a close, as a refused dial does.
      class RefusedPenSocket {
        readyState = 0;
        private readonly listeners = new Map<string, Array<(event: any) => void>>();
        constructor() {
          queueMicrotask(() => {
            this.readyState = 3;
            for (const listener of this.listeners.get("error") ?? []) listener({ type: "error" });
            for (const listener of this.listeners.get("close") ?? []) listener({ type: "close", code: 1006, reason: "", wasClean: false });
          });
        }
        addEventListener(type: string, listener: (event: any) => void) {
          this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
        }
        removeEventListener(type: string, listener: (event: any) => void) {
          this.listeners.set(type, (this.listeners.get(type) ?? []).filter((entry) => entry !== listener));
        }
        send() { throw new Error("INVALID_STATE_ERR"); }
        close() {}
      }
      const driver = yield* driverWith(() => Effect.die("v1 resolver must not run")).pipe(
        Effect.provide(Layer.succeed(ClientCapabilities.Goat2PenSocket, {
          open: (pen) => { opened.push(pen); return new RefusedPenSocket() as never; },
        })),
      );
      const error = yield* driver.connect({ target, profile: Option.none(), enabled: true }, () => Effect.void).pipe(Effect.scoped, Effect.flip);
      expect(opened).toEqual([target]);
      expect(error._tag === "ConnectionBlockedError" || error._tag === "ConnectionTransientError").toBe(true);
    }),
  );

  it.effect("reads the session's path through the socket's own penPath method (mobile PenSocket is a class)", () =>
    Effect.gen(function* () {
      const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
      const host = makeHostDouble();
      // penPath is a prototype method that reads the socket's own state, as apps/mobile PenSocket.penPath does: a
      // driver that calls it without its socket gets a TypeError, which reads as an unknown path (null).
      class PathReportingSocket {
        private readonly inner: typeof host.socket;
        constructor(inner: typeof host.socket) { this.inner = inner; }
        get readyState() { return this.inner.readyState; }
        addEventListener(...args: Parameters<typeof host.socket.addEventListener>) { this.inner.addEventListener(...args); }
        removeEventListener(...args: Parameters<typeof host.socket.removeEventListener>) { this.inner.removeEventListener(...args); }
        send(...args: Parameters<typeof host.socket.send>) { this.inner.send(...args); }
        close(...args: Parameters<typeof host.socket.close>) { this.inner.close(...args); }
        penPath(): Promise<ClientCapabilities.Goat2PenPath | null> {
          return Promise.resolve(this.readyState === 1 ? "relay" : null);
        }
      }
      const driver = yield* driverWith(() => Effect.die("v1 resolver must not run")).pipe(
        Effect.provide(Layer.succeed(ClientCapabilities.Goat2PenSocket, { open: () => new PathReportingSocket(host.socket) })),
      );
      yield* Effect.scoped(Effect.gen(function* () {
        const lease = yield* driver.connect({ target, profile: Option.none(), enabled: true }, () => Effect.void);
        yield* lease.session.initialConfig;
        expect(lease.penPath).toBeDefined();
        expect(yield* lease.penPath!).toBe("relay");
      }));
    }),
  );
});

describe("a cookie tab whose own server refuses its socket", () => {
  it.effect(
    "a cookie primary whose socket fails and whose server says the session ended fails blocked for authentication at the server, after one read of its own base URL (#3473, access)",
    () =>
      Effect.gen(function* () {
        const server = answering(true);
        const { driver, descriptorReads } = refusedSocket({ sessionEnded: server.sessionEnded });
        const error = yield* (yield* driver)
          .connect(studioEntry, () => Effect.void)
          .pipe(Effect.scoped, Effect.flip);
        expect(error).toMatchObject({
          _tag: "ConnectionBlockedError",
          reason: "authentication",
          hop: "server",
          via: "direct",
          sessionEnded: true,
          detail: "This browser is no longer signed in to Mac Studio.",
        });
        expect(server.reads).toEqual(["http://127.0.0.1:3773"]);
        // The identity check: one descriptor read of the same server.
        expect(descriptorReads.map((url) => new URL(url).pathname)).toEqual([
          "/.well-known/goat/environment",
        ]);
      }),
  );

  it.effect(
    "a session read with no answer after 2.5 s leaves the transport failure and is interrupted (#3473, bound)",
    () =>
      Effect.gen(function* () {
        const started = yield* Deferred.make<void>();
        let interrupted = false;
        const { driver } = refusedSocket({
          sessionEnded: () =>
            Deferred.succeed(started, undefined).pipe(
              Effect.andThen(Effect.never),
              Effect.onInterrupt(() =>
                Effect.sync(() => {
                  interrupted = true;
                }),
              ),
            ),
        });
        const attempt = yield* (yield* driver)
          .connect(studioEntry, () => Effect.void)
          .pipe(Effect.scoped, Effect.flip, Effect.forkChild);
        const first = yield* Effect.raceFirst(
          Deferred.await(started).pipe(Effect.as("read started")),
          Fiber.await(attempt).pipe(Effect.as("attempt ended without a read")),
        );
        expect(first).toBe("read started");
        yield* TestClock.adjust("2499 millis");
        expect(attempt.pollUnsafe()).toBeUndefined();
        yield* TestClock.adjust("1 millis");
        expect(yield* Fiber.join(attempt)).toBe(droppedSocket);
        expect(interrupted).toBe(true);
      }),
  );

  it.effect("superseding an attempt interrupts its in-flight session read (#3499, guard)", () =>
    Effect.gen(function* () {
      const started = yield* Deferred.make<void>();
      const interrupted = yield* Deferred.make<void>();
      const { driver } = refusedSocket({
        sessionEnded: () =>
          Deferred.succeed(started, undefined).pipe(
            Effect.andThen(Effect.never),
            Effect.onInterrupt(() => Deferred.succeed(interrupted, undefined)),
          ),
      });
      const attempt = yield* (yield* driver)
        .connect(studioEntry, () => Effect.void)
        .pipe(Effect.scoped, Effect.forkChild);
      const first = yield* Effect.raceFirst(
        Deferred.await(started).pipe(Effect.as("read started")),
        Fiber.await(attempt).pipe(Effect.as("attempt ended without a read")),
      );
      expect(first).toBe("read started");
      yield* Fiber.interrupt(attempt);
      expect(yield* Deferred.isDone(interrupted)).toBe(true);
    }),
  );

  it.effect(
    "a server at this origin with another environment id leaves transport (#3473, guard)",
    () =>
      Effect.gen(function* () {
        const server = answering(true);
        const { driver } = refusedSocket({
          sessionEnded: server.sessionEnded,
          answeringId: "another-goat-on-this-port",
        });
        const error = yield* (yield* driver)
          .connect(studioEntry, () => Effect.void)
          .pipe(Effect.scoped, Effect.flip);
        expect(error).toBe(droppedSocket);
      }),
  );

  const bearer = { _tag: "Bearer", token: "desktop" } as const;
  it.effect.each([
    ["the server says this browser is still signed in", { signedIn: true }, 1],
    [
      "the socket timed out",
      { failure: new ConnectionTransientError({ reason: "timeout", detail: "Timed out." }) },
      0,
    ],
    [
      "the desktop's primary signs in by bearer",
      { prepared: { ...cookieTab, httpAuthorization: bearer } },
      0,
    ],
    [
      "a saved remote",
      {
        prepared: {
          ...cookieTab,
          target: new BearerConnectionTarget({
            environmentId: STUDIO.environmentId,
            label: "Mac Studio",
            connectionId: "saved",
          }),
          httpAuthorization: bearer,
        },
      },
      0,
    ],
    ["a platform that cannot ask", { noMember: true }, 0],
    [
      "the socket goes to another server than the read",
      { prepared: { ...cookieTab, socketUrl: "ws://127.0.0.1:4000/ws" } },
      0,
    ],
  ] as const)(
    "a socket failure stays the transport failure when %s (#3473, guard)",
    ([_case, options, reads]) =>
      Effect.gen(function* () {
        // Every server here answers "ended" unless the row says otherwise, so only the guard holds.
        const server = answering(!("signedIn" in options));
        const { prepared, failure } = options as {
          readonly prepared?: PreparedConnection;
          readonly failure?: ConnectionTransientError;
        };
        const { driver } = refusedSocket({
          ...(prepared === undefined ? {} : { prepared }),
          ...(failure === undefined ? {} : { failure }),
          ...("noMember" in options ? {} : { sessionEnded: server.sessionEnded }),
        });
        const error = yield* (yield* driver)
          .connect(studioEntry, () => Effect.void)
          .pipe(Effect.scoped, Effect.flip);
        expect(error).toBe(failure ?? droppedSocket);
        expect(server.reads).toHaveLength(reads);
      }),
  );
});

describe("SSH driver routing", () => {
  it.effect("keeps retrying an unreachable direct route and names the hub's refusal", () =>
    Effect.gen(function* () {
      const refusal = hubProxyRefusal({ requiredScope: "hub:proxy" });
      const error = yield* Driver.connectOverRoutes(
        {
          ...entry,
          alternateRoutes: [
            {
              target: new HubProxyConnectionTarget({
                environmentId: target.environmentId,
                label: target.label,
                connectionId: "hub:fixture",
              }),
              profile: Option.none(),
            },
          ],
        },
        () => Effect.succeed("unchecked"),
        (route) =>
          route.target._tag === "HubProxyConnectionTarget"
            ? Effect.fail(refusal)
            : Effect.fail(
                new ConnectionTransientError({ reason: "endpoint-unavailable", detail: "Offline" }),
              ),
      ).pipe(Effect.flip);
      expect(error).toMatchObject({
        _tag: "ConnectionTransientError",
        reason: "endpoint-unavailable",
      });
      expect(error.detail).toContain(refusal.detail);
    }),
  );
  it.effect("stops a neutral attempt before trying a fallback route", () =>
    Effect.gen(function* () {
      const routes: string[] = [];
      const error = new ConnectionAttemptSuperseded({
        reason: "superseded",
        detail: "Newer disconnect.",
      });
      const result = yield* Driver.connectOverRoutes(
        {
          ...entry,
          alternateRoutes: [
            {
              target: new SshConnectionTarget({ ...target, connectionId: "ssh:fallback" }),
              profile: Option.none(),
            },
          ],
        },
        () => Effect.succeed("unchecked"),
        (route) => Effect.sync(() => routes.push(route.target._tag)).pipe(Effect.andThen(error)),
      ).pipe(Effect.flip);
      expect(result).toBe(error);
      expect(routes).toEqual(["SshConnectionTarget"]);
    }),
  );

  it.effect(
    "fences every answered and phase report to the actual route and forwards attempt context",
    () =>
      Effect.gen(function* () {
        const reports: Driver.ConnectionDriverProgress[] = [];
        const phase: DesktopSshPreparationProgress = {
          operationId: "flight",
          phase: "uploading",
          hostAnswered: true,
          remainingMs: 900_000,
        };
        const driver = yield* driverWith((_entry, answered, options) =>
          Effect.gen(function* () {
            expect(options?.attemptContext).toEqual({
              supervisorId: "owner",
              attemptId: 7,
              routeId: "ssh:fixture",
            });
            yield* answered!;
            yield* options!.onPreparationProgress!(phase);
            return prepared;
          }),
        );
        yield* driver.connect(
          entry,
          (progress) =>
            Effect.sync(() => {
              reports.push(progress);
            }),
          { supervisorId: "owner", attemptId: 7 },
        );
        expect(reports.filter((report) => report.stage === "preparing")).toEqual([
          { stage: "preparing", routeId: "ssh:fixture" },
          { stage: "preparing", routeId: "ssh:fixture", hostAnswered: true },
          { stage: "preparing", routeId: "ssh:fixture", sshPreparation: phase },
        ]);
        expect(
          reports.filter((report) => report.stage !== "preparing").map((report) => report.stage),
        ).toEqual(["opening", "synchronizing"]);
      }),
  );

  it.effect(
    "leaves a better SSH route unchecked and starts zero preparations during preflight",
    () =>
      Effect.gen(function* () {
        let ensures = 0;
        const driver = yield* driverWith(() =>
          Effect.sync(() => {
            ensures++;
            return prepared;
          }),
        );
        expect(yield* driver.checkRoute(entry, entry)).toBe("unchecked");
        expect(yield* driver.preflight(entry, entry)).toBe("unchecked");
        expect(ensures).toBe(0);
      }),
  );
});

describe("live host checks", () => {
  it.effect.each(["matching", "different", "unreachable"] as const)(
    "checks the session origin afresh without credentials (%s)",
    (reply) =>
      Effect.gen(function* () {
        const calls: { readonly url: string; readonly init: RequestInit }[] = [];
        const driver = yield* Driver.make.pipe(
          Effect.provide(
            Layer.mergeAll(
              Layer.mock(RemoteEnvironmentAuthorization)({
                rememberCheckedDescriptor: () => Effect.void,
              }),
              bearerOnly,
              Layer.mock(Resolver.ConnectionResolver)({}),
              Layer.mock(RpcSession.RpcSessionFactory)({}),
              RpcHttp.layerRemoteHttpClient((url, init) => {
                calls.push({ url: String(url), init: init ?? {} });
                return Promise.resolve(
                  reply === "unreachable"
                    ? new Response(null, { status: 503 })
                    : Response.json({
                        environmentId:
                          reply === "matching" ? target.environmentId : "another-environment",
                        label: "Fixture",
                        platform: { os: "linux", arch: "x64" },
                        serverVersion: "0.0.0-test",
                        orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
                        capabilities: {},
                      }),
                );
              }),
            ),
          ),
        );
        expect(
          yield* driver.checkHost({
            ...prepared,
            httpAuthorization: { _tag: "Bearer", token: "fixture-token" },
          }),
        ).toBe(reply === "matching" ? "answered" : "silent");
        expect(calls).toHaveLength(1);
        const request = calls[0]!;
        expect(request.url).toBe("http://127.0.0.1:1234/.well-known/goat/environment");
        expect(request.init.cache).toBe("no-store");
        expect(request.init.credentials).toBe("omit");
        const headers = new Headers(request.init.headers);
        expect(headers.has("authorization")).toBe(false);
        expect(headers.has("dpop")).toBe(false);
        expect(headers.has("cookie")).toBe(false);
      }),
  );
});

it.effect("identity mismatch -> no Authorization header sent, kept", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const requests: RequestInit[] = [];
      const bearer = {
        ...prepared,
        httpAuthorization: { _tag: "Bearer" as const, token: "fixture-token" },
      };
      const driver = yield* Driver.make.pipe(
        Effect.provide(
          Layer.mergeAll(
            Layer.mock(RemoteEnvironmentAuthorization)({
              rememberCheckedDescriptor: () => Effect.void,
            }),
            bearerOnly,
            Layer.mock(Resolver.ConnectionResolver)({ prepare: () => Effect.succeed(bearer) }),
            Layer.mock(RpcSession.RpcSessionFactory)({ connect: () => Effect.succeed(session) }),
            RpcHttp.layerRemoteHttpClient((_url, init) => {
              requests.push(init ?? {});
              return Promise.resolve(
                Response.json({
                  environmentId: "another-environment",
                  label: "Other",
                  platform: { os: "linux", arch: "x64" },
                  serverVersion: "0.0.0-test",
                  orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
                  capabilities: {},
                }),
              );
            }),
          ),
        ),
      );
      const lease = yield* driver.connect(entry, () => Effect.void);
      expect((yield* Effect.exit(lease.openProbeSocket))._tag).toBe("Failure");
      expect(requests).toHaveLength(1);
      expect(new Headers(requests[0]?.headers).has("authorization")).toBe(false);
    }),
  ),
);

it.effect("SSH lease opens a probe socket without re-preparing", () =>
  Effect.scoped(
    Effect.gen(function* () {
      let preparations = 0;
      const urls: string[] = [];
      const bearer = {
        ...prepared,
        socketUrl: `${prepared.socketUrl}?wsTicket=old`,
        httpAuthorization: { _tag: "Bearer" as const, token: "fixture-token" },
      };
      const config = { environment: { capabilities: { connectionProbe: true } } } as ServerConfig;
      const driver = yield* Driver.make.pipe(
        Effect.provide(
          Layer.mergeAll(
            Layer.mock(RemoteEnvironmentAuthorization)({
              rememberCheckedDescriptor: () => Effect.void,
            }),
            bearerOnly,
            Layer.mock(Resolver.ConnectionResolver)({
              prepare: () =>
                Effect.sync(() => {
                  preparations++;
                  return bearer;
                }),
            }),
            Layer.mock(RpcSession.RpcSessionFactory)({
              connect: () => Effect.succeed({ ...session, initialConfig: Effect.succeed(config) }),
              openProbe: (fresh) =>
                Effect.sync(() => {
                  urls.push(fresh.socketUrl);
                  return { probe: Effect.void, drainIo: Effect.void };
                }),
            }),
            RpcHttp.layerRemoteHttpClient((url) => {
              const address = String(url);
              return Promise.resolve(
                address.includes("websocket-ticket")
                  ? Response.json({ ticket: "fresh-ticket", expiresAt: "2026-10-19T01:00:00.000Z" })
                  : Response.json({
                      environmentId: target.environmentId,
                      label: "Fixture",
                      platform: { os: "linux", arch: "x64" },
                      serverVersion: "0.0.0-test",
                      orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
                      capabilities: {},
                    }),
              );
            }),
          ),
        ),
      );
      const lease = yield* driver.connect(entry, () => Effect.void);
      const probe = yield* lease.openProbeSocket;
      yield* probe.probe;
      expect(preparations).toBe(1);
      expect(urls).toEqual([`${prepared.socketUrl}?wsTicket=fresh-ticket`]);
    }),
  ),
);

it.effect("a silent route's network failure does not hide an answered route's refusal", () =>
  Effect.gen(function* () {
    const secondTarget = new SshConnectionTarget({
      environmentId: target.environmentId,
      label: target.label,
      connectionId: "ssh:fixture-second",
    });
    const twoRoutes: ConnectionCatalogEntry = {
      ...entry,
      alternateRoutes: [{ target: secondTarget, profile: Option.none() }],
    };
    const refused = new ConnectionBlockedError({
      reason: "authentication",
      hop: "server",
      detail: "Session token revoked.",
    });
    const attempted: Array<string> = [];
    const error = yield* Driver.connectOverRoutes(
      twoRoutes,
      (route) => Effect.succeed<Driver.RouteCheck>(route.target === target ? "answered" : "silent"),
      (route) => {
        attempted.push(route.target.label);
        return route.target === target
          ? Effect.fail(refused)
          : Effect.fail(
              new ConnectionTransientError({ reason: "transport", detail: "Timed out." }),
            );
      },
    ).pipe(Effect.scoped, Effect.flip);

    // A refusal does not retry, so the silent route still gets its chance to connect.
    expect(attempted).toHaveLength(2);
    expect(error).toBe(refused);
  }),
);
