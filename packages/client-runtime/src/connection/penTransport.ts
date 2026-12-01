import {
  asciiEncode,
  concatBytes,
  equalBytes,
  fromBase64Url,
} from "@goat/pen-protocol/client/bytes";
import { x25519PublicKey } from "@goat/pen-protocol/client/crypto";
import { Kind } from "@goat/pen-protocol/client/noise";
import { GOAT_SERVICE, servicePayload } from "@goat/pen-protocol/client/pairing";
import {
  makePenFetch,
  makePenFetchToSink,
  type PenFetch,
  type ResponseHead,
} from "@goat/pen-protocol/client/pen-fetch";
import {
  makePenWebSocketConstructor,
  type PenWebSocketLike,
} from "@goat/pen-protocol/client/pen-websocket";
import { openSession } from "@goat/pen-protocol/client/race";
import type { RelaySocketFactory } from "@goat/pen-protocol/client/relay-client";
import type { Clock, Random } from "@goat/pen-protocol/client/runtime";
import { openStream, type PenStream } from "@goat/pen-protocol/client/stream";
import * as Context from "effect/Context";
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { FetchHttpClient, type HttpClient } from "effect/http";
import * as Socket from "effect/socket/Socket";

import { layerRemoteHttpClient } from "../rpc/http.ts";

const PEN_URL_PATTERN = /^(?:http|ws):\/\/([a-z2-7]{26})\.pen(?:$|[/?#])/iu;
const VALID_HEADER_NAME = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/u;

export type PenSinkResponse = ResponseHead;

export interface PenResponseSink {
  readonly cap: number;
  write(bytes: Uint8Array): void | Promise<void>;
}

export class PenTransportConfigError extends Data.TaggedError("PenTransportConfigError")<{
  readonly message: string;
}> {}

export interface PenPeerRegistration {
  readonly nodeId: string;
  readonly serverNoisePub: string;
  readonly relays: ReadonlyArray<string>;
  readonly clientSecretKey: Uint8Array;
}

export interface PenTransportRegistryService {
  readonly registerPeer: (
    peer: PenPeerRegistration,
  ) => Effect.Effect<void, PenTransportConfigError>;
  readonly unregisterPeer: (nodeId: string) => Effect.Effect<void>;
  readonly setPeerBearerToken: (nodeId: string, token: string | null) => void;
  readonly getPeerBearerToken: (nodeId: string) => string | undefined;
  readonly markAuthRefused: (nodeId: string) => void;
  readonly isAuthRefused: (nodeId: string) => boolean;
  readonly clearAuthRefused: (nodeId: string) => void;
  readonly isPenUrl: (url: string) => boolean;
  readonly fetch: typeof globalThis.fetch;
  readonly fetchToSink: (
    url: string,
    init: RequestInit | undefined,
    sink: PenResponseSink,
  ) => Promise<PenSinkResponse>;
  readonly webSocketConstructor: Socket.WebSocketConstructor["Service"];
}

export class PenTransportRegistry extends Context.Service<
  PenTransportRegistry,
  PenTransportRegistryService
>()("@goat/client-runtime/connection/penTransport/PenTransportRegistry") {}

export interface PenTransportRegistryOptions {
  readonly relaySocketFactory: RelaySocketFactory;
  readonly baseFetch?: typeof globalThis.fetch;
  readonly baseWebSocketConstructor?: Socket.WebSocketConstructor["Service"];
  readonly clock?: Clock;
  readonly random?: Random;
  /** Optional stream opener override for deterministic tests. */
  readonly openPeerStream?: (peer: PenPeerRegistration) => Promise<PenStream>;
}

export function penOriginForNode(nodeId: string): {
  readonly httpBaseUrl: string;
  readonly wsBaseUrl: string;
} {
  const normalized = nodeId.toLowerCase();
  return {
    httpBaseUrl: `http://${normalized}.pen`,
    wsBaseUrl: `ws://${normalized}.pen`,
  };
}

export function penNodeIdFromUrl(url: string): string | null {
  const match = PEN_URL_PATTERN.exec(url);
  return match?.[1]?.toLowerCase() ?? null;
}

export function isPenUrl(url: string): boolean {
  return penNodeIdFromUrl(url) !== null;
}

export const defaultPenClock: Clock = {
  // @effect-diagnostics-next-line globalDate:off - Adapts wall time to pen-protocol's synchronous Clock interface.
  now: () => Date.now(),
  setTimer: (ms, fn) => {
    // @effect-diagnostics-next-line globalTimers:off - Adapts host timers to pen-protocol's synchronous Clock interface.
    const handle = setTimeout(fn, ms);
    return { cancel: () => clearTimeout(handle) };
  },
};

export const defaultPenRandom: Random = (length) => {
  const out = new Uint8Array(length);
  globalThis.crypto.getRandomValues(out);
  return out;
};

function defaultBaseWebSocketConstructor(
  url: string,
  options?: Socket.WebSocketConstructorOptions,
): Socket.WebSocketLike {
  if (typeof globalThis.WebSocket === "undefined") {
    throw new Error("Global WebSocket constructor is unavailable.");
  }
  if (options === undefined) {
    return new globalThis.WebSocket(url) as unknown as Socket.WebSocketLike;
  }
  if (typeof options === "string" || Array.isArray(options)) {
    return new globalThis.WebSocket(url, options) as unknown as Socket.WebSocketLike;
  }
  if (options.headers !== undefined) {
    throw new Error("Global WebSocket constructor does not support handshake headers.");
  }
  return new globalThis.WebSocket(url, options.protocols) as unknown as Socket.WebSocketLike;
}

function encodeExtraUpgradeHeaders(headers: Readonly<Record<string, string>>): Uint8Array {
  let lines = "";
  for (const [name, value] of Object.entries(headers)) {
    if (!VALID_HEADER_NAME.test(name)) {
      throw new TypeError(`Invalid WebSocket upgrade header name: ${name}`);
    }
    if (/[\r\n\0]/u.test(value)) {
      throw new TypeError(`Invalid WebSocket upgrade header value for ${name}`);
    }
    lines += `${name}: ${value}\r\n`;
  }
  return asciiEncode(lines);
}

/**
 * Injects additional HTTP/1.1 upgrade headers (such as `Authorization: Bearer ...`)
 * into the first write sent by `makePenWebSocketConstructor` before the terminating CRLF.
 */
function wrapStreamWithUpgradeHeaders(
  stream: PenStream,
  headers: Readonly<Record<string, string>>,
): PenStream {
  const extra = encodeExtraUpgradeHeaders(headers);
  if (extra.length === 0) return stream;
  let injected = false;
  return {
    write: (bytes) => {
      if (injected) return stream.write(bytes);
      injected = true;
      const endsWithHeaderTerminator =
        bytes.length >= 4 &&
        bytes[bytes.length - 4] === 0x0d &&
        bytes[bytes.length - 3] === 0x0a &&
        bytes[bytes.length - 2] === 0x0d &&
        bytes[bytes.length - 1] === 0x0a;
      if (!endsWithHeaderTerminator) {
        return stream.write(bytes);
      }
      const patched = concatBytes(
        bytes.subarray(0, bytes.length - 2),
        extra,
        Uint8Array.of(0x0d, 0x0a),
      );
      return stream.write(patched);
    },
    end: () => stream.end(),
    read: () => stream.read(),
    close: (code) => stream.close(code),
    closed: stream.closed,
    stats: () => stream.stats(),
  };
}

interface RegisteredPenPeer {
  readonly peer: PenPeerRegistration;
  readonly openPeerStream: () => Promise<PenStream>;
  readonly penFetch: PenFetch;
  readonly penFetchToSink: ReturnType<typeof makePenFetchToSink>;
  readonly penWebSocket: (
    url: string,
    protocols?: string | ReadonlyArray<string> | object,
  ) => PenWebSocketLike;
}

function samePeerRegistration(left: PenPeerRegistration, right: PenPeerRegistration): boolean {
  return (
    left.nodeId === right.nodeId &&
    left.serverNoisePub === right.serverNoisePub &&
    left.relays.length === right.relays.length &&
    left.relays.every((relay, index) => relay === right.relays[index]) &&
    equalBytes(left.clientSecretKey, right.clientSecretKey)
  );
}

type FetchInput = Parameters<typeof globalThis.fetch>[0];

function requestUrl(input: FetchInput): string {
  if (typeof input === "string") return input;
  if (input instanceof URL) return input.toString();
  return input.url;
}

export function makePenTransportRegistry(
  options: PenTransportRegistryOptions,
): PenTransportRegistryService {
  const clock = options.clock ?? defaultPenClock;
  const random = options.random ?? defaultPenRandom;
  const baseFetch = options.baseFetch ?? globalThis.fetch;
  const baseWebSocketConstructor =
    options.baseWebSocketConstructor ?? defaultBaseWebSocketConstructor;
  const peers = new Map<string, RegisteredPenPeer>();
  const bearerTokens = new Map<string, string>();
  const authRefused = new Set<string>();

  const registerPeer = (peer: PenPeerRegistration): Effect.Effect<void, PenTransportConfigError> =>
    Effect.try({
      try: () => {
        const normalizedNodeId = peer.nodeId.toLowerCase();
        const normalizedPeer: PenPeerRegistration = {
          nodeId: normalizedNodeId,
          serverNoisePub: peer.serverNoisePub,
          relays: [...peer.relays],
          clientSecretKey: peer.clientSecretKey.slice(),
        };
        const existing = peers.get(normalizedNodeId);
        if (existing !== undefined && samePeerRegistration(existing.peer, normalizedPeer)) {
          return;
        }
        const serverNoisePubBytes = fromBase64Url(normalizedPeer.serverNoisePub);
        if (serverNoisePubBytes === null || serverNoisePubBytes.length !== 32) {
          throw new PenTransportConfigError({
            message: `Invalid Pen server Noise public key for ${normalizedNodeId}`,
          });
        }
        if (normalizedPeer.clientSecretKey.length !== 32) {
          throw new PenTransportConfigError({
            message: `Invalid Pen client secret key for ${normalizedNodeId}`,
          });
        }
        const localStatic = {
          privateKey: normalizedPeer.clientSecretKey,
          publicKey: x25519PublicKey(normalizedPeer.clientSecretKey),
        };
        const origin = penOriginForNode(normalizedNodeId).httpBaseUrl;
        const customOpenPeerStream = options.openPeerStream;
        const openPeerStream =
          customOpenPeerStream !== undefined
            ? () => customOpenPeerStream(normalizedPeer)
            : async () => {
                const opened = await openSession({
                  relays: normalizedPeer.relays,
                  nodeId: normalizedNodeId,
                  serverNoisePub: serverNoisePubBytes,
                  kind: Kind.Session,
                  payload: servicePayload(GOAT_SERVICE),
                  localStatic,
                  factory: options.relaySocketFactory,
                  clock,
                  random,
                });
                return openStream(opened.session);
              };
        peers.set(normalizedNodeId, {
          peer: normalizedPeer,
          openPeerStream,
          penFetch: makePenFetch({ origin, openStream: openPeerStream, clock }),
          penFetchToSink: makePenFetchToSink({ origin, openStream: openPeerStream, clock }),
          penWebSocket: makePenWebSocketConstructor({
            origin,
            openStream: openPeerStream,
            clock,
            random,
          }),
        });
      },
      catch: (cause) =>
        cause instanceof PenTransportConfigError
          ? cause
          : new PenTransportConfigError({
              message: cause instanceof Error ? cause.message : String(cause),
            }),
    });

  const unregisterPeer = (nodeId: string): Effect.Effect<void> =>
    Effect.sync(() => {
      const normalized = nodeId.toLowerCase();
      peers.delete(normalized);
      bearerTokens.delete(normalized);
      authRefused.delete(normalized);
    });

  const setPeerBearerToken = (nodeId: string, token: string | null): void => {
    const normalized = nodeId.toLowerCase();
    if (token === null) bearerTokens.delete(normalized);
    else bearerTokens.set(normalized, token);
  };

  const getPeerBearerToken = (nodeId: string): string | undefined =>
    bearerTokens.get(nodeId.toLowerCase());

  const markAuthRefused = (nodeId: string): void => {
    authRefused.add(nodeId.toLowerCase());
  };

  const isAuthRefused = (nodeId: string): boolean => authRefused.has(nodeId.toLowerCase());

  const clearAuthRefused = (nodeId: string): void => {
    authRefused.delete(nodeId.toLowerCase());
  };

  const penFetchDispatcher: typeof globalThis.fetch = ((input: FetchInput, init?: RequestInit) => {
    const url = requestUrl(input);
    const nodeId = penNodeIdFromUrl(url);
    if (nodeId === null) {
      return baseFetch(input, init);
    }
    const peer = peers.get(nodeId);
    if (peer === undefined) {
      return Promise.reject(new Error(`Pen peer ${nodeId} is not registered.`));
    }
    return peer.penFetch(input, init);
  }) as typeof globalThis.fetch;

  const fetchToSink: PenTransportRegistryService["fetchToSink"] = async (url, init, sink) => {
    const nodeId = penNodeIdFromUrl(url);
    if (nodeId === null) {
      throw new TypeError(`URL is not a Pen origin: ${url}`);
    }
    const peer = peers.get(nodeId);
    if (peer === undefined) {
      throw new Error(`Pen peer ${nodeId} is not registered.`);
    }
    return peer.penFetchToSink(url, init, sink);
  };

  const webSocketConstructor: Socket.WebSocketConstructor["Service"] = (url, wsOptions) => {
    const nodeId = penNodeIdFromUrl(url);
    if (nodeId === null) {
      return baseWebSocketConstructor(url, wsOptions);
    }
    const peer = peers.get(nodeId);
    if (peer === undefined) {
      throw new Error(`Pen peer ${nodeId} is not registered.`);
    }
    let protocols: string | Array<string> | undefined;
    let headers: Readonly<Record<string, string>> | undefined;
    if (typeof wsOptions === "string" || Array.isArray(wsOptions)) {
      protocols = wsOptions;
    } else if (wsOptions !== undefined) {
      protocols = wsOptions.protocols;
      headers = wsOptions.headers;
    }
    if (headers !== undefined && Object.keys(headers).length > 0) {
      const origin = penOriginForNode(nodeId).httpBaseUrl;
      const ctor = makePenWebSocketConstructor({
        origin,
        openStream: async () => wrapStreamWithUpgradeHeaders(await peer.openPeerStream(), headers),
        clock,
        random,
      });
      return ctor(url, protocols) as unknown as Socket.WebSocketLike;
    }
    return peer.penWebSocket(url, protocols) as unknown as Socket.WebSocketLike;
  };

  return PenTransportRegistry.of({
    registerPeer,
    unregisterPeer,
    setPeerBearerToken,
    getPeerBearerToken,
    markAuthRefused,
    isAuthRefused,
    clearAuthRefused,
    isPenUrl,
    fetch: penFetchDispatcher,
    fetchToSink,
    webSocketConstructor,
  });
}

export function layerPenTransportRegistryFromService(
  service: PenTransportRegistryService,
): Layer.Layer<PenTransportRegistry | HttpClient.HttpClient | Socket.WebSocketConstructor> {
  return Layer.mergeAll(
    Layer.succeed(PenTransportRegistry, service),
    Layer.succeed(FetchHttpClient.Fetch, service.fetch),
    layerRemoteHttpClient(service.fetch),
    Layer.succeed(Socket.WebSocketConstructor, service.webSocketConstructor),
  );
}

export function layerPenTransportRegistry(
  options: PenTransportRegistryOptions,
): Layer.Layer<PenTransportRegistry | HttpClient.HttpClient | Socket.WebSocketConstructor> {
  return layerPenTransportRegistryFromService(makePenTransportRegistry(options));
}
