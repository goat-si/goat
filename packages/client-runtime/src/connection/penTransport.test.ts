import { EnvironmentId, ORCHESTRATION_PROTOCOL_VERSION } from "@goat/contracts";
import { describe, expect, it } from "@effect/vitest";
import { toBase64Url, utf8Encode } from "@goat/pen-protocol/client/bytes";
import { generateX25519 } from "@goat/pen-protocol/client/crypto";
import { websocketAccept } from "@goat/pen-protocol/client/http1";
import type { PenStream } from "@goat/pen-protocol/client/stream";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import type * as Socket from "effect/socket/Socket";

import {
  EMPTY_CONNECTION_CATALOG_DOCUMENT,
  decodeConnectionCatalogStorage,
  encodeConnectionCatalogStorage,
  registerConnectionInCatalog,
} from "../platform/storageDocument.ts";
import {
  PenConnectionCredential,
  PenConnectionProfile,
  PenConnectionRegistration,
} from "./catalog.ts";
import * as ConnectionDriver from "./driver.ts";
import { PenConnectionTarget, penClientConnectionId } from "./model.ts";
import {
  PenTransportConfigError,
  PenTransportRegistry,
  isPenUrl,
  layerPenTransportRegistry,
  makePenTransportRegistry,
  penNodeIdFromUrl,
  penOriginForNode,
} from "./penTransport.ts";
import * as ConnectionResolver from "./resolver.ts";
import { catalogEntry, makeDependencies } from "./resolver.testkit.ts";
import * as RpcSession from "../rpc/session.ts";

const NODE_ID = "abcdefghijklmnopqrstuvwxyz";
const ENVIRONMENT_ID = EnvironmentId.make("env-pen-1");
const CONNECTION_ID = penClientConnectionId(NODE_ID);

const deterministicRandom = (seed: number) => (length: number) => {
  const bytes = new Uint8Array(length);
  for (let i = 0; i < length; i += 1) bytes[i] = (seed + i * 17) & 0xff;
  return bytes;
};

function makeFakePenStream(respond: (requestText: string) => ReadonlyArray<Uint8Array>): {
  readonly stream: PenStream;
  readonly written: Array<string>;
} {
  const written: Array<string> = [];
  const chunks: Array<Uint8Array> = [];
  let pendingRequest = "";
  let responded = false;
  let eof = false;
  let closed = false;
  const waiters: Array<() => void> = [];
  let resolveClosed!: (code: number) => void;
  const closedPromise = new Promise<number>((resolve) => {
    resolveClosed = resolve;
  });
  const wake = () => {
    for (const fn of waiters.splice(0)) fn();
  };
  const isCompleteHttpRequest = (raw: string): boolean => {
    const headEnd = raw.indexOf("\r\n\r\n");
    if (headEnd === -1) return false;
    const head = raw.slice(0, headEnd);
    const body = raw.slice(headEnd + 4);
    const lengthMatch = /\r\ncontent-length:\s*(\d+)/iu.exec(head);
    const expectedBodyLength = lengthMatch?.[1] === undefined ? 0 : Number(lengthMatch[1]);
    return utf8Encode(body).length >= expectedBodyLength;
  };
  const stream: PenStream = {
    write: async (bytes) => {
      const text = new TextDecoder().decode(bytes);
      written.push(text);
      if (responded) return;
      pendingRequest += text;
      if (!isCompleteHttpRequest(pendingRequest)) return;
      responded = true;
      const fullRequest = pendingRequest;
      queueMicrotask(() => {
        const reply = respond(fullRequest);
        for (const piece of reply) chunks.push(piece);
        wake();
      });
    },
    end: () => {
      eof = true;
      wake();
    },
    read: async () => {
      for (;;) {
        const next = chunks.shift();
        if (next !== undefined) return next;
        if (eof || closed) return null;
        await new Promise<void>((resolve) => waiters.push(resolve));
      }
    },
    close: (code) => {
      if (closed) return;
      closed = true;
      resolveClosed(code);
      wake();
    },
    closed: closedPromise,
    stats: () => ({ buffered: 0, capacity: 0, uncredited: 0, inflight: 0 }),
  };
  return { stream, written };
}

function httpJsonResponse(status: number, body: unknown): Uint8Array {
  const json = JSON.stringify(body);
  const payload = utf8Encode(json);
  return utf8Encode(
    `HTTP/1.1 ${status} OK\r\nContent-Type: application/json\r\nContent-Length: ${payload.length}\r\nConnection: close\r\n\r\n${json}`,
  );
}

describe("PenTransportRegistry", () => {
  it("recognizes valid .pen HTTP and WebSocket origins", () => {
    expect(penOriginForNode(NODE_ID)).toEqual({
      httpBaseUrl: `http://${NODE_ID}.pen`,
      wsBaseUrl: `ws://${NODE_ID}.pen`,
    });
    expect(isPenUrl(`http://${NODE_ID}.pen/.well-known/goat/environment`)).toBe(true);
    expect(isPenUrl(`ws://${NODE_ID}.pen/ws?orchestrationProtocol=1001`)).toBe(true);
    expect(penNodeIdFromUrl(`HTTP://${NODE_ID.toUpperCase()}.pen/api/pen/client/session`)).toBe(
      NODE_ID,
    );
    expect(isPenUrl(`https://${NODE_ID}.pen/`)).toBe(false);
    expect(isPenUrl(`wss://${NODE_ID}.pen/ws`)).toBe(false);
    expect(isPenUrl("http://short.pen/")).toBe(false);
    expect(isPenUrl("https://example.com/api")).toBe(false);
  });

  it.effect(
    "dispatches .pen fetch/fetchToSink over PenStream and passes non-.pen URLs through",
    () =>
      Effect.gen(function* () {
        const serverKeys = generateX25519(deterministicRandom(1));
        const clientKeys = generateX25519(deterministicRandom(2));
        const passthroughUrls: Array<string> = [];
        const penRequests: Array<string> = [];

        const registry = makePenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused in mocked stream test");
          },
          baseFetch: (async (input: RequestInfo | URL) => {
            passthroughUrls.push(String(input));
            return new Response(JSON.stringify({ ok: "base" }), {
              status: 200,
              headers: { "content-type": "application/json" },
            });
          }) as typeof fetch,
          openPeerStream: async () => {
            const fake = makeFakePenStream((raw) => {
              penRequests.push(raw);
              if (raw.startsWith("GET /download ")) {
                const payload = utf8Encode("hello-pen-stream");
                return [
                  utf8Encode(
                    `HTTP/1.1 200 OK\r\nContent-Length: ${payload.length}\r\nConnection: close\r\n\r\n`,
                  ),
                  payload,
                ];
              }
              return [httpJsonResponse(200, { via: "pen" })];
            });
            return fake.stream;
          },
        });

        yield* registry.registerPeer({
          nodeId: NODE_ID,
          serverNoisePub: toBase64Url(serverKeys.publicKey),
          relays: ["wss://pen-relay.pos090001.workers.dev"],
          clientSecretKey: clientKeys.privateKey,
        });

        const directResp = yield* Effect.promise(() => registry.fetch("https://example.com/ping"));
        expect(passthroughUrls).toEqual(["https://example.com/ping"]);
        expect(yield* Effect.promise(() => directResp.json())).toEqual({ ok: "base" });

        const penResp = yield* Effect.promise(() =>
          registry.fetch(`http://${NODE_ID}.pen/api/test`, { method: "GET" }),
        );
        expect(penResp.status).toBe(200);
        expect(yield* Effect.promise(() => penResp.json())).toEqual({ via: "pen" });

        const sinkChunks: Array<Uint8Array> = [];
        const sinkHead = yield* Effect.promise(() =>
          registry.fetchToSink(`http://${NODE_ID}.pen/download`, undefined, {
            cap: 1024,
            write: (chunk) => {
              sinkChunks.push(chunk.slice());
            },
          }),
        );
        expect(sinkHead.status).toBe(200);
        expect(new TextDecoder().decode(Buffer.concat(sinkChunks))).toBe("hello-pen-stream");
        expect(penRequests.length).toBe(2);
      }),
  );

  it.effect(
    "injects Authorization header into Pen WebSocket upgrade requests and passes non-.pen WS through",
    () =>
      Effect.gen(function* () {
        const serverKeys = generateX25519(deterministicRandom(3));
        const clientKeys = generateX25519(deterministicRandom(4));
        const passthroughWs: Array<string> = [];
        const upgradeRequests: Array<string> = [];

        const registry = makePenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused");
          },
          random: deterministicRandom(9),
          baseWebSocketConstructor: (url) => {
            passthroughWs.push(url);
            return {
              readyState: 1,
              addEventListener: () => undefined,
              removeEventListener: () => undefined,
              close: () => undefined,
              send: () => undefined,
            } satisfies Socket.WebSocketLike;
          },
          openPeerStream: async () => {
            const fake = makeFakePenStream((raw) => {
              if (raw.startsWith("GET /ws")) {
                upgradeRequests.push(raw);
                const keyMatch = /Sec-WebSocket-Key: ([^\r\n]+)/i.exec(raw);
                const accept = websocketAccept(keyMatch?.[1] ?? "");
                return [
                  utf8Encode(
                    `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
                  ),
                ];
              }
              return [];
            });
            return fake.stream;
          },
        });

        yield* registry.registerPeer({
          nodeId: NODE_ID,
          serverNoisePub: toBase64Url(serverKeys.publicKey),
          relays: ["wss://pen-relay.pos090001.workers.dev"],
          clientSecretKey: clientKeys.privateKey,
        });

        registry.webSocketConstructor("wss://example.com/ws");
        expect(passthroughWs).toEqual(["wss://example.com/ws"]);

        const opened = yield* Effect.promise(
          () =>
            new Promise<boolean>((resolve, reject) => {
              const ws = registry.webSocketConstructor(`ws://${NODE_ID}.pen/ws?frameParts=1`, {
                headers: { Authorization: "Bearer pen-session-token-123" },
              });
              ws.addEventListener("open", () => {
                ws.close(1000);
                resolve(true);
              });
              ws.addEventListener("error", () => reject(new Error("ws error")));
            }),
        );
        expect(opened).toBe(true);
        expect(upgradeRequests).toHaveLength(1);
        expect(upgradeRequests[0]).toContain("Authorization: Bearer pen-session-token-123\r\n");
        expect(upgradeRequests[0]).not.toContain("token=");
      }),
  );

  it.effect(
    "resolves PenConnectionTarget via ConnectionResolver and probes via ConnectionDriver.checkRoute",
    () =>
      Effect.gen(function* () {
        const serverKeys = generateX25519(deterministicRandom(5));
        const clientKeys = generateX25519(deterministicRandom(6));
        const serverNoisePub = toBase64Url(serverKeys.publicKey);
        const clientSecretKey = toBase64Url(clientKeys.privateKey);
        const clientPublicKey = toBase64Url(clientKeys.publicKey);

        const seenPaths: Array<string> = [];
        const penLayer = layerPenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused");
          },
          openPeerStream: async () => {
            const fake = makeFakePenStream((raw) => {
              const firstLine = raw.split("\r\n", 1)[0] ?? "";
              seenPaths.push(firstLine);
              if (firstLine.startsWith("POST /api/pen/client/session ")) {
                return [httpJsonResponse(200, { token: "pen-bearer-xyz" })];
              }
              if (firstLine.startsWith("GET /.well-known/goat/environment ")) {
                return [
                  httpJsonResponse(200, {
                    environmentId: ENVIRONMENT_ID,
                    label: "Pen Desk",
                    platform: { os: "darwin", arch: "arm64" },
                    serverVersion: "0.9.0",
                    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
                    capabilities: {},
                  }),
                ];
              }
              return [httpJsonResponse(404, { error: "not-found" })];
            });
            return fake.stream;
          },
        });

        const target = new PenConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "Pen Desk",
          connectionId: CONNECTION_ID,
        });
        const profile = new PenConnectionProfile({
          connectionId: CONNECTION_ID,
          environmentId: ENVIRONMENT_ID,
          label: "Pen Desk",
          nodeId: NODE_ID,
          serverNoisePub,
          relays: ["wss://pen-relay.pos090001.workers.dev"],
          deviceId: "device-pen-1",
        });
        const credential = new PenConnectionCredential({
          clientSecretKey,
          clientPublicKey,
          deviceId: "device-pen-1",
        });

        const baseDeps = yield* makeDependencies({
          profiles: [profile],
          credentials: [[CONNECTION_ID, credential]],
        });
        const fullLayer = Layer.mergeAll(
          ConnectionResolver.layer,
          ConnectionDriver.layer.pipe(
            Layer.provide(
              Layer.mergeAll(
                ConnectionResolver.layer,
                Layer.succeed(RpcSession.RpcSessionFactory, {
                  connect: () => Effect.die("unused"),
                  openProbe: () => Effect.die("unused"),
                }),
              ),
            ),
          ),
        ).pipe(Layer.provide(Layer.mergeAll(baseDeps, penLayer)), Layer.provideMerge(penLayer));

        const entry = catalogEntry(target, Option.some(profile));
        const { prepared, routeCheck, bearerToken } = yield* Effect.gen(function* () {
          const resolver = yield* ConnectionResolver.ConnectionResolver;
          const driver = yield* ConnectionDriver.ConnectionDriver;
          const penTransport = yield* PenTransportRegistry;
          const prepared = yield* resolver.prepare(entry);
          const routeCheck = yield* driver.checkRoute(entry, {
            target: entry.target,
            profile: entry.profile,
          });
          return {
            prepared,
            routeCheck,
            bearerToken: penTransport.getPeerBearerToken(NODE_ID),
          };
        }).pipe(Effect.provide(fullLayer));

        expect(prepared.httpBaseUrl).toBe(`http://${NODE_ID}.pen`);
        expect(prepared.socketUrl).toContain(`ws://${NODE_ID}.pen/ws?`);
        expect(prepared.socketUrl).toContain("orchestrationProtocol=");
        expect(prepared.socketUrl).not.toContain("token=");
        expect(prepared.socketHeaders).toEqual({ Authorization: "Bearer pen-bearer-xyz" });
        expect(prepared.httpAuthorization).toEqual({ _tag: "Bearer", token: "pen-bearer-xyz" });
        expect(bearerToken).toBe("pen-bearer-xyz");
        expect(routeCheck).toBe("answered");
        expect(seenPaths.some((line) => line.startsWith("POST /api/pen/client/session"))).toBe(
          true,
        );
        expect(seenPaths.some((line) => line.startsWith("GET /.well-known/goat/environment"))).toBe(
          true,
        );
      }),
  );

  it.effect(
    "round-trips Pen target, profile, and credential through ConnectionCatalogStorage",
    () =>
      Effect.gen(function* () {
        const target = new PenConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "Pen Desk",
          connectionId: CONNECTION_ID,
        });
        const profile = new PenConnectionProfile({
          connectionId: CONNECTION_ID,
          environmentId: ENVIRONMENT_ID,
          label: "Pen Desk",
          nodeId: NODE_ID,
          serverNoisePub: "B".repeat(43),
          relays: ["wss://pen-relay.pos090001.workers.dev"],
          deviceId: "device-pen-1",
        });
        const credential = new PenConnectionCredential({
          clientSecretKey: "C".repeat(43),
          clientPublicKey: "D".repeat(43),
          deviceId: "device-pen-1",
        });
        const doc = registerConnectionInCatalog(
          EMPTY_CONNECTION_CATALOG_DOCUMENT,
          new PenConnectionRegistration({ target, profile, credential }),
        );
        const raw = yield* encodeConnectionCatalogStorage(doc);
        const parsed = JSON.parse(raw) as Record<string, unknown>;
        // Legacy arrays stay free of Pen tags so older clients do not discard the catalog.
        expect(parsed["targets"]).toEqual([]);
        expect(parsed["profiles"]).toEqual([]);
        expect(parsed["credentials"]).toEqual([]);
        const decoded = yield* decodeConnectionCatalogStorage(raw);
        expect(decoded.targets).toEqual([target]);
        expect(decoded.profiles).toEqual([profile]);
        expect(decoded.credentials).toEqual([{ connectionId: CONNECTION_ID, credential }]);
      }),
  );

  it.effect(
    "fails with typed PenTransportConfigError on malformed serverNoisePub and maps cleanly in ConnectionResolver and ConnectionDriver",
    () =>
      Effect.gen(function* () {
        const clientKeys = generateX25519(deterministicRandom(13));
        const registry = makePenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused");
          },
        });

        const directError = yield* registry
          .registerPeer({
            nodeId: NODE_ID,
            serverNoisePub: "not-valid-base64url!!!",
            relays: ["wss://pen-relay.pos090001.workers.dev"],
            clientSecretKey: clientKeys.privateKey,
          })
          .pipe(Effect.flip);
        expect(directError).toBeInstanceOf(PenTransportConfigError);
        expect(directError._tag).toBe("PenTransportConfigError");
        expect(directError.message).toContain(NODE_ID);

        const target = new PenConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "Corrupted Pen Desk",
          connectionId: CONNECTION_ID,
        });
        const corruptedProfile = new PenConnectionProfile({
          connectionId: CONNECTION_ID,
          environmentId: ENVIRONMENT_ID,
          label: "Corrupted Pen Desk",
          nodeId: NODE_ID,
          serverNoisePub: "short",
          relays: ["wss://pen-relay.pos090001.workers.dev"],
          deviceId: "device-pen-corrupted",
        });
        const credential = new PenConnectionCredential({
          clientSecretKey: toBase64Url(clientKeys.privateKey),
          clientPublicKey: toBase64Url(clientKeys.publicKey),
          deviceId: "device-pen-corrupted",
        });

        const penLayer = layerPenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused");
          },
        });
        const baseDeps = yield* makeDependencies({
          profiles: [corruptedProfile],
          credentials: [[CONNECTION_ID, credential]],
        });
        const fullLayer = Layer.mergeAll(
          ConnectionResolver.layer,
          ConnectionDriver.layer.pipe(
            Layer.provide(
              Layer.mergeAll(
                ConnectionResolver.layer,
                Layer.succeed(RpcSession.RpcSessionFactory, {
                  connect: () => Effect.die("unused"),
                  openProbe: () => Effect.die("unused"),
                }),
              ),
            ),
          ),
        ).pipe(Layer.provide(Layer.mergeAll(baseDeps, penLayer)), Layer.provideMerge(penLayer));

        const entry = catalogEntry(target, Option.some(corruptedProfile));
        const { prepareError, routeCheck } = yield* Effect.gen(function* () {
          const resolver = yield* ConnectionResolver.ConnectionResolver;
          const driver = yield* ConnectionDriver.ConnectionDriver;
          const prepareError = yield* resolver.prepare(entry).pipe(Effect.flip);
          const routeCheck = yield* driver.checkRoute(entry, {
            target: entry.target,
            profile: entry.profile,
          });
          return { prepareError, routeCheck };
        }).pipe(Effect.provide(fullLayer));

        expect(prepareError).toMatchObject({
          _tag: "ConnectionBlockedError",
          reason: "configuration",
        });
        expect(prepareError.detail).toContain(NODE_ID);
        expect(routeCheck).toBe("silent");
      }),
  );

  it.effect(
    "marks Pen peer auth-refused on 401/403 from POST /api/pen/client/session and clears it on success",
    () =>
      Effect.gen(function* () {
        const serverKeys = generateX25519(deterministicRandom(21));
        const clientKeys = generateX25519(deterministicRandom(22));
        const serverNoisePub = toBase64Url(serverKeys.publicKey);
        const clientSecretKey = toBase64Url(clientKeys.privateKey);
        const clientPublicKey = toBase64Url(clientKeys.publicKey);

        let sessionStatus = 403;
        const penLayer = layerPenTransportRegistry({
          relaySocketFactory: () => {
            throw new Error("unused");
          },
          openPeerStream: async () => {
            const fake = makeFakePenStream((raw) => {
              const firstLine = raw.split("\r\n", 1)[0] ?? "";
              if (firstLine.startsWith("POST /api/pen/client/session ")) {
                return sessionStatus === 200
                  ? [httpJsonResponse(200, { token: "pen-bearer-healed" })]
                  : [httpJsonResponse(sessionStatus, { code: "forbidden" })];
              }
              if (firstLine.startsWith("GET /.well-known/goat/environment ")) {
                return [
                  httpJsonResponse(200, {
                    environmentId: ENVIRONMENT_ID,
                    label: "Pen Desk",
                    platform: { os: "darwin", arch: "arm64" },
                    serverVersion: "0.9.0",
                    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
                    capabilities: {},
                  }),
                ];
              }
              return [httpJsonResponse(404, { error: "not-found" })];
            });
            return fake.stream;
          },
        });

        const target = new PenConnectionTarget({
          environmentId: ENVIRONMENT_ID,
          label: "Pen Desk",
          connectionId: CONNECTION_ID,
        });
        const profile = new PenConnectionProfile({
          connectionId: CONNECTION_ID,
          environmentId: ENVIRONMENT_ID,
          label: "Pen Desk",
          nodeId: NODE_ID,
          serverNoisePub,
          relays: ["wss://pen-relay.pos090001.workers.dev"],
          deviceId: "device-pen-1",
        });
        const credential = new PenConnectionCredential({
          clientSecretKey,
          clientPublicKey,
          deviceId: "device-pen-1",
        });
        const baseDeps = yield* makeDependencies({
          profiles: [profile],
          credentials: [[CONNECTION_ID, credential]],
        });
        const fullLayer = ConnectionResolver.layer.pipe(
          Layer.provide(Layer.mergeAll(baseDeps, penLayer)),
          Layer.provideMerge(penLayer),
        );
        const entry = catalogEntry(target, Option.some(profile));

        yield* Effect.gen(function* () {
          const resolver = yield* ConnectionResolver.ConnectionResolver;
          const penTransport = yield* PenTransportRegistry;

          const err = yield* resolver.prepare(entry).pipe(Effect.flip);
          expect(err).toMatchObject({ _tag: "ConnectionBlockedError", reason: "authentication" });
          expect(penTransport.isAuthRefused(NODE_ID)).toBe(true);

          sessionStatus = 200;
          const prepared = yield* resolver.prepare(entry);
          expect(prepared.httpAuthorization).toEqual({
            _tag: "Bearer",
            token: "pen-bearer-healed",
          });
          expect(penTransport.isAuthRefused(NODE_ID)).toBe(false);
        }).pipe(Effect.provide(fullLayer));
      }),
  );
});
