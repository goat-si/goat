import type { ConnectionTarget, Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import type { EnvironmentId } from "@goat/contracts";
import type * as PenModule from "@goat/mobile-pen-native";
import * as Option from "effect/Option";

import { allowedPenRelays, loadPenRelays } from "./penRelays";

export const PEN_HTTP_HOST = "pen.invalid";
export const PEN_HTTP_SERVICE = "goat2";
const DEFAULT_PEN_HTTP_TIMEOUT_MS = 60_000;
const PEN_MEDIA_CACHE_DIRECTORY = "goat-pen-media-cache";
const PEN_HTTP_TUNNEL_DISABLED_ERROR = "Pen HTTP tunnel is not enabled for this host yet.";

let penHttpTunnelEnabledOverride: boolean | null = null;

/**
 * Split-lane switch (AGENTS.md): stays off by default until the host phone router serves
 * HTTP attachment/asset/voice routes alongside `/ws`, or `EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL=1`
 * is explicitly enabled.
 */
export function isPenHttpTunnelEnabled(): boolean {
  if (penHttpTunnelEnabledOverride !== null) return penHttpTunnelEnabledOverride;
  return process.env.EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL === "1";
}

export function setPenHttpTunnelEnabled(enabled: boolean | null): void {
  penHttpTunnelEnabledOverride = enabled;
}

function assertPenHttpTunnelEnabled(): void {
  if (!isPenHttpTunnelEnabled()) {
    throw new Error(PEN_HTTP_TUNNEL_DISABLED_ERROR);
  }
}

const FORBIDDEN_TUNNEL_HEADERS = new Set([
  "host",
  "transfer-encoding",
  "content-length",
  "connection",
  "upgrade",
  "proxy-connection",
  "te",
]);

let requestSequence = 0;
const requestPrefix = `pen-http-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;

function nextRequestId(): string {
  return `${requestPrefix}-${++requestSequence}`;
}

export function isPenTarget(
  target: ConnectionTarget | null | undefined,
): target is Goat2PenConnectionTarget {
  return target?._tag === "Goat2PenConnectionTarget";
}

export function isPenHttpUrl(url: string): boolean {
  try {
    const parsed = new URL(url);
    return (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      parsed.hostname.toLowerCase() === PEN_HTTP_HOST
    );
  } catch {
    return false;
  }
}

export function extractPenRequestPath(urlOrPath: string): string {
  if (urlOrPath.startsWith("/")) {
    if (urlOrPath.startsWith("//") || /[\r\n\0]/.test(urlOrPath)) {
      throw new TypeError("Invalid Pen HTTP request path.");
    }
    return urlOrPath;
  }
  const parsed = new URL(urlOrPath);
  if (parsed.hostname.toLowerCase() !== PEN_HTTP_HOST) {
    throw new TypeError(`Expected a ${PEN_HTTP_HOST} URL.`);
  }
  const path = `${parsed.pathname || "/"}${parsed.search}`;
  if (!path.startsWith("/") || path.startsWith("//") || /[\r\n\0]/.test(path)) {
    throw new TypeError("Invalid Pen HTTP request path.");
  }
  return path;
}

function createAbortError(): Error {
  const error = new Error("Request aborted.");
  error.name = "AbortError";
  return error;
}

function throwIfAborted(signal?: AbortSignal): void {
  if (signal?.aborted) {
    throw createAbortError();
  }
}

function extractForwardableHeaders(headers?: HeadersInit | Record<string, string>): Record<string, string> | undefined {
  if (!headers) return undefined;
  const result: Record<string, string> = {};
  const add = (key: string, value: string) => {
    if (FORBIDDEN_TUNNEL_HEADERS.has(key.toLowerCase())) return;
    result[key] = value;
  };
  if (headers instanceof Headers) {
    headers.forEach((value, key) => add(key, value));
  } else if (Array.isArray(headers)) {
    for (const [key, value] of headers) add(key, value);
  } else {
    for (const [key, value] of Object.entries(headers)) {
      if (typeof value === "string") add(key, value);
    }
  }
  return Object.keys(result).length > 0 ? result : undefined;
}

function uint8ArrayToBase64(bytes: Uint8Array): string {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let output = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i] ?? 0;
    const b = i + 1 < bytes.length ? (bytes[i + 1] ?? 0) : 0;
    const c = i + 2 < bytes.length ? (bytes[i + 2] ?? 0) : 0;
    const triplet = (a << 16) | (b << 8) | c;
    output += alphabet[(triplet >> 18) & 63];
    output += alphabet[(triplet >> 12) & 63];
    output += i + 1 < bytes.length ? alphabet[(triplet >> 6) & 63] : "=";
    output += i + 2 < bytes.length ? alphabet[triplet & 63] : "=";
  }
  return output;
}

/**
 * Resolves the active Goat2PenConnectionTarget for a given environment, or falls back to the
 * currently connected Pen environment when a caller only holds a `http://pen.invalid/...` URL.
 */
export async function resolvePenTarget(
  environmentId?: EnvironmentId | null,
): Promise<Goat2PenConnectionTarget | null> {
  const [{ appAtomRegistry }, { environmentSession }] = await Promise.all([
    import("../state/atom-registry"),
    import("../state/session"),
  ]);
  if (environmentId != null) {
    const prepared = appAtomRegistry.get(
      environmentSession.preparedConnectionValueAtom(environmentId),
    );
    if (Option.isSome(prepared) && isPenTarget(prepared.value.target)) {
      return prepared.value.target;
    }
    return null;
  }
  const { environmentPresentations } = await import("../state/presentation");
  const presentations = appAtomRegistry.get(environmentPresentations.presentationsAtom);
  const connectedTargets: Array<Goat2PenConnectionTarget> = [];
  const allTargets: Array<Goat2PenConnectionTarget> = [];
  for (const [candidateId, presentation] of presentations) {
    const prepared = appAtomRegistry.get(
      environmentSession.preparedConnectionValueAtom(candidateId),
    );
    if (!Option.isSome(prepared) || !isPenTarget(prepared.value.target)) continue;
    allTargets.push(prepared.value.target);
    if (presentation.connection.phase === "connected") {
      connectedTargets.push(prepared.value.target);
    }
  }
  if (connectedTargets.length === 1) return connectedTargets[0] ?? null;
  if (connectedTargets.length === 0 && allTargets.length === 1) return allTargets[0] ?? null;
  return null;
}

async function loadPenNodeOptions(
  target: Goat2PenConnectionTarget,
  timeoutMs: number,
  signal?: AbortSignal,
): Promise<{ readonly Pen: typeof PenModule; readonly node: PenModule.NodeOptions }> {
  assertPenHttpTunnelEnabled();
  throwIfAborted(signal);
  const [secureStore, Pen, allowed] = await Promise.all([
    import("expo-secure-store"),
    import("@goat/mobile-pen-native"),
    loadPenRelays(),
  ]);
  throwIfAborted(signal);
  const noiseKey = await secureStore.getItemAsync(target.phoneKeyRef);
  throwIfAborted(signal);
  if (noiseKey === null) {
    throw new Error("Phone Pen identity is unavailable.");
  }
  const relays = allowedPenRelays(allowed, target.relays);
  return {
    Pen,
    node: {
      noiseKey,
      requestId: nextRequestId(),
      nodeId: target.nodeId,
      noisePub: target.noisePub,
      relays,
      service: PEN_HTTP_SERVICE,
      timeoutMs: Math.min(120_000, Math.max(1, Math.trunc(timeoutMs))),
    },
  };
}

async function runWithPenCancellation<T>(
  Pen: typeof PenModule,
  requestId: string,
  signal: AbortSignal | undefined,
  run: () => Promise<T>,
): Promise<T> {
  throwIfAborted(signal);
  const onAbort = () => {
    void Pen.cancelOpen(requestId).catch(() => undefined);
  };
  signal?.addEventListener("abort", onAbort, { once: true });
  try {
    const result = await run();
    throwIfAborted(signal);
    return result;
  } finally {
    signal?.removeEventListener("abort", onAbort);
  }
}

export async function fetchPenToSink(input: {
  readonly target: Goat2PenConnectionTarget;
  readonly path: string;
  readonly sinkPath: string;
  readonly method?: PenModule.HttpFetchMethod;
  readonly headers?: Record<string, string>;
  readonly maxBytes?: number;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
}): Promise<PenModule.FetchToSinkResult> {
  const path = extractPenRequestPath(input.path);
  const { Pen, node } = await loadPenNodeOptions(
    input.target,
    input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
    input.signal,
  );
  const headers = extractForwardableHeaders(input.headers);
  return runWithPenCancellation(Pen, node.requestId, input.signal, () =>
    Pen.fetchToSink({
      ...node,
      method: input.method ?? "GET",
      path,
      sinkPath: input.sinkPath,
      ...(headers !== undefined ? { headers } : {}),
      ...(input.maxBytes !== undefined ? { maxBytes: input.maxBytes } : {}),
    }),
  );
}

export async function uploadPenFile(input: {
  readonly target: Goat2PenConnectionTarget;
  readonly path: string;
  readonly sourcePath: string;
  readonly method?: PenModule.HttpUploadMethod;
  readonly headers?: Record<string, string>;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
}): Promise<PenModule.UploadResult> {
  const path = extractPenRequestPath(input.path);
  const { Pen, node } = await loadPenNodeOptions(
    input.target,
    input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
    input.signal,
  );
  const headers = extractForwardableHeaders(input.headers);
  return runWithPenCancellation(Pen, node.requestId, input.signal, () =>
    Pen.upload({
      ...node,
      method: input.method ?? "POST",
      path,
      sourcePath: input.sourcePath,
      ...(headers !== undefined ? { headers } : {}),
    }),
  );
}

export async function uploadPenBody(input: {
  readonly target: Goat2PenConnectionTarget;
  readonly path: string;
  readonly bodyText?: string;
  readonly bodyBase64?: string;
  readonly method?: PenModule.HttpUploadMethod;
  readonly headers?: Record<string, string>;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
}): Promise<PenModule.UploadResult> {
  const path = extractPenRequestPath(input.path);
  const { Pen, node } = await loadPenNodeOptions(
    input.target,
    input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
    input.signal,
  );
  const headers = extractForwardableHeaders(input.headers);
  return runWithPenCancellation(Pen, node.requestId, input.signal, () =>
    Pen.upload({
      ...node,
      method: input.method ?? "POST",
      path,
      ...(input.bodyText !== undefined ? { bodyText: input.bodyText } : {}),
      ...(input.bodyBase64 !== undefined ? { bodyBase64: input.bodyBase64 } : {}),
      ...(headers !== undefined ? { headers } : {}),
    }),
  );
}

function stableHashHex(value: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    h1 = Math.imul(h1 ^ code, 0x01000193);
    h2 = Math.imul(h2 ^ (code + i), 0x85ebca6b);
  }
  return `${(h1 >>> 0).toString(16).padStart(8, "0")}${(h2 >>> 0).toString(16).padStart(8, "0")}`;
}

function safeExtensionFromPath(path: string): string {
  const withoutQuery = path.split(/[?#]/, 1)[0] ?? "";
  const match = /\.[a-z0-9]{1,8}$/i.exec(withoutQuery);
  return match ? match[0].toLowerCase() : "";
}

function canonicalAssetCachePath(path: string): string {
  try {
    const parsed = new URL(path, `http://${PEN_HTTP_HOST}`);
    parsed.searchParams.delete("token");
    parsed.searchParams.delete("auth");
    return `${parsed.pathname}${parsed.search}`;
  } catch {
    return path;
  }
}

function awaitWithSignal<T>(promise: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(createAbortError());
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(createAbortError());
    signal.addEventListener("abort", onAbort, { once: true });
    promise.then(
      (value) => {
        signal.removeEventListener("abort", onAbort);
        resolve(value);
      },
      (error) => {
        signal.removeEventListener("abort", onAbort);
        reject(error);
      },
    );
  });
}

const inFlightAssetFetches = new Map<string, Promise<string>>();

/**
 * Fetches a Pen-served asset (such as a markdown image or workspace media file) into the local
 * cache via `Pen.fetchToSink` and returns its local `file://` URI so native media views never
 * attempt to load `http://pen.invalid`.
 */
export async function fetchPenAssetToCache(input: {
  readonly target: Goat2PenConnectionTarget;
  readonly relativeUrl: string;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
}): Promise<string> {
  assertPenHttpTunnelEnabled();
  throwIfAborted(input.signal);
  const path = extractPenRequestPath(input.relativeUrl);
  const cacheKey = `${input.target.nodeId}:${canonicalAssetCachePath(path)}`;
  const existing = inFlightAssetFetches.get(cacheKey);
  if (existing !== undefined) return awaitWithSignal(existing, input.signal);

  const task = (async () => {
    const { Directory, File, Paths } = await import("expo-file-system");
    const cacheDir = new Directory(Paths.cache, PEN_MEDIA_CACHE_DIRECTORY);
    cacheDir.create({ idempotent: true, intermediates: true });
    const fileName = `${stableHashHex(cacheKey)}${safeExtensionFromPath(path)}`;
    const sinkFile = new File(cacheDir, fileName);
    if (sinkFile.exists) {
      return sinkFile.uri;
    }
    // Never bind the shared cache task to a single caller's AbortSignal.
    const result = await fetchPenToSink({
      target: input.target,
      path,
      sinkPath: sinkFile.uri,
      timeoutMs: input.timeoutMs,
    });
    if (result.status < 200 || result.status >= 300) {
      throw new Error(`Pen asset request failed (${result.status}).`);
    }
    return sinkFile.uri;
  })();

  inFlightAssetFetches.set(cacheKey, task);
  try {
    return await awaitWithSignal(task, input.signal);
  } finally {
    if (inFlightAssetFetches.get(cacheKey) === task) {
      inFlightAssetFetches.delete(cacheKey);
    }
  }
}

export async function penAwareFetch(
  input: RequestInfo | URL,
  init: RequestInit | undefined,
  fallbackFetch: (url: string, init?: RequestInit) => Promise<Response>,
  options?: {
    readonly target?: Goat2PenConnectionTarget;
    readonly environmentId?: EnvironmentId | null;
    readonly timeoutMs?: number;
  },
): Promise<Response> {
  const url =
    typeof input === "string"
      ? input
      : input instanceof URL
        ? input.toString()
        : input.url;

  if (!isPenHttpUrl(url)) {
    return fallbackFetch(url, init);
  }

  const target = options?.target ?? (await resolvePenTarget(options?.environmentId));
  if (target === null) {
    throw new Error("The Pen environment is not connected.");
  }

  const path = extractPenRequestPath(url);
  const method = (init?.method ?? "GET").toUpperCase();
  const headers = extractForwardableHeaders(init?.headers);
  const signal = init?.signal ?? undefined;

  if (method === "POST" || method === "PUT" || method === "PATCH") {
    let bodyText: string | undefined;
    let bodyBase64: string | undefined;
    const rawBody = init?.body;
    if (typeof rawBody === "string") {
      bodyText = rawBody;
    } else if (rawBody instanceof Uint8Array) {
      bodyBase64 = uint8ArrayToBase64(rawBody);
    } else if (rawBody instanceof ArrayBuffer) {
      bodyBase64 = uint8ArrayToBase64(new Uint8Array(rawBody));
    } else if (rawBody !== undefined && rawBody !== null && ArrayBuffer.isView(rawBody)) {
      bodyBase64 = uint8ArrayToBase64(
        new Uint8Array(rawBody.buffer, rawBody.byteOffset, rawBody.byteLength),
      );
    } else if (rawBody !== undefined && rawBody !== null) {
      throw new TypeError("Unsupported Pen HTTP request body type.");
    }
    const result = await uploadPenBody({
      target,
      path,
      method,
      headers,
      bodyText,
      bodyBase64,
      timeoutMs: options?.timeoutMs,
      signal,
    });
    return new Response(result.body, {
      status: result.status,
      headers: result.headers,
    });
  }

  if (method !== "GET" && method !== "HEAD") {
    throw new Error(`Unsupported Pen HTTP method: ${method}`);
  }

  const { File, Paths } = await import("expo-file-system");
  const tempFile = new File(Paths.cache, `pen-http-resp-${nextRequestId()}`);
  try {
    const result = await fetchPenToSink({
      target,
      path,
      sinkPath: tempFile.uri,
      method,
      headers,
      timeoutMs: options?.timeoutMs,
      signal,
    });
    if (method === "HEAD" || result.status < 200 || result.status >= 300) {
      return new Response(null, {
        status: result.status,
        headers: result.headers,
      });
    }
    const bytes = await tempFile.bytes();
    return new Response(bytes, {
      status: result.status,
      headers: result.headers,
    });
  } finally {
    try {
      if (tempFile.exists) tempFile.delete();
    } catch {
      // Best-effort temp cleanup.
    }
  }
}
