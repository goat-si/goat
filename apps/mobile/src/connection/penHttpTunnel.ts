import type { ConnectionTarget, Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import type { EnvironmentId } from "@goat/contracts";
import type * as PenModule from "@goat/mobile-pen-native";
import * as Option from "effect/Option";

import { allowedPenRelays, loadPenRelays } from "./penRelays";

export const PEN_HTTP_HOST = "pen.invalid";
export const PEN_HTTP_SERVICE = "goat2";
/** Caps concurrent Pen HTTP tunnel streams to match `@goat/mobile-pen-native` `MAX_ACTIVE_SOCKETS`. */
export const MAX_PEN_HTTP_CONCURRENCY = 2;
const DEFAULT_PEN_HTTP_TIMEOUT_MS = 60_000;
const PEN_MEDIA_CACHE_DIRECTORY = "goat-pen-media-cache";
const DEFAULT_MEDIA_CACHE_MAX_ENTRIES = 100;
const DEFAULT_MEDIA_CACHE_MAX_BYTES = 64 * 1024 * 1024;
const PEN_HTTP_TUNNEL_DISABLED_ERROR =
  "Direct file and voice transfers aren't available on this computer yet.";

let penHttpTunnelEnabledOverride: boolean | null = null;

/**
 * Enabled by default now that the host phone router serves HTTP attachment, asset, and voice
 * routes alongside `/ws`. Can still be disabled via `EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL=0`
 * or `setPenHttpTunnelEnabled(false)`.
 */
export function isPenHttpTunnelEnabled(): boolean {
  if (penHttpTunnelEnabledOverride !== null) return penHttpTunnelEnabledOverride;
  return process.env.EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL !== "0";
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
  "origin",
  "cookie",
  "transfer-encoding",
  "content-length",
  "connection",
  "upgrade",
  "proxy-connection",
  "te",
]);

interface PenHttpSlotWaiter {
  readonly grant: () => void;
}

let activePenHttpStreams = 0;
const penHttpSlotQueue: Array<PenHttpSlotWaiter> = [];

function releasePenHttpSlot(): void {
  const next = penHttpSlotQueue.shift();
  if (next !== undefined) {
    next.grant();
    return;
  }
  activePenHttpStreams = Math.max(0, activePenHttpStreams - 1);
}

async function acquirePenHttpSlot(signal?: AbortSignal): Promise<void> {
  throwIfAborted(signal);
  if (activePenHttpStreams < MAX_PEN_HTTP_CONCURRENCY) {
    activePenHttpStreams += 1;
    return;
  }
  await new Promise<void>((resolve, reject) => {
    let settled = false;
    const waiter: PenHttpSlotWaiter = {
      grant: () => {
        if (settled) {
          releasePenHttpSlot();
          return;
        }
        settled = true;
        signal?.removeEventListener("abort", onAbort);
        if (signal?.aborted) {
          releasePenHttpSlot();
          reject(createAbortError());
          return;
        }
        resolve();
      },
    };
    const onAbort = () => {
      if (settled) return;
      settled = true;
      const idx = penHttpSlotQueue.indexOf(waiter);
      if (idx >= 0) penHttpSlotQueue.splice(idx, 1);
      reject(createAbortError());
    };
    penHttpSlotQueue.push(waiter);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function withPenHttpConcurrencySlot<T>(
  signal: AbortSignal | undefined,
  run: () => Promise<T>,
): Promise<T> {
  await acquirePenHttpSlot(signal);
  try {
    return await run();
  } finally {
    releasePenHttpSlot();
  }
}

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
      throw new TypeError("Invalid request path.");
    }
    return urlOrPath;
  }
  const parsed = new URL(urlOrPath);
  if (parsed.hostname.toLowerCase() !== PEN_HTTP_HOST) {
    throw new TypeError(`Expected a ${PEN_HTTP_HOST} URL.`);
  }
  const path = `${parsed.pathname || "/"}${parsed.search}`;
  if (!path.startsWith("/") || path.startsWith("//") || /[\r\n\0]/.test(path)) {
    throw new TypeError("Invalid request path.");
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

let penNativeModulesPromise: Promise<{
  readonly secureStore: typeof import("expo-secure-store");
  readonly Pen: typeof PenModule;
}> | null = null;

function loadPenNativeModules() {
  penNativeModulesPromise ??= Promise.all([
    import("expo-secure-store"),
    import("@goat/mobile-pen-native"),
  ]).then(
    ([secureStore, Pen]) => ({ secureStore, Pen }),
    (error) => {
      penNativeModulesPromise = null;
      throw error;
    },
  );
  return penNativeModulesPromise;
}

async function loadPenNodeOptions(
  target: Goat2PenConnectionTarget,
  timeoutMs: number,
  signal?: AbortSignal,
): Promise<{ readonly Pen: typeof PenModule; readonly node: PenModule.NodeOptions }> {
  assertPenHttpTunnelEnabled();
  throwIfAborted(signal);
  const [{ secureStore, Pen }, allowed] = await Promise.all([
    loadPenNativeModules(),
    loadPenRelays(),
  ]);
  throwIfAborted(signal);
  const noiseKey = await secureStore.getItemAsync(target.phoneKeyRef);
  throwIfAborted(signal);
  if (noiseKey === null) {
    throw new Error("This device's connection key is unavailable.");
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
  assertPenHttpTunnelEnabled();
  const path = extractPenRequestPath(input.path);
  const headers = extractForwardableHeaders(input.headers);
  return withPenHttpConcurrencySlot(input.signal, async () => {
    const { Pen, node } = await loadPenNodeOptions(
      input.target,
      input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
      input.signal,
    );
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
  });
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
  assertPenHttpTunnelEnabled();
  const path = extractPenRequestPath(input.path);
  const headers = extractForwardableHeaders(input.headers);
  return withPenHttpConcurrencySlot(input.signal, async () => {
    const { Pen, node } = await loadPenNodeOptions(
      input.target,
      input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
      input.signal,
    );
    return runWithPenCancellation(Pen, node.requestId, input.signal, () =>
      Pen.upload({
        ...node,
        method: input.method ?? "POST",
        path,
        sourcePath: input.sourcePath,
        ...(headers !== undefined ? { headers } : {}),
      }),
    );
  });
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
  assertPenHttpTunnelEnabled();
  const path = extractPenRequestPath(input.path);
  const headers = extractForwardableHeaders(input.headers);
  return withPenHttpConcurrencySlot(input.signal, async () => {
    const { Pen, node } = await loadPenNodeOptions(
      input.target,
      input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
      input.signal,
    );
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
  });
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

export class PenAssetHttpError extends Error {
  readonly status: number;
  constructor(status: number) {
    super(`Couldn't load media (${status}).`);
    this.name = "PenAssetHttpError";
    this.status = status;
  }
}

interface MediaCacheEntry {
  readonly uri: string;
  readonly bytes: number;
}

const mediaCacheEntries = new Map<string, MediaCacheEntry>();
let mediaCacheTotalBytes = 0;
let mediaCacheMaxEntries = DEFAULT_MEDIA_CACHE_MAX_ENTRIES;
let mediaCacheMaxBytes = DEFAULT_MEDIA_CACHE_MAX_BYTES;
let cachedFileCtor: typeof import("expo-file-system").File | null = null;
let sweptStalePartFiles = false;

/** Configures mobile media cache bounds for deterministic unit tests. */
export function setPenMediaCacheLimitsForTests(limits?: {
  readonly maxEntries?: number;
  readonly maxBytes?: number;
}): void {
  mediaCacheMaxEntries = limits?.maxEntries ?? DEFAULT_MEDIA_CACHE_MAX_ENTRIES;
  mediaCacheMaxBytes = limits?.maxBytes ?? DEFAULT_MEDIA_CACHE_MAX_BYTES;
}

let expoFileSystemPromise: Promise<typeof import("expo-file-system")> | null = null;

function loadExpoFileSystem() {
  expoFileSystemPromise ??= import("expo-file-system").then(
    (mod) => {
      cachedFileCtor = mod.File;
      return mod;
    },
    (error) => {
      expoFileSystemPromise = null;
      throw error;
    },
  );
  return expoFileSystemPromise;
}

/** Clears in-memory media cache LRU tracking between unit tests. */
export function resetPenMediaCacheForTests(): void {
  inFlightAssetFetches.clear();
  mediaCacheEntries.clear();
  mediaCacheTotalBytes = 0;
  mediaCacheMaxEntries = DEFAULT_MEDIA_CACHE_MAX_ENTRIES;
  mediaCacheMaxBytes = DEFAULT_MEDIA_CACHE_MAX_BYTES;
  cachedFileCtor = null;
  expoFileSystemPromise = null;
  sweptStalePartFiles = false;
}

/**
 * Synchronously checks whether a Pen asset is already present in the local disk cache so
 * remounted media views can render on frame 0 without flashing a loading state, while evicting
 * any entry whose backing cache file was purged by the OS.
 */
export function peekPenAssetCache(
  target: Goat2PenConnectionTarget,
  relativeUrl: string,
): string | null {
  try {
    const path = extractPenRequestPath(relativeUrl);
    const cacheKey = `${target.nodeId}:${canonicalAssetCachePath(path)}`;
    const entry = mediaCacheEntries.get(cacheKey);
    if (entry === undefined) return null;
    if (cachedFileCtor !== null) {
      const file = new cachedFileCtor(entry.uri);
      if (!file.exists || (typeof file.size === "number" && file.size <= 0)) {
        mediaCacheEntries.delete(cacheKey);
        mediaCacheTotalBytes = Math.max(0, mediaCacheTotalBytes - entry.bytes);
        return null;
      }
    }
    return entry.uri;
  } catch {
    return null;
  }
}

function touchMediaCacheEntry(cacheKey: string, uri: string, bytes: number): void {
  const previous = mediaCacheEntries.get(cacheKey);
  if (previous !== undefined) {
    mediaCacheTotalBytes = Math.max(0, mediaCacheTotalBytes - previous.bytes);
    mediaCacheEntries.delete(cacheKey);
  }
  const normalizedBytes = Math.max(0, Number.isFinite(bytes) ? Math.trunc(bytes) : 0);
  mediaCacheEntries.set(cacheKey, { uri, bytes: normalizedBytes });
  mediaCacheTotalBytes += normalizedBytes;
}

function evictMediaCacheIfNeeded(
  protectedKey: string,
  FileCtor: typeof import("expo-file-system").File,
): void {
  for (const [key, entry] of mediaCacheEntries) {
    if (
      mediaCacheEntries.size <= mediaCacheMaxEntries &&
      mediaCacheTotalBytes <= mediaCacheMaxBytes
    ) {
      break;
    }
    if (key === protectedKey) continue;
    mediaCacheEntries.delete(key);
    mediaCacheTotalBytes = Math.max(0, mediaCacheTotalBytes - entry.bytes);
    try {
      const staleFile = new FileCtor(entry.uri);
      if (staleFile.exists) staleFile.delete();
    } catch {
      // Best-effort LRU cache eviction.
    }
  }
}

function deleteFileBestEffort(file: { readonly exists: boolean; delete(): void }): void {
  try {
    if (file.exists) file.delete();
  } catch {
    // Best-effort cleanup of failed or partial downloads.
  }
}

function sweepStalePartFilesOnce(
  cacheDir: InstanceType<typeof import("expo-file-system").Directory>,
  FileCtor: typeof import("expo-file-system").File,
): void {
  if (sweptStalePartFiles) return;
  sweptStalePartFiles = true;
  if (typeof cacheDir.list !== "function") return;
  const activePartMarker = `.part-${requestPrefix}-`;
  try {
    for (const entry of cacheDir.list()) {
      if (!(entry instanceof FileCtor)) continue;
      const name = typeof entry.name === "string" ? entry.name : (entry.uri.split("/").at(-1) ?? "");
      if (name.includes(".part-") && !name.includes(activePartMarker)) {
        deleteFileBestEffort(entry);
      }
    }
  } catch {
    // Best-effort cleanup of orphaned staging files left behind by an earlier killed process.
  }
}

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
    const { Directory, File, Paths } = await loadExpoFileSystem();
    const cacheDir = new Directory(Paths.cache, PEN_MEDIA_CACHE_DIRECTORY);
    cacheDir.create({ idempotent: true, intermediates: true });
    sweepStalePartFilesOnce(cacheDir, File);
    const fileName = `${stableHashHex(cacheKey)}${safeExtensionFromPath(path)}`;
    const sinkFile = new File(cacheDir, fileName);
    if (sinkFile.exists) {
      const existingSize = typeof sinkFile.size === "number" ? sinkFile.size : 0;
      if (existingSize > 0) {
        const tracked = mediaCacheEntries.get(cacheKey);
        const sizeBytes = tracked?.bytes ?? existingSize;
        touchMediaCacheEntry(cacheKey, sinkFile.uri, sizeBytes);
        evictMediaCacheIfNeeded(cacheKey, File);
        return sinkFile.uri;
      }
      deleteFileBestEffort(sinkFile);
    }
    const stagingFile = new File(cacheDir, `${fileName}.part-${nextRequestId()}`);
    const useStaging = typeof stagingFile.move === "function";
    const downloadTarget = useStaging ? stagingFile : sinkFile;
    try {
      // Never bind the shared cache task to a single caller's AbortSignal.
      const result = await fetchPenToSink({
        target: input.target,
        path,
        sinkPath: downloadTarget.uri,
        timeoutMs: input.timeoutMs,
      });
      if (result.status < 200 || result.status >= 300) {
        deleteFileBestEffort(downloadTarget);
        throw new PenAssetHttpError(result.status);
      }
      if (useStaging) {
        deleteFileBestEffort(sinkFile);
        await stagingFile.move(sinkFile);
      }
      const writtenBytes =
        result.bytesWritten > 0
          ? result.bytesWritten
          : typeof sinkFile.size === "number"
            ? sinkFile.size
            : 0;
      touchMediaCacheEntry(cacheKey, sinkFile.uri, writtenBytes);
      evictMediaCacheIfNeeded(cacheKey, File);
      return sinkFile.uri;
    } catch (error) {
      deleteFileBestEffort(downloadTarget);
      if (useStaging) deleteFileBestEffort(sinkFile);
      throw error;
    }
  })().finally(() => {
    // Keep the shared download deduplicated until it actually finishes, even if an earlier
    // caller unmounts and aborts its wait signal.
    if (inFlightAssetFetches.get(cacheKey) === task) {
      inFlightAssetFetches.delete(cacheKey);
    }
  });
  // Prevent unhandled rejections if every awaiting caller aborted before the shared task failed.
  void task.catch(() => undefined);

  inFlightAssetFetches.set(cacheKey, task);
  return awaitWithSignal(task, input.signal);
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
    throw new Error("This computer isn't connected.");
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
      throw new TypeError("Unsupported request body type.");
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
    throw new Error(`Unsupported HTTP method: ${method}`);
  }

  const { File, Paths } = await loadExpoFileSystem();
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
    if (method === "HEAD" || result.status === 204 || result.status === 304) {
      return new Response(null, {
        status: result.status,
        headers: result.headers,
      });
    }
    const hasBody = result.bytesWritten > 0 || tempFile.exists;
    const bytes = hasBody ? await tempFile.bytes() : null;
    return new Response(bytes && bytes.byteLength > 0 ? bytes : null, {
      status: result.status,
      headers: result.headers,
    });
  } finally {
    deleteFileBestEffort(tempFile);
  }
}
