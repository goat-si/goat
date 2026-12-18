import type { ConnectionTarget, Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import type * as PenModule from "./penNativeTypes";
import * as Option from "effect/Option";

import { dialPenRelays, rustDialRelays, rustPenUnavailable } from "./penRelays";
import {
  isRustPenHttpFault,
  PenHttpRustUnavailableError,
  resolvePenHttpMediaCleanup,
  resolvePenHttpMediaNative,
  rustPenHttpBackend,
  type PenHttpBackend,
  type PenHttpMediaNative,
} from "./penHttpMediaBackend";
import { goFreeLanCandidates } from "./penShell";
import { retireRustPenTunnels } from "./penRustPaths";
import { resolveRustPenAdapter } from "./penTransportBridge";
import { loadCrypto, loadFileSystem } from "../native/lazyNativeModules";
import { estimateBase64ByteSize } from "../lib/base64";
import { registerMemoryTrimHook } from "../lib/memoryWarningHooks";
import {
  beginPenServiceOperation,
  penServiceActivation,
  penServiceUnavailable,
  settlePenServiceOperation,
  type PenServiceOutcome,
  type PenServiceTicket,
} from "../lib/penServicesSwitch";
import type { SecretStore } from "../persistence/namespaced-secure-store";

export const PEN_HTTP_HOST = "pen.invalid";
export const PEN_HTTP_SERVICE = "goat2";
/** Caps concurrent Pen HTTP tunnel streams to match the machine socket cap (`MAX_ACTIVE_SOCKETS`, penSocketCap.ts). */
export const MAX_PEN_HTTP_CONCURRENCY = 2;
/** Caps concurrent video/bulk Pen HTTP tunnel streams so at least one fast slot stays free for images and previews. */
export const MAX_PEN_HTTP_VIDEO_CONCURRENCY = 1;
const DEFAULT_PEN_HTTP_TIMEOUT_MS = 60_000;
/** Progress-based idle timeout for streaming media transfers (resets on every incoming chunk). */
export const DEFAULT_PEN_HTTP_IDLE_TIMEOUT_MS = 30_000;
/** Bodies above this spill to a cache temp file instead of inline JSON / base64 across FFI. */
const PEN_UPLOAD_INLINE_MAX_BYTES = 64 * 1024;
const PEN_HTTP_UPLOAD_SPILL_PREFIX = "pen-http-req-";
const MAX_PEN_RESUME_ATTEMPTS = 2;
const PEN_MEDIA_CACHE_DIRECTORY = "goat-pen-media-cache";
const PEN_VIDEO_CACHE_SUBDIRECTORY = "videos";
const DEFAULT_IMAGE_CACHE_MAX_ENTRIES = 100;
const DEFAULT_IMAGE_CACHE_MAX_BYTES = 48 * 1024 * 1024;
const DEFAULT_VIDEO_CACHE_MAX_ENTRIES = 12;
const DEFAULT_VIDEO_CACHE_MAX_BYTES = 96 * 1024 * 1024;
/** Cached media older than this is deleted when the cache is trimmed, even under the byte caps. */
export const PEN_MEDIA_CACHE_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;
/** The disk trim keeps media used this recently: a view may still show or play it. */
export const PEN_MEDIA_RECENT_USE_MS = 5 * 60 * 1000;
const PEN_HTTP_TUNNEL_DISABLED_ERROR =
  "Direct file and voice transfers aren't available on this computer yet.";

export type PenMediaKind = "video" | "image" | "other";
export type PenHttpPriority = "high" | "normal" | "low";
export type PenHttpLane = "default" | "video";

const VIDEO_EXTENSIONS = new Set([".mp4", ".m4v", ".mov", ".webm", ".ogv", ".mkv", ".avi"]);
const IMAGE_EXTENSIONS = new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".jfif",
  ".gif",
  ".webp",
  ".avif",
  ".bmp",
  ".ico",
  ".svg",
  ".heic",
  ".heif",
  ".tif",
  ".tiff",
  ".apng",
]);

export function classifyPenMediaKind(pathOrUrl: string, mimeType?: string): PenMediaKind {
  const normalizedMime = mimeType?.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (normalizedMime.startsWith("video/")) return "video";
  if (normalizedMime.startsWith("image/")) return "image";
  const ext = safeExtensionFromPath(pathOrUrl);
  if (VIDEO_EXTENSIONS.has(ext)) return "video";
  if (IMAGE_EXTENSIONS.has(ext)) return "image";
  return "other";
}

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
  priority: PenHttpPriority;
  readonly lane: PenHttpLane;
  readonly seq: number;
  readonly grant: () => void;
  readonly abort: () => void;
}

const PEN_HTTP_PRIORITY_RANK: Record<PenHttpPriority, number> = {
  low: 0,
  normal: 1,
  high: 2,
};

let activePenHttpStreams = 0;
let activePenHttpVideoStreams = 0;
let penHttpSlotSequence = 0;
let testCacheResetEpoch = 0;
const penHttpSlotQueue: Array<PenHttpSlotWaiter> = [];

function assertTestCacheEpochCurrent(epoch: number): void {
  if (testCacheResetEpoch !== epoch) {
    throw createAbortError();
  }
}

function canStartPenHttpLane(lane: PenHttpLane): boolean {
  if (activePenHttpStreams >= MAX_PEN_HTTP_CONCURRENCY) return false;
  if (lane === "video" && activePenHttpVideoStreams >= MAX_PEN_HTTP_VIDEO_CONCURRENCY) return false;
  return true;
}

function comparePenHttpWaiters(a: PenHttpSlotWaiter, b: PenHttpSlotWaiter): number {
  const priorityDiff = PEN_HTTP_PRIORITY_RANK[b.priority] - PEN_HTTP_PRIORITY_RANK[a.priority];
  if (priorityDiff !== 0) return priorityDiff;
  if (a.lane !== b.lane) return a.lane === "default" ? -1 : 1;
  return a.seq - b.seq;
}

function dispatchNextPenHttpWaiters(): void {
  while (activePenHttpStreams < MAX_PEN_HTTP_CONCURRENCY && penHttpSlotQueue.length > 0) {
    let bestIndex = -1;
    let best: PenHttpSlotWaiter | undefined;
    for (let i = 0; i < penHttpSlotQueue.length; i++) {
      const candidate = penHttpSlotQueue[i]!;
      if (!canStartPenHttpLane(candidate.lane)) continue;
      if (best === undefined || comparePenHttpWaiters(candidate, best) < 0) {
        best = candidate;
        bestIndex = i;
      }
    }
    if (bestIndex < 0 || best === undefined) break;
    penHttpSlotQueue.splice(bestIndex, 1);
    activePenHttpStreams += 1;
    if (best.lane === "video") activePenHttpVideoStreams += 1;
    best.grant();
  }
}

function releasePenHttpSlot(lane: PenHttpLane): void {
  activePenHttpStreams = Math.max(0, activePenHttpStreams - 1);
  if (lane === "video") {
    activePenHttpVideoStreams = Math.max(0, activePenHttpVideoStreams - 1);
  }
  dispatchNextPenHttpWaiters();
}

async function acquirePenHttpSlot(options?: {
  readonly signal?: AbortSignal;
  readonly priority?: PenHttpPriority;
  readonly lane?: PenHttpLane;
  readonly onWaiter?: (promote: (priority: PenHttpPriority) => void) => void;
}): Promise<void> {
  const signal = options?.signal;
  const lane: PenHttpLane = options?.lane ?? "default";
  const priority: PenHttpPriority = options?.priority ?? "normal";
  throwIfAborted(signal);
  if (canStartPenHttpLane(lane)) {
    activePenHttpStreams += 1;
    if (lane === "video") activePenHttpVideoStreams += 1;
    return;
  }
  await new Promise<void>((resolve, reject) => {
    let settled = false;
    let onAbort = () => {};
    const waiter: PenHttpSlotWaiter = {
      priority,
      lane,
      seq: ++penHttpSlotSequence,
      grant: () => {
        if (settled) {
          releasePenHttpSlot(lane);
          return;
        }
        settled = true;
        signal?.removeEventListener("abort", onAbort);
        if (signal?.aborted) {
          releasePenHttpSlot(lane);
          reject(createAbortError());
          return;
        }
        resolve();
      },
      abort: () => {
        onAbort();
      },
    };
    onAbort = () => {
      if (settled) return;
      settled = true;
      signal?.removeEventListener("abort", onAbort);
      const idx = penHttpSlotQueue.indexOf(waiter);
      if (idx >= 0) penHttpSlotQueue.splice(idx, 1);
      reject(createAbortError());
    };
    penHttpSlotQueue.push(waiter);
    options?.onWaiter?.((nextPriority) => {
      if (PEN_HTTP_PRIORITY_RANK[nextPriority] > PEN_HTTP_PRIORITY_RANK[waiter.priority]) {
        waiter.priority = nextPriority;
      }
    });
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function withPenHttpConcurrencySlot<T>(
  options: {
    readonly signal?: AbortSignal;
    readonly priority?: PenHttpPriority;
    readonly lane?: PenHttpLane;
    readonly onWaiter?: (promote: (priority: PenHttpPriority) => void) => void;
  },
  run: () => Promise<T>,
): Promise<T> {
  const lane: PenHttpLane = options.lane ?? "default";
  const cacheEpoch = testCacheResetEpoch;
  await acquirePenHttpSlot(options);
  assertTestCacheEpochCurrent(cacheEpoch);
  try {
    return await run();
  } finally {
    if (testCacheResetEpoch === cacheEpoch) {
      releasePenHttpSlot(lane);
    }
  }
}

let requestSequence = 0;
const requestPrefix = `pen-http-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;

function nextRequestId(): string {
  return `${requestPrefix}-${++requestSequence}`;
}

/**
 * A Pen HTTP tunnel GET that the resume path cancelled because its stream was open across an app
 * suspension or a network path change, where the OS has usually killed it. Always retryable.
 */
export class PenHttpStreamEvictedError extends Error {
  constructor() {
    super("The transfer was interrupted while the app was in the background.");
    this.name = "PenHttpStreamEvictedError";
  }
}

/**
 * An upload, or a media route registered twice, whose Rust activation retired while it ran (the app left the foreground
 * or reloaded): its result is dropped (penServicesSwitch N1). An upload is not sent again: resending a body is not
 * known to be safe.
 */
export class PenServiceStaleError extends Error {
  constructor() {
    super("The transfer stopped when the app left the foreground.");
    this.name = "PenServiceStaleError";
  }
}

/** The ticket's Rust activation retired before anything was sent: the request starts again on a new ticket. */
class PenServiceActivationMovedError extends Error {
  constructor() {
    super("The transfer's service activation changed before it was sent.");
    this.name = "PenServiceActivationMovedError";
  }
}

interface InFlightPenHttpFetch {
  readonly startedAtMs: number;
  evicted: boolean;
  readonly cancel: () => void;
}

const inFlightPenHttpFetches = new Set<InFlightPenHttpFetch>();

/**
 * Retirement of a signed-out phone key's media (devlog 2026-12-15-mobile-retired-media-routes.md). Requests made with a
 * retirable phone key (the signed-in account's, {@link isRetirablePenOwner}) carry the key's reference as their owner.
 * Each such reference has a JS epoch here and a native owner generation. A request takes the epoch before its first
 * await and the native generation before it reads the key, and travels with both. {@link retirePenOwnerMedia} raises
 * the epoch synchronously, so a request whose epoch moved is refused at every await here: it never reaches native, and
 * its result (success or failure) is never returned, cached, tracked or used for a fallback. It then commits the native
 * retirement and starts the native sweep. Self-paired keys are never tagged and their epoch never moves.
 */
export const ACCOUNT_PEN_OWNER_PREFIX = "goat.mobile.cloud.";

/** Whether requests made with this phone key reference are tagged with an owner (the account's key). */
export function isRetirablePenOwner(phoneKeyRef: string): boolean {
  return phoneKeyRef.startsWith(ACCOUNT_PEN_OWNER_PREFIX);
}

/** A request made with a phone key that was signed out while it ran; never retried or used for a fallback. */
export class PenOwnerRetiredError extends Error {
  constructor() {
    super("This account was signed out on this phone.");
    this.name = "PenOwnerRetiredError";
  }
}

interface PenOwnerFence {
  readonly ref: string;
  readonly machineKey: string;
  readonly epoch: number;
  readonly retirable: boolean;
}

const penOwnerEpochs = new Map<string, number>();

/** The JS epoch of a phone key reference: 0 until it is first retired. Part of every media URL and cache key. */
export function penOwnerEpoch(phoneKeyRef: string): number {
  return penOwnerEpochs.get(phoneKeyRef) ?? 0;
}

function ownerFence(target: Goat2PenConnectionTarget): PenOwnerFence {
  return {
    ref: target.phoneKeyRef,
    machineKey: target.noisePub,
    epoch: penOwnerEpoch(target.phoneKeyRef),
    retirable: isRetirablePenOwner(target.phoneKeyRef),
  };
}

function assertOwnerCurrent(fence: PenOwnerFence): void {
  if (penOwnerEpoch(fence.ref) !== fence.epoch) throw new PenOwnerRetiredError();
}

interface OwnerRequest {
  readonly epoch: number;
  readonly cancel: () => void;
}

/** In-flight native requests of retirable references, by reference; kept apart from the resume tracking above. */
const ownerRequests = new Map<string, Set<OwnerRequest>>();

function trackOwnerRequest(fence: PenOwnerFence, cancel: () => void): () => void {
  if (!fence.retirable) return () => undefined;
  let requests = ownerRequests.get(fence.ref);
  if (requests === undefined) {
    requests = new Set();
    ownerRequests.set(fence.ref, requests);
  }
  const entry: OwnerRequest = { epoch: fence.epoch, cancel };
  requests.add(entry);
  const tracked = requests;
  return () => {
    tracked.delete(entry);
    if (tracked.size === 0 && ownerRequests.get(fence.ref) === tracked) ownerRequests.delete(fence.ref);
  };
}

/**
 * Retires a signed-out phone key's media. Call it after the key was deleted and before anything may store a new key
 * under the same reference. Synchronously it raises the reference's epoch, forgets its media URLs and cancels its
 * in-flight requests; then it commits the retirement in the Rust HTTP service (one atomic increment) and starts its
 * sweep of the older generation's requests, pooled sessions, routes and streams without waiting for it. Resolves to
 * "committed", or "unsupported" when no Rust HTTP service runs in this process (nothing native holds this reference's
 * work, and none is started for the cleanup). Rejects when Rust did not commit or its presence is unknown.
 */
export async function retirePenOwnerMedia(phoneKeyRef: string): Promise<"committed" | "unsupported"> {
  const epoch = penOwnerEpoch(phoneKeyRef) + 1;
  penOwnerEpochs.set(phoneKeyRef, epoch);
  for (const [key, entry] of registeredMediaProxyUrls) {
    if (entry.ref === phoneKeyRef) registeredMediaProxyUrls.delete(key);
  }
  for (const request of [...(ownerRequests.get(phoneKeyRef) ?? [])]) {
    if (request.epoch < epoch) request.cancel();
  }
  // The Rust HTTP service holds the owner registry and generations (mobile Pen L3-A: there is no Go pool).
  let rust: "committed" | "absent";
  try {
    rust = await retireRustPenOwner(phoneKeyRef);
  } catch {
    throw new Error("The signed-out account's media could not be stopped on this phone.");
  }
  return rust === "committed" ? "committed" : "unsupported";
}

/** Only a Rust service that already runs in this process (this launch or one before a JS reload) can hold work. */
async function retireRustPenOwner(phoneKeyRef: string): Promise<"committed" | "absent"> {
  const native = await resolvePenHttpMediaCleanup();
  if (native === null || !native.started()) return "absent";
  const generation = native.commitOwnerRetirement(phoneKeyRef);
  if (generation === -1) return "absent";
  if (!Number.isSafeInteger(generation) || generation < 1) throw new Error("Rust owner retirement not committed");
  native.sweepOwner(phoneKeyRef, generation);
  return "committed";
}

/**
 * The one place the resume path resets Pen HTTP state, called after a background of 10 s or more
 * and on a network path change. It cancels every tunnel GET whose stream started before
 * `startedBeforeMs` (such a stream holds one of the {@link MAX_PEN_HTTP_CONCURRENCY} slots until
 * its 30-60 s timeout); each cancelled GET fails with {@link PenHttpStreamEvictedError} and is
 * retried once by its own caller. It also forgets the loopback media-proxy URLs, so the next play
 * registers a fresh route. Uploads are left alone: resending a body is not known to be safe.
 * It also asks the Rust HTTP service to drop its pooled tunnel sessions and retire its relay tunnels,
 * so the next request dials fresh instead of reusing a socket the OS may have killed. Returns the
 * number of cancelled streams.
 */
export function resetPenHttpAfterResume(input: { readonly startedBeforeMs: number }): number {
  let cancelled = 0;
  for (const fetch of inFlightPenHttpFetches) {
    if (fetch.evicted || fetch.startedAtMs >= input.startedBeforeMs) continue;
    fetch.evicted = true;
    cancelled += 1;
    fetch.cancel();
  }
  registeredMediaProxyUrls.clear();
  void evictNativePenTunnelSessions();
  return cancelled;
}

/**
 * How long a wake waits for the tunnel eviction it started before it tells the connections. Pen socket dials open
 * their stream over the relay's multiplexed tunnels; one dialed before the eviction retired a tunnel that died in the
 * suspension hung on it until the open timeout. The eviction itself does not wait on the network, so this bound only
 * matters when the native queue is slow.
 */
export const PEN_TUNNEL_EVICTION_WAIT_MS = 500;

let latestEviction: Promise<void> = Promise.resolve();

export function evictNativePenTunnelSessions(): Promise<void> {
  // Rust (the only transport since L3-A): a running HTTP service evicts its pool and retires every Rust relay tunnel of the process (Go
  // EvictTunnelSessions); without one the tunnels of the Rust sockets are retired alone (process-wide, L2-E).
  const rust = resolvePenHttpMediaCleanup()
    .then(async (native) => {
      if (native?.started()) native.evict();
      else await retireRustPenTunnels();
    })
    .catch(() => retireRustPenTunnels());
  const eviction = rust.then(() => undefined, () => undefined);
  latestEviction = eviction;
  return eviction;
}

/** Resolves once the latest tunnel eviction finished, or after maxWaitMs, whichever comes first. */
export function penTunnelEvictionSettled(maxWaitMs: number = PEN_TUNNEL_EVICTION_WAIT_MS): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const bound = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, maxWaitMs);
  });
  return Promise.race([latestEviction, bound]).finally(() => clearTimeout(timer));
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
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i] ?? 0;
    const b = i + 1 < bytes.length ? (bytes[i + 1] ?? 0) : 0;
    const c = i + 2 < bytes.length ? (bytes[i + 2] ?? 0) : 0;
    const triplet = (a << 16) | (b << 8) | c;
    parts.push(
      alphabet.charAt((triplet >> 18) & 63),
      alphabet.charAt((triplet >> 12) & 63),
      i + 1 < bytes.length ? alphabet.charAt((triplet >> 6) & 63) : "=",
      i + 2 < bytes.length ? alphabet.charAt(triplet & 63) : "=",
    );
  }
  return parts.join("");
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

/** The phone key store. */
function loadSecretStore(): Promise<SecretStore> {
  return import("../persistence/namespaced-secure-store").then(({ nativeSecretStore }) => nativeSecretStore);
}

/** Direct hint lines one request carries at most (LAN discovery's first, then the pairing QR's). */
export const MAX_PEN_HTTP_DIRECT_HINTS = 64;

/** LAN candidates first, then the target's own addresses, each once, at most MAX_PEN_HTTP_DIRECT_HINTS. */
export function mergePenDirectHints(lan: readonly string[], direct: readonly string[]): string[] {
  return [...new Set([...lan, ...direct])].slice(0, MAX_PEN_HTTP_DIRECT_HINTS);
}

function penNodeOptions(
  target: Goat2PenConnectionTarget,
  noiseKey: string,
  allowed: readonly string[],
  timeoutMs: number,
  lan: readonly string[] = [],
): PenModule.NodeOptions {
  // A Rust request carries LAN discovery's candidates (the Go-free shell's).
  const direct = mergePenDirectHints(lan, target.direct ?? []);
  const relays = dialPenRelays(allowed, target.relays, direct);
  return {
    noiseKey,
    requestId: nextRequestId(),
    nodeId: target.nodeId,
    noisePub: target.noisePub,
    relays,
    ...(direct.length > 0 ? { direct } : {}),
    service: PEN_HTTP_SERVICE,
    timeoutMs: Math.min(120_000, Math.max(1, Math.trunc(timeoutMs))),
  };
}

/** One HTTP request's backend, node, owner tag and `httpMedia` ticket (penServicesSwitch.ts). */
interface PreparedPenHttp {
  readonly backend: PenHttpBackend;
  readonly node: PenModule.NodeOptions;
  readonly owner: PenModule.PenOwnerTag;
  readonly mayProxy: boolean;
  readonly ticket: PenServiceTicket;
  /** Called synchronously right before the native call: throws when the ticket's Rust activation retired meanwhile. */
  readonly assertDispatchable: () => void;
}

function isCallerCancel(error: unknown, signal?: AbortSignal): boolean {
  return (
    signal?.aborted === true ||
    error instanceof PenOwnerRetiredError ||
    (error instanceof Error && error.name === "AbortError")
  );
}

/** A request that never reached its backend, or ended: ok for a backend result or a caller cancel. */
function outcomeOf(error: unknown, backend: "rust" | null, canceled: boolean): PenServiceOutcome {
  if (backend === "rust" && isRustPenHttpFault(error)) return "fatal";
  return canceled ? "ok" : "error";
}

/**
 * Takes the `httpMedia` ticket and readies the request on Rust. The key store loads first. The owner generation is read
 * synchronously right after the ticket and before the key (`svc/owner_gen.rs`), and nothing after the key read awaits
 * before the dispatch, which checks the activation again (`assertDispatchable`). A ticket that is not Rust (a binary
 * without the group, a reload in progress) runs nothing and rejects with ERR_PEN_RS_UNAVAILABLE.
 */
async function preparePenHttpRequest(
  target: Goat2PenConnectionTarget,
  timeoutMs: number,
  signal: AbortSignal | undefined,
  fence: PenOwnerFence,
  cacheEpoch: number = testCacheResetEpoch,
): Promise<PreparedPenHttp> {
  assertPenHttpTunnelEnabled();
  throwIfAborted(signal);
  assertTestCacheEpochCurrent(cacheEpoch);
  const secretStore = await loadSecretStore();
  throwIfAborted(signal);
  assertTestCacheEpochCurrent(cacheEpoch);
  assertOwnerCurrent(fence);
  const ticket = beginPenServiceOperation("httpMedia");
  try {
    if (ticket.backend === "rust") {
      // A launch on Rust passed the version() gate; a binary whose module then fails to load is a Rust fault.
      let rustNative: PenHttpMediaNative | null;
      try {
        rustNative = await resolvePenHttpMediaNative();
      } catch {
        rustNative = null;
      }
      assertTestCacheEpochCurrent(cacheEpoch);
      if (rustNative === null) throw new PenHttpRustUnavailableError();
      // begin can hand out a ticket whose activation already retired: nothing reaches Rust for it.
      if (penServiceActivation("httpMedia") !== ticket.activationId) throw new PenServiceActivationMovedError();
      const allowed = rustNative.compiledRelays();
      // LAN discovery's live candidates, from the Go-free shell only (never the Go module's fallback).
      const lan = await goFreeLanCandidates(target.nodeId);
      throwIfAborted(signal);
      assertTestCacheEpochCurrent(cacheEpoch);
      assertOwnerCurrent(fence);
      // Checked again before the owner generation read, which starts the native service.
      if (penServiceActivation("httpMedia") !== ticket.activationId) throw new PenServiceActivationMovedError();
      let owner: PenModule.PenOwnerTag = {};
      if (fence.retirable) {
        const ownerGen = rustNative.ownerGeneration(fence.ref);
        if (!Number.isSafeInteger(ownerGen) || ownerGen < 1) throw new Error("This device's connection key is unavailable.");
        owner = { owner: fence.ref, ownerGen };
      }
      const noiseKey = await secretStore.getItemAsync(target.phoneKeyRef);
      throwIfAborted(signal);
      assertTestCacheEpochCurrent(cacheEpoch);
      assertOwnerCurrent(fence);
      if (noiseKey === null) throw new Error("This device's connection key is unavailable.");
      return {
        backend: rustPenHttpBackend(rustNative),
        node: penNodeOptions(target, noiseKey, allowed, timeoutMs, lan),
        owner,
        mayProxy: true,
        ticket,
        assertDispatchable: () => {
          assertTestCacheEpochCurrent(cacheEpoch);
          if (penServiceActivation("httpMedia") !== ticket.activationId) throw new PenServiceActivationMovedError();
        },
      };
    }
    throw penServiceUnavailable("httpMedia", ticket.reason);
  } catch (error) {
    settlePenServiceOperation(ticket, outcomeOf(error, ticket.backend === "rust" ? "rust" : null, isCallerCancel(error, signal)));
    throw error;
  }
}

type PenHttpKind = "fetch" | "upload" | "route";

/**
 * Runs one Pen HTTP request on the backend its ticket names and settles the ticket once (penServicesSwitch N1):
 * - the activation moved before anything was sent: the request starts once more on a new ticket;
 * - a result (or failure) of a retired activation is dropped: a fetch fails with {@link PenHttpStreamEvictedError} (its
 *   callers retry once and resume from their staging file), a media route registers once more, an upload fails with
 *   {@link PenServiceStaleError};
 * - an owner retirement is never retried: {@link PenOwnerRetiredError}.
 */
async function runPenHttpRequest<T>(
  input: {
    readonly target: Goat2PenConnectionTarget;
    readonly timeoutMs: number;
    readonly signal?: AbortSignal;
    readonly fence: PenOwnerFence;
    readonly kind: PenHttpKind;
    /** The caller cancelled this request (the resume path's eviction). */
    readonly canceled?: () => boolean;
    readonly cacheEpoch?: number;
  },
  call: (prepared: PreparedPenHttp) => Promise<T>,
): Promise<{ readonly value: T; readonly prepared: PreparedPenHttp }> {
  const cacheEpoch = input.cacheEpoch ?? testCacheResetEpoch;
  const stale = () => (input.kind === "fetch" ? new PenHttpStreamEvictedError() : new PenServiceStaleError());
  for (let attempt = 0; ; attempt += 1) {
    assertTestCacheEpochCurrent(cacheEpoch);
    let prepared: PreparedPenHttp;
    try {
      prepared = await preparePenHttpRequest(input.target, input.timeoutMs, input.signal, input.fence, cacheEpoch);
    } catch (error) {
      // Already settled by preparePenHttpRequest; nothing reached Rust.
      assertTestCacheEpochCurrent(cacheEpoch);
      if (!(error instanceof PenServiceActivationMovedError)) throw error;
      if (attempt === 0) continue;
      throw stale();
    }
    let value: T | undefined;
    let failure: unknown;
    let failed = false;
    try {
      value = await runOwnedPenRequest(input.fence, prepared.backend, prepared.node.requestId, input.signal, () => {
        prepared.assertDispatchable();
        return call(prepared);
      });
    } catch (error) {
      failed = true;
      failure = error;
    }
    if (failed && failure instanceof PenServiceActivationMovedError) {
      settlePenServiceOperation(prepared.ticket, "error");
      assertTestCacheEpochCurrent(cacheEpoch);
      if (attempt === 0) continue;
      throw stale();
    }
    const canceled = failed && (isCallerCancel(failure, input.signal) || input.canceled?.() === true);
    const outcome: PenServiceOutcome = failed ? outcomeOf(failure, prepared.backend.kind, canceled) : "ok";
    const settled = settlePenServiceOperation(prepared.ticket, outcome);
    assertTestCacheEpochCurrent(cacheEpoch);
    if (settled === "stale" && !(failure instanceof PenOwnerRetiredError) && input.signal?.aborted !== true) {
      if (input.kind === "route" && attempt === 0) continue;
      throw stale();
    }
    if (failed) throw failure;
    return { value: value as T, prepared };
  }
}

async function runWithPenCancellation<T>(
  Pen: { cancelOpen(requestId: string): Promise<unknown> },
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

/**
 * Runs one native request of a fenced owner: tracked for {@link retirePenOwnerMedia} while it runs, and refused after it
 * settles (success or failure) when the owner was retired meanwhile.
 */
async function runOwnedPenRequest<T>(
  fence: PenOwnerFence,
  Pen: { cancelOpen(requestId: string): Promise<unknown> },
  requestId: string,
  signal: AbortSignal | undefined,
  run: () => Promise<T>,
): Promise<T> {
  // Checked in the same synchronous step that tracks and submits the request: a retirement before this refuses it, one
  // after it finds it tracked and cancels it.
  assertOwnerCurrent(fence);
  const untrack = trackOwnerRequest(fence, () => {
    void Pen.cancelOpen(requestId).catch(() => undefined);
  });
  try {
    const result = await runWithPenCancellation(Pen, requestId, signal, run);
    assertOwnerCurrent(fence);
    return result;
  } catch (error) {
    assertOwnerCurrent(fence);
    throw error;
  } finally {
    untrack();
  }
}

// The paired host's speech socket routes, each ending in one session id: dictation
// (/ws/speech/<id>), Live (/ws/speech/live/<id>) and Live v2 (/ws/speech/live/v2/<id>).
const PEN_SPEECH_ROUTE = /^\/ws\/speech\/(?:live\/(?:v2\/)?)?([a-zA-Z0-9_.-]{1,128})$/;

/**
 * True for a speech socket path and nothing else. The id is one segment in the host's own session
 * id alphabet, so no query, encoded byte or further segment passes, and a dot segment, which
 * would name another route, is refused.
 */
export function isPenSpeechPath(path: string): boolean {
  const id = PEN_SPEECH_ROUTE.exec(path)?.[1];
  return id !== undefined && id !== "." && id !== "..";
}

/**
 * Speech has its own socket. Never expose dialing material to a UI component. Mobile Pen L3-A: the socket runs on the
 * Rust transport with a machine socket's relays, LAN candidates and key; PCM goes out as binary frames
 * (`penSendBinary`, 16 KiB at most, speech routes only, both enforced by Rust). `send` resolves once Rust queued the
 * frame (Go resolved after the write); a failed write ends the socket. Inbound binary frames are not delivered to the
 * text listener. A build without the Rust transport or its binary send rejects (fail closed).
 */
export async function openPenSpeech(
  target: Goat2PenConnectionTarget,
  path: string,
  signal: AbortSignal,
) {
  if (!isPenSpeechPath(path)) throw new Error("Invalid speech path");
  throwIfAborted(signal);
  const [adapter, secretStore] = await Promise.all([resolveRustPenAdapter(), loadSecretStore()]);
  throwIfAborted(signal);
  if (adapter === null) throw rustPenUnavailable("transport");
  const sendSpeech = adapter.sendSpeech;
  if (sendSpeech === undefined) throw rustPenUnavailable("speech send");
  const [allowed, lan] = await Promise.all([rustDialRelays(adapter), goFreeLanCandidates(target.nodeId)]);
  const noiseKey = await secretStore.getItemAsync(target.phoneKeyRef);
  throwIfAborted(signal);
  if (noiseKey === null) throw new Error("This device's connection key is unavailable.");
  const node = penNodeOptions(target, noiseKey, allowed, 15_000, lan);
  const cancel = () => { void adapter.cancelOpen(node.requestId).catch(() => undefined); };
  signal.addEventListener("abort", cancel, { once: true });
  try {
    if (signal.aborted) throw new Error("Voice ended");
    // The Rust socket frees this key's idle Rust HTTP sessions at the node natively (phone slots).
    const id = await adapter.openSocket({ ...node, service: "goat2", path });
    const close = () => adapter.closeSocket(id, 1000, "");
    if (signal.aborted) {
      await close();
      throw new Error("Voice ended");
    }
    return {
      send: (pcm: string) => sendSpeech(id, pcm),
      control: (body: string) => adapter.sendText(id, body),
      messages: (receive: (text: string) => void) => adapter.onSocketMessage(id, (event) => receive(event.text)),
      closed: (onClose: () => void) => adapter.onSocketClose(id, onClose),
      close,
    };
  } finally {
    signal.removeEventListener("abort", cancel);
  }
}

type FetchPenToSinkInput = {
  readonly target: Goat2PenConnectionTarget;
  readonly path: string;
  readonly sinkPath: string;
  readonly method?: PenModule.HttpFetchMethod;
  readonly headers?: Record<string, string>;
  readonly maxBytes?: number;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
  readonly priority?: PenHttpPriority;
  readonly lane?: PenHttpLane;
  readonly keepPartial?: boolean;
  readonly appendOn206?: boolean;
  readonly onSlotWaiter?: (promote: (priority: PenHttpPriority) => void) => void;
  /** The owner fence of the caller (fetchPenAssetToCache); taken here when absent. */
  readonly ownerFence?: PenOwnerFence;
};

/**
 * Streams one GET over the Pen tunnel into `sinkPath`. A stream cancelled by
 * {@link resetPenHttpAfterResume} is retried once here; with `keepPartial` the caller owns the
 * partial file, so the error goes back to it and it resumes from the file it has.
 */
export async function fetchPenToSink(input: FetchPenToSinkInput): Promise<PenModule.FetchToSinkResult> {
  const cacheEpoch = testCacheResetEpoch;
  const fenced = input.ownerFence !== undefined ? input : { ...input, ownerFence: ownerFence(input.target) };
  try {
    return await fetchPenToSinkOnce(fenced, cacheEpoch);
  } catch (error) {
    assertTestCacheEpochCurrent(cacheEpoch);
    if (!(error instanceof PenHttpStreamEvictedError) || input.keepPartial === true) throw error;
    return fetchPenToSinkOnce(fenced, cacheEpoch);
  }
}

async function fetchPenToSinkOnce(
  input: FetchPenToSinkInput,
  cacheEpoch: number = testCacheResetEpoch,
): Promise<PenModule.FetchToSinkResult> {
  assertPenHttpTunnelEnabled();
  assertTestCacheEpochCurrent(cacheEpoch);
  const fence = input.ownerFence ?? ownerFence(input.target);
  const path = extractPenRequestPath(input.path);
  const headers = extractForwardableHeaders(input.headers);
  return withPenHttpConcurrencySlot(
    {
      signal: input.signal,
      priority: input.priority,
      lane: input.lane,
      onWaiter: input.onSlotWaiter,
    },
    async () => {
      assertTestCacheEpochCurrent(cacheEpoch);
      assertOwnerCurrent(fence);
      let tracked: InFlightPenHttpFetch | null = null;
      try {
        const { value } = await runPenHttpRequest(
          {
            target: input.target,
            timeoutMs: input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
            signal: input.signal,
            fence,
            kind: "fetch",
            canceled: () => tracked?.evicted === true,
            cacheEpoch,
          },
          ({ backend, node, owner }) => {
            if (tracked !== null) inFlightPenHttpFetches.delete(tracked);
            tracked = {
              startedAtMs: Date.now(),
              evicted: false,
              cancel: () => {
                void backend.cancelOpen(node.requestId).catch(() => undefined);
              },
            };
            inFlightPenHttpFetches.add(tracked);
            return backend.fetchToSink({
              ...node,
              ...owner,
              method: input.method ?? "GET",
              path,
              sinkPath: input.sinkPath,
              ...(headers !== undefined ? { headers } : {}),
              ...(input.maxBytes !== undefined ? { maxBytes: input.maxBytes } : {}),
              ...(input.keepPartial !== undefined ? { keepPartial: input.keepPartial } : {}),
              ...(input.appendOn206 !== undefined ? { appendOn206: input.appendOn206 } : {}),
            });
          },
        );
        return value;
      } catch (error) {
        // A signed-out owner wins over the resume path's eviction: it is never retried.
        if (
          !(error instanceof PenOwnerRetiredError) &&
          (tracked as InFlightPenHttpFetch | null)?.evicted === true &&
          input.signal?.aborted !== true
        ) {
          throw new PenHttpStreamEvictedError();
        }
        throw error;
      } finally {
        if (tracked !== null) inFlightPenHttpFetches.delete(tracked);
      }
    },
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
  readonly priority?: PenHttpPriority;
  readonly lane?: PenHttpLane;
  readonly onProgress?: (progress: { readonly bytesSent: number; readonly totalBytes: number }) => void;
}): Promise<PenModule.UploadResult> {
  assertPenHttpTunnelEnabled();
  return uploadPenFileFenced(input, ownerFence(input.target), testCacheResetEpoch);
}

type UploadPenFileInput = Parameters<typeof uploadPenFile>[0];

// The fence is taken by the public entry point before any await, so a body spilled to disk first still
// goes out only under the owner generation the caller saw.
function uploadPenFileFenced(
  input: UploadPenFileInput,
  fence: PenOwnerFence,
  cacheEpoch: number = testCacheResetEpoch,
): Promise<PenModule.UploadResult> {
  const path = extractPenRequestPath(input.path);
  const headers = extractForwardableHeaders(input.headers);
  return withPenHttpConcurrencySlot(
    { signal: input.signal, priority: input.priority ?? "high", lane: input.lane ?? "default" },
    async () => {
      assertTestCacheEpochCurrent(cacheEpoch);
      assertOwnerCurrent(fence);
      const { value } = await runPenHttpRequest(
        {
          target: input.target,
          timeoutMs: input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
          signal: input.signal,
          fence,
          kind: "upload",
          cacheEpoch,
        },
        ({ backend, node, owner }) =>
          backend.upload(
            {
              ...node,
              ...owner,
              method: input.method ?? "POST",
              path,
              sourcePath: input.sourcePath,
              ...(headers !== undefined ? { headers } : {}),
            },
            input.onProgress
              ? ({ bytesSent, totalBytes }) => input.onProgress?.({ bytesSent, totalBytes })
              : undefined,
          ),
      );
      return value;
    },
  );
}

/**
 * Whether a text body fits inline in the request JSON. The JSON string escapes control characters
 * (up to 6 bytes for one code unit), so the escaped UTF-8 size is what counts against the inline cap.
 */
function textBodyFitsInline(text: string): boolean {
  // Upper bound: one UTF-16 code unit becomes at most 6 bytes once escaped and UTF-8 encoded.
  if (text.length * 6 <= PEN_UPLOAD_INLINE_MAX_BYTES) return true;
  // Lower bound: the escaped UTF-8 form is never shorter than the code unit count.
  if (text.length > PEN_UPLOAD_INLINE_MAX_BYTES) return false;
  return new TextEncoder().encode(JSON.stringify(text)).byteLength <= PEN_UPLOAD_INLINE_MAX_BYTES;
}

async function uploadSpilledPenBody(
  input: {
    readonly target: Goat2PenConnectionTarget;
    readonly path: string;
    readonly method?: PenModule.HttpUploadMethod;
    readonly headers?: Record<string, string>;
    readonly timeoutMs?: number;
    readonly signal?: AbortSignal;
    readonly priority?: PenHttpPriority;
    readonly onProgress?: (progress: { readonly bytesSent: number; readonly totalBytes: number }) => void;
  },
  fence: PenOwnerFence,
  cacheEpoch: number,
  write: (file: InstanceType<typeof import("expo-file-system").File>) => Promise<void> | void,
): Promise<PenModule.UploadResult> {
  throwIfAborted(input.signal);
  assertTestCacheEpochCurrent(cacheEpoch);
  const { File, Paths } = await loadExpoFileSystem();
  throwIfAborted(input.signal);
  assertTestCacheEpochCurrent(cacheEpoch);
  assertOwnerCurrent(fence);
  const spillFile = new File(Paths.cache, `${PEN_HTTP_UPLOAD_SPILL_PREFIX}${nextRequestId()}`);
  try {
    await write(spillFile);
    throwIfAborted(input.signal);
    assertTestCacheEpochCurrent(cacheEpoch);
    assertOwnerCurrent(fence);
    return await uploadPenFileFenced(
      {
        target: input.target,
        path: input.path,
        sourcePath: spillFile.uri,
        method: input.method,
        headers: input.headers,
        timeoutMs: input.timeoutMs,
        signal: input.signal,
        priority: input.priority,
        onProgress: input.onProgress,
      },
      fence,
      cacheEpoch,
    );
  } finally {
    deleteFileBestEffort(spillFile);
  }
}

export async function uploadPenBody(input: {
  readonly target: Goat2PenConnectionTarget;
  readonly path: string;
  readonly bodyBytes?: Uint8Array;
  readonly bodyText?: string;
  readonly bodyBase64?: string;
  readonly method?: PenModule.HttpUploadMethod;
  readonly headers?: Record<string, string>;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
  readonly priority?: PenHttpPriority;
  readonly onProgress?: (progress: { readonly bytesSent: number; readonly totalBytes: number }) => void;
}): Promise<PenModule.UploadResult> {
  assertPenHttpTunnelEnabled();
  const cacheEpoch = testCacheResetEpoch;
  // Taken before any await: neither the spill write nor the concurrency slot may move the request
  // onto a newer owner generation.
  const fence = ownerFence(input.target);
  // fetch() semantics: the body is captured when the request starts, so later caller writes to the
  // same buffer cannot change what is sent.
  const bodyBytes = input.bodyBytes?.slice();
  if (bodyBytes !== undefined && bodyBytes.byteLength > PEN_UPLOAD_INLINE_MAX_BYTES) {
    return uploadSpilledPenBody(input, fence, cacheEpoch, (file) => file.write(bodyBytes));
  }
  if (input.bodyText !== undefined && !textBodyFitsInline(input.bodyText)) {
    const text = input.bodyText;
    return uploadSpilledPenBody(input, fence, cacheEpoch, (file) => file.write(text));
  }
  if (
    input.bodyBase64 !== undefined &&
    estimateBase64ByteSize(input.bodyBase64) > PEN_UPLOAD_INLINE_MAX_BYTES
  ) {
    const base64 = input.bodyBase64;
    return uploadSpilledPenBody(input, fence, cacheEpoch, (file) => file.write(base64, { encoding: "base64" }));
  }

  const path = extractPenRequestPath(input.path);
  const headers = extractForwardableHeaders(input.headers);
  return withPenHttpConcurrencySlot(
    { signal: input.signal, priority: input.priority ?? "high", lane: "default" },
    async () => {
      assertTestCacheEpochCurrent(cacheEpoch);
      assertOwnerCurrent(fence);
      const { value } = await runPenHttpRequest(
        {
          target: input.target,
          timeoutMs: input.timeoutMs ?? DEFAULT_PEN_HTTP_TIMEOUT_MS,
          signal: input.signal,
          fence,
          kind: "upload",
          cacheEpoch,
        },
        ({ backend, node, owner }) => {
          const onProgress = input.onProgress
            ? ({ bytesSent, totalBytes }: PenModule.UploadProgressEvent) =>
                input.onProgress?.({ bytesSent, totalBytes })
            : undefined;
          if (bodyBytes !== undefined && typeof backend.uploadBytes === "function") {
            return backend.uploadBytes(
              {
                ...node,
                ...owner,
                method: input.method ?? "POST",
                path,
                ...(headers !== undefined ? { headers } : {}),
              },
              bodyBytes,
              onProgress,
            );
          }
          const bodyBase64 =
            input.bodyBase64 ??
            (bodyBytes !== undefined ? uint8ArrayToBase64(bodyBytes) : undefined);
          return backend.upload(
            {
              ...node,
              ...owner,
              method: input.method ?? "POST",
              path,
              ...(input.bodyText !== undefined ? { bodyText: input.bodyText } : {}),
              ...(bodyBase64 !== undefined ? { bodyBase64 } : {}),
              ...(headers !== undefined ? { headers } : {}),
            },
            onProgress,
          );
        },
      );
      return value;
    },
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

interface InFlightAssetFetch {
  readonly promise: Promise<string>;
  priority: PenHttpPriority;
  promoteSlot?: (priority: PenHttpPriority) => void;
}

const inFlightAssetFetches = new Map<string, InFlightAssetFetch>();

export function promotePenAssetFetch(
  target: Goat2PenConnectionTarget,
  relativeUrl: string,
  priority: PenHttpPriority,
): void {
  try {
    const path = extractPenRequestPath(relativeUrl);
    const fence = ownerFence(target);
    const flightKey = assetFlightKey(fence, mediaRouteKey(fence, target.nodeId, canonicalAssetCachePath(path)));
    const existing = inFlightAssetFetches.get(flightKey);
    if (existing === undefined) return;
    if (PEN_HTTP_PRIORITY_RANK[priority] > PEN_HTTP_PRIORITY_RANK[existing.priority]) {
      existing.priority = priority;
      existing.promoteSlot?.(priority);
    }
  } catch {
    // Ignore malformed paths during opportunistic visibility promotion.
  }
}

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
  /** When this launch last returned the file (Date.now()); 0 for a file only found on disk. */
  readonly usedAt: number;
}

interface MediaCachePool {
  /** LRU order, oldest first. Files found on disk at launch are keyed by their URI until a request claims them. */
  readonly entries: Map<string, MediaCacheEntry>;
  /** The entry key that tracks each cache file, so one file is never counted twice. */
  readonly keysByUri: Map<string, string>;
  totalBytes: number;
  maxEntries: number;
  maxBytes: number;
  sweptStalePartFiles: boolean;
}

function createMediaCachePool(maxEntries: number, maxBytes: number): MediaCachePool {
  return {
    entries: new Map<string, MediaCacheEntry>(),
    keysByUri: new Map<string, string>(),
    totalBytes: 0,
    maxEntries,
    maxBytes,
    sweptStalePartFiles: false,
  };
}

const imageMediaCachePool = createMediaCachePool(
  DEFAULT_IMAGE_CACHE_MAX_ENTRIES,
  DEFAULT_IMAGE_CACHE_MAX_BYTES,
);
const videoMediaCachePool = createMediaCachePool(
  DEFAULT_VIDEO_CACHE_MAX_ENTRIES,
  DEFAULT_VIDEO_CACHE_MAX_BYTES,
);
const activeResumeFileNames = new Set<string>();
/** Cache files a running download writes or replaces, by writer count; the trims never delete them. */
const activeSinkUris = new Map<string, number>();
const MAX_REGISTERED_MEDIA_PROXY_URLS = 64;
interface RegisteredMediaProxyUrl {
  readonly url: string;
  readonly ref: string;
  /** The backend that serves the URL, and the Rust activation it was registered under. */
  readonly backend: "rust";
  readonly activationId: number | null;
}

/** Loopback media URLs by mediaRouteKey (phone key reference, its epoch, node and path), with their reference. */
const registeredMediaProxyUrls = new Map<string, RegisteredMediaProxyUrl>();

/** A cached URL is reused only while the Rust activation it was registered under runs. */
function usableMediaProxyUrl(entry: RegisteredMediaProxyUrl): boolean {
  return entry.activationId !== null && penServiceActivation("httpMedia") === entry.activationId;
}

function mediaRouteKey(fence: PenOwnerFence, nodeId: string, path: string): string {
  return `${fence.ref}\u0000${fence.epoch}\u0000${fence.machineKey}\u0000${nodeId}:${path}`;
}

// Older builds shared filenames between accounts and self pairings. Neither can trust
// those files after an upgrade. Bind both to their actual keys, even after a restart.
async function assetDigest(
  fence: PenOwnerFence,
  nodeId: string,
  path: string,
  cacheEpoch: number = testCacheResetEpoch,
): Promise<string> {
  const [secretStore, crypto] = await Promise.all([loadSecretStore(), loadCrypto()]);
  assertTestCacheEpochCurrent(cacheEpoch);
  assertOwnerCurrent(fence);
  const key = await secretStore.getItemAsync(fence.ref);
  assertTestCacheEpochCurrent(cacheEpoch);
  assertOwnerCurrent(fence);
  if (!key) throw new Error("This device's connection key is unavailable.");
  return crypto.digestStringAsync(
    crypto.CryptoDigestAlgorithm.SHA256,
    JSON.stringify(["pen-media-v2", fence.ref, key, nodeId, fence.machineKey, path]),
  );
}

/** In-flight download key: a retired epoch's download is never joined by a newer request. */
function assetFlightKey(fence: PenOwnerFence, cacheKey: string): string {
  return `${fence.ref}\u0000${fence.epoch}\u0000${cacheKey}`;
}
let cachedFileCtor: typeof import("expo-file-system").File | null = null;

function mediaCachePoolForKind(kind: PenMediaKind): MediaCachePool {
  return kind === "video" ? videoMediaCachePool : imageMediaCachePool;
}

/** Configures mobile media cache bounds for deterministic unit tests. */
export function setPenMediaCacheLimitsForTests(limits?: {
  readonly maxEntries?: number;
  readonly maxBytes?: number;
  readonly image?: { readonly maxEntries?: number; readonly maxBytes?: number };
  readonly video?: { readonly maxEntries?: number; readonly maxBytes?: number };
}): void {
  imageMediaCachePool.maxEntries =
    limits?.image?.maxEntries ?? limits?.maxEntries ?? DEFAULT_IMAGE_CACHE_MAX_ENTRIES;
  imageMediaCachePool.maxBytes =
    limits?.image?.maxBytes ?? limits?.maxBytes ?? DEFAULT_IMAGE_CACHE_MAX_BYTES;
  videoMediaCachePool.maxEntries = limits?.video?.maxEntries ?? DEFAULT_VIDEO_CACHE_MAX_ENTRIES;
  videoMediaCachePool.maxBytes = limits?.video?.maxBytes ?? DEFAULT_VIDEO_CACHE_MAX_BYTES;
}

let expoFileSystemPromise: Promise<typeof import("expo-file-system")> | null = null;

function loadExpoFileSystem() {
  expoFileSystemPromise ??= loadFileSystem().then(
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

function resetMediaCachePool(pool: MediaCachePool, maxEntries: number, maxBytes: number): void {
  pool.entries.clear();
  pool.keysByUri.clear();
  pool.totalBytes = 0;
  pool.maxEntries = maxEntries;
  pool.maxBytes = maxBytes;
  pool.sweptStalePartFiles = false;
}

/** Clears in-memory media cache LRU tracking and fences any in-flight tasks between unit tests. */
export function resetPenMediaCacheForTests(): void {
  testCacheResetEpoch += 1;
  activePenHttpStreams = 0;
  activePenHttpVideoStreams = 0;
  penHttpSlotSequence = 0;
  while (penHttpSlotQueue.length > 0) {
    penHttpSlotQueue.shift()?.abort();
  }
  inFlightPenHttpFetches.clear();
  inFlightAssetFetches.clear();
  penOwnerEpochs.clear();
  ownerRequests.clear();
  activeResumeFileNames.clear();
  activeSinkUris.clear();
  registeredMediaProxyUrls.clear();
  mediaDiskTrim = null;
  resetMediaCachePool(
    imageMediaCachePool,
    DEFAULT_IMAGE_CACHE_MAX_ENTRIES,
    DEFAULT_IMAGE_CACHE_MAX_BYTES,
  );
  resetMediaCachePool(
    videoMediaCachePool,
    DEFAULT_VIDEO_CACHE_MAX_ENTRIES,
    DEFAULT_VIDEO_CACHE_MAX_BYTES,
  );
  cachedFileCtor = null;
  expoFileSystemPromise = null;
}

function peekPoolCacheEntry(pool: MediaCachePool, cacheKey: string): string | null {
  const entry = pool.entries.get(cacheKey);
  if (entry === undefined) return null;
  if (cachedFileCtor !== null) {
    const file = new cachedFileCtor(entry.uri);
    if (!file.exists || (typeof file.size === "number" && file.size <= 0)) {
      forgetMediaCacheEntry(pool, cacheKey, entry);
      return null;
    }
  }
  return entry.uri;
}

/**
 * Synchronously checks whether a Pen asset is already present in the local disk cache so
 * remounted media views can render on frame 0 without flashing a loading state, while evicting
 * any entry whose backing cache file was purged by the OS.
 */
export function peekPenAssetCache(
  target: Goat2PenConnectionTarget,
  relativeUrl: string,
  mimeType?: string,
): string | null {
  try {
    const path = extractPenRequestPath(relativeUrl);
    const cacheKey = mediaRouteKey(ownerFence(target), target.nodeId, canonicalAssetCachePath(path));
    const primary = mediaCachePoolForKind(classifyPenMediaKind(path, mimeType));
    const hit = peekPoolCacheEntry(primary, cacheKey);
    if (hit !== null) return hit;
    const secondary = primary === videoMediaCachePool ? imageMediaCachePool : videoMediaCachePool;
    return peekPoolCacheEntry(secondary, cacheKey);
  } catch {
    return null;
  }
}

function forgetMediaCacheEntry(pool: MediaCachePool, key: string, entry: MediaCacheEntry): void {
  pool.entries.delete(key);
  if (pool.keysByUri.get(entry.uri) === key) pool.keysByUri.delete(entry.uri);
  pool.totalBytes = Math.max(0, pool.totalBytes - entry.bytes);
}

function touchMediaCacheEntry(
  pool: MediaCachePool,
  cacheKey: string,
  uri: string,
  bytes: number,
): void {
  const previous = pool.entries.get(cacheKey);
  if (previous !== undefined) forgetMediaCacheEntry(pool, cacheKey, previous);
  // The same file can be tracked under another key: found on disk at launch, or an older epoch.
  const otherKey = pool.keysByUri.get(uri);
  const other = otherKey === undefined ? undefined : pool.entries.get(otherKey);
  if (otherKey !== undefined && other !== undefined) forgetMediaCacheEntry(pool, otherKey, other);
  const normalizedBytes = Math.max(0, Number.isFinite(bytes) ? Math.trunc(bytes) : 0);
  pool.entries.set(cacheKey, { uri, bytes: normalizedBytes, usedAt: Date.now() });
  pool.keysByUri.set(uri, cacheKey);
  pool.totalBytes += normalizedBytes;
}

/**
 * Deletes least recently used files until the pool fits its caps, skipping protected entries and
 * files a download is writing; returns how many files it deleted.
 */
function evictMediaCacheIfNeeded(
  pool: MediaCachePool,
  isProtected: (key: string, entry: MediaCacheEntry) => boolean,
  FileCtor: typeof import("expo-file-system").File,
): number {
  let deleted = 0;
  for (const [key, entry] of pool.entries) {
    if (pool.entries.size <= pool.maxEntries && pool.totalBytes <= pool.maxBytes) {
      break;
    }
    if (isProtected(key, entry) || activeSinkUris.has(entry.uri)) continue;
    forgetMediaCacheEntry(pool, key, entry);
    if (deleteFileBestEffort(new FileCtor(entry.uri))) deleted += 1;
  }
  return deleted;
}

/** Deletes the file if it exists; true when a file was deleted. */
function deleteFileBestEffort(file: { readonly exists: boolean; delete(): void }): boolean {
  try {
    if (!file.exists) return false;
    file.delete();
    return true;
  } catch {
    // Best-effort cleanup of failed or partial downloads.
    return false;
  }
}

function isStrongETag(value: string | undefined): value is string {
  if (!value) return false;
  const trimmed = value.trim();
  return trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"') && !/[\r\n\0]/.test(trimmed);
}

async function readStrongETagSidecar(file: InstanceType<typeof import("expo-file-system").File>): Promise<string | null> {
  try {
    if (!file.exists) return null;
    const raw =
      typeof file.text === "function"
        ? await file.text()
        : new TextDecoder().decode(await file.bytes());
    const trimmed = raw.trim();
    return isStrongETag(trimmed) ? trimmed : null;
  } catch {
    return null;
  }
}

function sweepStalePartFilesOnce(
  pool: MediaCachePool,
  cacheDir: InstanceType<typeof import("expo-file-system").Directory>,
  FileCtor: typeof import("expo-file-system").File,
): void {
  if (pool.sweptStalePartFiles) return;
  pool.sweptStalePartFiles = true;
  if (typeof cacheDir.list !== "function") return;
  const activePartMarker = `.part-${requestPrefix}-`;
  try {
    for (const entry of cacheDir.list()) {
      if (!(entry instanceof FileCtor)) continue;
      const name = typeof entry.name === "string" ? entry.name : (entry.uri.split("/").at(-1) ?? "");
      if (activeResumeFileNames.has(name)) continue;
      if (
        (name.includes(".part-") && !name.includes(activePartMarker)) ||
        name.includes(".resume-")
      ) {
        deleteFileBestEffort(entry);
      }
    }
  } catch {
    // Best-effort cleanup of orphaned staging files left behind by an earlier killed process.
  }
}

export interface PenMediaDiskTrim {
  /** Files deleted: orphaned staging and response files, expired or empty media, and LRU overflow. */
  readonly deletedFiles: number;
  /** Bytes of cached media the image and video pools track after the trim. */
  readonly trackedBytes: number;
}

/** Entry keys for files found on disk; a request for the same file re-keys it to its cache key. */
const DISK_ENTRY_KEY_PREFIX = "disk\u0000";

function cacheFileName(entry: { readonly uri: string; readonly name?: unknown }): string {
  return typeof entry.name === "string" ? entry.name : (entry.uri.split("/").at(-1) ?? "");
}

/**
 * Rebuilds one pool's LRU from the files in its directory and trims it: deletes staging files an
 * earlier process left, empty files and files older than maxAgeMs that this launch has not used,
 * forgets tracked files the OS purged, then deletes the oldest files until the caps hold. Files
 * found on disk count as older than every file this launch used, oldest modification first.
 */
function trimMediaCacheDirectory(
  pool: MediaCachePool,
  directory: InstanceType<typeof import("expo-file-system").Directory>,
  FileCtor: typeof import("expo-file-system").File,
  now: number,
  maxAgeMs: number,
): number {
  pool.sweptStalePartFiles = true;
  if (typeof directory.list !== "function") return 0;
  let listed: ReturnType<typeof directory.list>;
  try {
    listed = directory.list();
  } catch {
    return 0;
  }
  let deleted = 0;
  const listedUris = new Set<string>();
  const found: Array<{ readonly uri: string; readonly bytes: number; readonly modifiedAt: number }> = [];
  const activePartMarker = `.part-${requestPrefix}-`;
  for (const entry of listed) {
    if (!(entry instanceof FileCtor)) continue;
    const name = cacheFileName(entry);
    listedUris.add(entry.uri);
    if (activeSinkUris.has(entry.uri) || activeResumeFileNames.has(name)) continue;
    if (name.includes(".part-") || name.includes(".resume-")) {
      if (!name.includes(activePartMarker) && deleteFileBestEffort(entry)) deleted += 1;
      continue;
    }
    const bytes = typeof entry.size === "number" ? entry.size : 0;
    const modifiedAt = typeof entry.modificationTime === "number" ? entry.modificationTime : now;
    const trackedKey = pool.keysByUri.get(entry.uri);
    const usedThisLaunch = trackedKey !== undefined && !trackedKey.startsWith(DISK_ENTRY_KEY_PREFIX);
    if (bytes <= 0 || (!usedThisLaunch && now - modifiedAt > maxAgeMs)) {
      const tracked = trackedKey === undefined ? undefined : pool.entries.get(trackedKey);
      if (trackedKey !== undefined && tracked !== undefined) forgetMediaCacheEntry(pool, trackedKey, tracked);
      if (deleteFileBestEffort(entry)) deleted += 1;
      continue;
    }
    const tracked = trackedKey === undefined ? undefined : pool.entries.get(trackedKey);
    if (trackedKey === undefined || tracked === undefined) {
      found.push({ uri: entry.uri, bytes, modifiedAt });
    } else if (tracked.bytes !== bytes) {
      // The size on disk wins over the size recorded when the file was returned.
      pool.totalBytes = Math.max(0, pool.totalBytes - tracked.bytes) + bytes;
      pool.entries.set(trackedKey, { ...tracked, bytes });
    }
  }
  forgetUnlistedMediaFiles(pool, listedUris);
  found.sort((left, right) => left.modifiedAt - right.modifiedAt);
  const tracked = [...pool.entries];
  pool.entries.clear();
  for (const file of found) {
    const key = `${DISK_ENTRY_KEY_PREFIX}${file.uri}`;
    pool.entries.set(key, { uri: file.uri, bytes: file.bytes, usedAt: 0 });
    pool.keysByUri.set(file.uri, key);
    pool.totalBytes += file.bytes;
  }
  for (const [key, entry] of tracked) pool.entries.set(key, entry);
  // A file a view may still show or play stays, even over the caps: the newest one this launch
  // used (which can be larger than a whole cap) and any used in the last few minutes. A file only
  // found on disk has no viewer. The next trim or fetch catches up.
  let newestKey: string | null = null;
  for (const key of pool.entries.keys()) {
    if (!key.startsWith(DISK_ENTRY_KEY_PREFIX)) newestKey = key;
  }
  const recentSince = Date.now() - PEN_MEDIA_RECENT_USE_MS;
  return (
    deleted +
    evictMediaCacheIfNeeded(pool, (key, entry) => key === newestKey || entry.usedAt >= recentSince, FileCtor)
  );
}

/** Forgets tracked files that are no longer on disk (the OS can purge Caches), except active writes. */
function forgetUnlistedMediaFiles(pool: MediaCachePool, listedUris: ReadonlySet<string>): void {
  for (const [key, entry] of pool.entries) {
    if (!listedUris.has(entry.uri) && !activeSinkUris.has(entry.uri)) {
      forgetMediaCacheEntry(pool, key, entry);
    }
  }
}

/** Deletes tunnelled response and upload spill files an earlier process left in the cache root when killed. */
function sweepOrphanResponseFiles(
  cacheDirectory: InstanceType<typeof import("expo-file-system").Directory>,
  FileCtor: typeof import("expo-file-system").File,
): number {
  if (typeof cacheDirectory.list !== "function") return 0;
  const ownRespPrefix = `pen-http-resp-${requestPrefix}-`;
  const ownReqPrefix = `${PEN_HTTP_UPLOAD_SPILL_PREFIX}${requestPrefix}-`;
  let deleted = 0;
  try {
    for (const entry of cacheDirectory.list()) {
      if (!(entry instanceof FileCtor)) continue;
      const name = cacheFileName(entry);
      const orphanResp = name.startsWith("pen-http-resp-") && !name.startsWith(ownRespPrefix);
      const orphanReq =
        name.startsWith(PEN_HTTP_UPLOAD_SPILL_PREFIX) && !name.startsWith(ownReqPrefix);
      if (orphanResp || orphanReq) {
        if (deleteFileBestEffort(entry)) deleted += 1;
      }
    }
  } catch {
    // Best-effort cleanup; the next trim tries again.
  }
  return deleted;
}

let mediaDiskTrim: Promise<PenMediaDiskTrim> | null = null;

/**
 * Trims the Pen media cache on disk. The image and video pools start empty in every process, so
 * without this the files of earlier launches stayed forever: a phone measured 366 MB in 1,086
 * files. Runs once after launch settles and again on memory warnings and backgrounding; calls
 * while a trim runs share it.
 */
export function trimPenMediaDiskCache(options?: {
  readonly now?: number;
  readonly maxAgeMs?: number;
}): Promise<PenMediaDiskTrim> {
  mediaDiskTrim ??= (async () => {
    const { Directory, File, Paths } = await loadExpoFileSystem();
    const now = options?.now ?? Date.now();
    const maxAgeMs = options?.maxAgeMs ?? PEN_MEDIA_CACHE_MAX_AGE_MS;
    let deletedFiles = sweepOrphanResponseFiles(new Directory(Paths.cache), File);
    const cacheRoot = new Directory(Paths.cache, PEN_MEDIA_CACHE_DIRECTORY);
    const videoDirectory = new Directory(cacheRoot, PEN_VIDEO_CACHE_SUBDIRECTORY);
    if (cacheRoot.exists !== false) {
      deletedFiles += trimMediaCacheDirectory(imageMediaCachePool, cacheRoot, File, now, maxAgeMs);
    } else {
      forgetUnlistedMediaFiles(imageMediaCachePool, new Set());
    }
    if (cacheRoot.exists !== false && videoDirectory.exists !== false) {
      deletedFiles += trimMediaCacheDirectory(videoMediaCachePool, videoDirectory, File, now, maxAgeMs);
    } else {
      forgetUnlistedMediaFiles(videoMediaCachePool, new Set());
    }
    return {
      deletedFiles,
      trackedBytes: imageMediaCachePool.totalBytes + videoMediaCachePool.totalBytes,
    };
  })().finally(() => {
    mediaDiskTrim = null;
  });
  return mediaDiskTrim;
}

/**
 * For memory warnings and backgrounding: forgets cache entries whose files are gone and trims the
 * disk cache to its age and size caps. Never rejects; null when the file system is unavailable.
 */
export async function evictMediaMemoryAndStaleDiskCache(): Promise<PenMediaDiskTrim | null> {
  try {
    return await trimPenMediaDiskCache();
  } catch (error) {
    console.warn("[pen-media] could not trim the media cache", error);
    return null;
  }
}

registerMemoryTrimHook("pen-media-cache", () => evictMediaMemoryAndStaleDiskCache());

function parseContentRangeHeader(
  header: string | undefined,
): { readonly start: number; readonly end: number; readonly total: number } | null {
  if (!header) return null;
  const match = /^bytes\s+(\d+)-(\d+)\/(\d+)$/i.exec(header.trim());
  if (!match) return null;
  const start = Number(match[1]);
  const end = Number(match[2]);
  const total = Number(match[3]);
  if (
    !Number.isSafeInteger(start) ||
    !Number.isSafeInteger(end) ||
    !Number.isSafeInteger(total) ||
    start < 0 ||
    end < start ||
    end >= total
  ) {
    return null;
  }
  return { start, end, total };
}

function headerValueCaseInsensitive(
  headers: Record<string, string> | undefined,
  name: string,
): string | undefined {
  if (!headers) return undefined;
  const target = name.toLowerCase();
  for (const [key, value] of Object.entries(headers)) {
    if (key.toLowerCase() === target) return value;
  }
  return undefined;
}

/**
 * Fetches a Pen-served asset (such as a markdown image or workspace media file) into the local
 * cache via `Pen.fetchToSink` and returns its local `file://` URI so native media views never
 * attempt to load `http://pen.invalid`.
 *
 * Uses separate image and video caches, reserves a fast non-video concurrency slot so large
 * videos never block images/previews, prioritizes visible items, and supports progress-based
 * idle timeouts with HTTP Range 206 resume after transient drops.
 */
export async function fetchPenAssetToCache(input: {
  readonly target: Goat2PenConnectionTarget;
  readonly relativeUrl: string;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
  readonly priority?: PenHttpPriority;
  readonly mediaKind?: PenMediaKind;
  readonly mimeType?: string;
}): Promise<string> {
  assertPenHttpTunnelEnabled();
  throwIfAborted(input.signal);
  const cacheEpoch = testCacheResetEpoch;
  const fence = ownerFence(input.target);
  const path = extractPenRequestPath(input.relativeUrl);
  const kind = input.mediaKind ?? classifyPenMediaKind(path, input.mimeType);
  const pool = mediaCachePoolForKind(kind);
  const lane: PenHttpLane = kind === "video" ? "video" : "default";
  const initialPriority: PenHttpPriority = input.priority ?? "normal";
  const canonicalPath = canonicalAssetCachePath(path);
  const cacheKey = mediaRouteKey(fence, input.target.nodeId, canonicalPath);
  const flightKey = assetFlightKey(fence, cacheKey);
  const existing = inFlightAssetFetches.get(flightKey);
  if (existing !== undefined) {
    if (PEN_HTTP_PRIORITY_RANK[initialPriority] > PEN_HTTP_PRIORITY_RANK[existing.priority]) {
      existing.priority = initialPriority;
      existing.promoteSlot?.(initialPriority);
    }
    const uri = await awaitWithSignal(existing.promise, input.signal);
    assertOwnerCurrent(fence);
    return uri;
  }

  const record: InFlightAssetFetch = {
    priority: initialPriority,
    promise: Promise.resolve(""),
  };

  const task = (async () => {
    const [{ Directory, File, Paths }, digest] = await Promise.all([
      loadExpoFileSystem(),
      assetDigest(fence, input.target.nodeId, canonicalPath, cacheEpoch),
    ]);
    assertTestCacheEpochCurrent(cacheEpoch);
    assertOwnerCurrent(fence);
    const cacheRoot = new Directory(Paths.cache, PEN_MEDIA_CACHE_DIRECTORY);
    cacheRoot.create({ idempotent: true, intermediates: true });
    const cacheDir =
      kind === "video" ? new Directory(cacheRoot, PEN_VIDEO_CACHE_SUBDIRECTORY) : cacheRoot;
    if (kind === "video") {
      cacheDir.create({ idempotent: true, intermediates: true });
    }
    sweepStalePartFilesOnce(pool, cacheDir, File);
    const fileName = `${digest}${safeExtensionFromPath(path)}`;
    const sinkFile = new File(cacheDir, fileName);
    if (sinkFile.exists) {
      const existingSize = typeof sinkFile.size === "number" ? sinkFile.size : 0;
      if (existingSize > 0) {
        const tracked = pool.entries.get(cacheKey);
        const sizeBytes = tracked?.bytes ?? existingSize;
        touchMediaCacheEntry(pool, cacheKey, sinkFile.uri, sizeBytes);
        evictMediaCacheIfNeeded(pool, (key) => key === cacheKey, File);
        return sinkFile.uri;
      }
      deleteFileBestEffort(sinkFile);
    }
    // Keep unfinished writes separate even if the same key is restored during this process.
    const resumeKey = fence.retirable ? assetFlightKey(fence, path) : path;
    const resumeFileName = `${fileName}.resume-${stableHashHex(resumeKey)}.part`;
    const etagFileName = `${resumeFileName}.etag`;
    const stagingFile = new File(cacheDir, resumeFileName);
    const etagFile = new File(cacheDir, etagFileName);
    const useStaging = typeof stagingFile.move === "function";
    const downloadTarget = useStaging ? stagingFile : sinkFile;
    if (useStaging) {
      activeResumeFileNames.add(resumeFileName);
      activeResumeFileNames.add(etagFileName);
    }

    const idleTimeoutMs =
      input.timeoutMs ?? (kind === "video" ? DEFAULT_PEN_HTTP_IDLE_TIMEOUT_MS : DEFAULT_PEN_HTTP_TIMEOUT_MS);
    let resumeAttempts = 0;
    let evictionRetries = 0;
    let restartedFromZero = false;
    let totalBytesWritten = 0;

    activeSinkUris.set(sinkFile.uri, (activeSinkUris.get(sinkFile.uri) ?? 0) + 1);
    try {
      while (true) {
        let resumeOffset =
          useStaging && stagingFile.exists && typeof stagingFile.size === "number" && stagingFile.size > 0
            ? stagingFile.size
            : 0;
        let resumeETag: string | null = null;
        if (resumeOffset > 0) {
          resumeETag = await readStrongETagSidecar(etagFile);
          // Never splice Range bytes onto a partial file without a strong ETag validator (RFC 9110 / GOAT 1 http.ts:279).
          if (resumeETag === null) {
            deleteFileBestEffort(stagingFile);
            deleteFileBestEffort(etagFile);
            resumeOffset = 0;
          }
        }
        const headers =
          resumeOffset > 0 && resumeETag !== null
            ? { Range: `bytes=${resumeOffset}-`, "If-Range": resumeETag }
            : undefined;
        let result: PenModule.FetchToSinkResult;
        try {
          assertTestCacheEpochCurrent(cacheEpoch);
          // Never bind the shared cache task to a single caller's AbortSignal.
          result = await fetchPenToSink({
            target: input.target,
            path,
            sinkPath: downloadTarget.uri,
            ...(headers !== undefined ? { headers } : {}),
            timeoutMs: idleTimeoutMs,
            priority: record.priority,
            lane,
            ...(useStaging
              ? { keepPartial: true, appendOn206: resumeOffset > 0 }
              : {}),
            onSlotWaiter: (promote) => {
              record.promoteSlot = promote;
              if (record.priority !== initialPriority) {
                promote(record.priority);
              }
            },
            ownerFence: fence,
          });
          assertTestCacheEpochCurrent(cacheEpoch);
        } catch (error) {
          record.promoteSlot = undefined;
          assertTestCacheEpochCurrent(cacheEpoch);
          if (error instanceof PenOwnerRetiredError) throw error;
          // Cancelled by the resume path: retry once from whatever the staging file holds.
          if (useStaging && error instanceof PenHttpStreamEvictedError && evictionRetries < 1) {
            evictionRetries += 1;
            continue;
          }
          const partialSize =
            useStaging && stagingFile.exists && typeof stagingFile.size === "number"
              ? stagingFile.size
              : 0;
          const partialETag = partialSize > 0 ? await readStrongETagSidecar(etagFile) : null;
          if (
            useStaging &&
            partialSize > resumeOffset &&
            partialETag !== null &&
            resumeAttempts < MAX_PEN_RESUME_ATTEMPTS &&
            !(error instanceof PenAssetHttpError) &&
            !(error instanceof Error && error.name === "AbortError")
          ) {
            resumeAttempts += 1;
            continue;
          }
          if (!useStaging || partialSize <= 0 || partialETag === null) {
            deleteFileBestEffort(downloadTarget);
            if (useStaging) {
              deleteFileBestEffort(etagFile);
              activeResumeFileNames.delete(resumeFileName);
              activeResumeFileNames.delete(etagFileName);
            }
          }
          throw error;
        }
        record.promoteSlot = undefined;

        if (result.status === 416 && useStaging && resumeOffset > 0 && !restartedFromZero) {
          deleteFileBestEffort(stagingFile);
          deleteFileBestEffort(etagFile);
          restartedFromZero = true;
          continue;
        }
        if (result.status < 200 || result.status >= 300) {
          deleteFileBestEffort(downloadTarget);
          if (useStaging) {
            deleteFileBestEffort(etagFile);
            activeResumeFileNames.delete(resumeFileName);
            activeResumeFileNames.delete(etagFileName);
          }
          throw new PenAssetHttpError(result.status);
        }

        if (useStaging && result.status === 206) {
          const parsedRange = parseContentRangeHeader(
            headerValueCaseInsensitive(result.headers, "content-range"),
          );
          const responseETag = headerValueCaseInsensitive(result.headers, "etag")?.trim();
          const actualSize = typeof stagingFile.size === "number" ? stagingFile.size : 0;
          const expectedEndSize = parsedRange !== null ? parsedRange.end + 1 : -1;
          const validatorOk =
            resumeOffset === 0
              ? isStrongETag(responseETag)
              : resumeETag !== null && isStrongETag(responseETag) && responseETag === resumeETag;
          // Guard against mutated files (ETag mismatch) or old native binaries that ignore appendOn206.
          if (
            !validatorOk ||
            parsedRange === null ||
            parsedRange.start !== resumeOffset ||
            (resumeOffset > 0 && actualSize !== expectedEndSize)
          ) {
            deleteFileBestEffort(stagingFile);
            deleteFileBestEffort(etagFile);
            if (!restartedFromZero) {
              restartedFromZero = true;
              continue;
            }
            activeResumeFileNames.delete(resumeFileName);
            activeResumeFileNames.delete(etagFileName);
            throw new PenAssetHttpError(result.status);
          }
          const nextOffset = parsedRange.end + 1;
          totalBytesWritten = nextOffset;
          if (nextOffset < parsedRange.total) {
            continue;
          }
          break;
        }

        totalBytesWritten =
          result.bytesWritten > 0
            ? result.bytesWritten
            : typeof downloadTarget.size === "number"
              ? downloadTarget.size
              : 0;
        break;
      }

      assertTestCacheEpochCurrent(cacheEpoch);
      assertOwnerCurrent(fence);
      if (useStaging) {
        deleteFileBestEffort(sinkFile);
        await stagingFile.move(sinkFile);
        assertTestCacheEpochCurrent(cacheEpoch);
        deleteFileBestEffort(etagFile);
        activeResumeFileNames.delete(resumeFileName);
        activeResumeFileNames.delete(etagFileName);
      }
      const writtenBytes =
        totalBytesWritten > 0
          ? totalBytesWritten
          : typeof sinkFile.size === "number"
            ? sinkFile.size
            : 0;
      assertTestCacheEpochCurrent(cacheEpoch);
      assertOwnerCurrent(fence);
      touchMediaCacheEntry(pool, cacheKey, sinkFile.uri, writtenBytes);
      evictMediaCacheIfNeeded(pool, (key) => key === cacheKey, File);
      return sinkFile.uri;
    } catch (error) {
      if (testCacheResetEpoch !== cacheEpoch) {
        throw error;
      }
      if (!useStaging) {
        deleteFileBestEffort(downloadTarget);
      } else {
        // A newer epoch can already have committed the same identity's file.
        if (penOwnerEpoch(fence.ref) === fence.epoch) deleteFileBestEffort(sinkFile);
        const partialSize =
          stagingFile.exists && typeof stagingFile.size === "number" ? stagingFile.size : 0;
        const partialETag = partialSize > 0 ? await readStrongETagSidecar(etagFile) : null;
        if (
          partialSize <= 0 ||
          partialETag === null ||
          error instanceof PenAssetHttpError ||
          error instanceof PenOwnerRetiredError
        ) {
          deleteFileBestEffort(stagingFile);
          deleteFileBestEffort(etagFile);
          activeResumeFileNames.delete(resumeFileName);
          activeResumeFileNames.delete(etagFileName);
        }
      }
      throw error;
    } finally {
      const writers = (activeSinkUris.get(sinkFile.uri) ?? 1) - 1;
      if (writers > 0) activeSinkUris.set(sinkFile.uri, writers);
      else activeSinkUris.delete(sinkFile.uri);
    }
  })().finally(() => {
    // Keep the shared download deduplicated until it actually finishes, even if an earlier
    // caller unmounts and aborts its wait signal.
    if (inFlightAssetFetches.get(flightKey)?.promise === task) {
      inFlightAssetFetches.delete(flightKey);
    }
  });
  // Prevent unhandled rejections if every awaiting caller aborted before the shared task failed.
  void task.catch(() => undefined);

  (record as { promise: Promise<string> }).promise = task;
  inFlightAssetFetches.set(flightKey, record);
  const uri = await awaitWithSignal(task, input.signal);
  assertOwnerCurrent(fence);
  return uri;
}

function trackRegisteredMediaProxyUrl(routeKey: string, entry: RegisteredMediaProxyUrl): void {
  registeredMediaProxyUrls.delete(routeKey);
  registeredMediaProxyUrls.set(routeKey, entry);
  while (registeredMediaProxyUrls.size > MAX_REGISTERED_MEDIA_PROXY_URLS) {
    const oldest = registeredMediaProxyUrls.keys().next().value;
    if (oldest === undefined) break;
    registeredMediaProxyUrls.delete(oldest);
  }
}

/**
 * Synchronously checks whether a Pen video/streamable asset is already available locally
 * (either fully cached on disk or registered on the loopback HTTP Range proxy).
 */
export function peekPenMediaStreamUrl(
  target: Goat2PenConnectionTarget,
  relativeUrl: string,
  mimeType?: string,
): string | null {
  const cached = peekPenAssetCache(target, relativeUrl, mimeType);
  if (cached !== null) return cached;
  try {
    const path = extractPenRequestPath(relativeUrl);
    const entry = registeredMediaProxyUrls.get(mediaRouteKey(ownerFence(target), target.nodeId, path));
    return entry !== undefined && usableMediaProxyUrl(entry) ? entry.url : null;
  } catch {
    return null;
  }
}

/**
 * Resolves a streamable URL for a Pen video asset so `expo-video` (`AVPlayer`/`ExoPlayer`) can
 * start playback on the first bytes via HTTP Range requests over the loopback Pen media proxy
 * without waiting for a full-file download.
 *
 * When the native binary does not yet expose `registerMediaProxyRoute` (e.g. older dev-client
 * builds before native rebuild), falls back cleanly to `fetchPenAssetToCache` without crashing.
 */
export async function resolvePenMediaStreamUrl(input: {
  readonly target: Goat2PenConnectionTarget;
  readonly relativeUrl: string;
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
  readonly priority?: PenHttpPriority;
  readonly mimeType?: string;
}): Promise<string> {
  assertPenHttpTunnelEnabled();
  throwIfAborted(input.signal);
  const cacheEpoch = testCacheResetEpoch;
  const fence = ownerFence(input.target);
  const path = extractPenRequestPath(input.relativeUrl);
  const cached = peekPenAssetCache(input.target, path, input.mimeType);
  if (cached !== null) return cached;

  const routeKey = mediaRouteKey(fence, input.target.nodeId, path);
  const existingProxy = registeredMediaProxyUrls.get(routeKey);
  if (existingProxy !== undefined && usableMediaProxyUrl(existingProxy)) {
    trackRegisteredMediaProxyUrl(routeKey, existingProxy);
    return existingProxy.url;
  }
  // A replaced entry is not unregistered: the proxy dedups routes, so a newer registration may share its URL.
  if (existingProxy !== undefined) registeredMediaProxyUrls.delete(routeKey);

  try {
    const { value: proxyUrl, prepared } = await runPenHttpRequest(
      {
        target: input.target,
        timeoutMs: input.timeoutMs ?? DEFAULT_PEN_HTTP_IDLE_TIMEOUT_MS,
        signal: input.signal,
        fence,
        kind: "route",
        cacheEpoch,
      },
      ({ backend, node, owner, mayProxy }) => {
        // An older native build cannot retire a loopback route: a retirable key's videos take the download path there.
        const hasNativeProxy =
          mayProxy &&
          typeof backend.registerMediaProxyRoute === "function" &&
          (typeof backend.isMediaProxyAvailable !== "function" || backend.isMediaProxyAvailable());
        return hasNativeProxy && backend.registerMediaProxyRoute !== undefined
          ? backend.registerMediaProxyRoute({ ...node, ...owner, path })
          : Promise.resolve(null);
      },
    );
    assertTestCacheEpochCurrent(cacheEpoch);
    assertOwnerCurrent(fence);
    throwIfAborted(input.signal);
    if (proxyUrl !== null && /^http:\/\/127\.0\.0\.1:\d+\/m\//.test(proxyUrl)) {
      trackRegisteredMediaProxyUrl(routeKey, {
        url: proxyUrl,
        ref: fence.ref,
        backend: prepared.backend.kind,
        activationId: prepared.backend.kind === "rust" ? prepared.ticket.activationId : null,
      });
      return proxyUrl;
    }
  } catch (error) {
    assertTestCacheEpochCurrent(cacheEpoch);
    if (error instanceof Error && error.name === "AbortError") throw error;
    if (error instanceof PenOwnerRetiredError) throw error;
    // A registration that failed because its owner was retired never falls back to a download.
    assertOwnerCurrent(fence);
    // Fall back to cached tunnel download if native proxy startup/registration fails.
  }

  assertTestCacheEpochCurrent(cacheEpoch);
  assertOwnerCurrent(fence);
  return fetchPenAssetToCache({
    target: input.target,
    relativeUrl: path,
    timeoutMs: input.timeoutMs,
    signal: input.signal,
    priority: input.priority,
    mediaKind: "video",
    mimeType: input.mimeType,
  });
}

function isTextResponse(
  result: PenModule.FetchToSinkResult,
  requestHeaders?: Record<string, string>,
): boolean {
  // A byte range may start or end inside a UTF-8 sequence. Keep encoded representations intact too.
  const encoding = headerValueCaseInsensitive(result.headers, "content-encoding");
  if (result.status === 206 || (encoding && encoding.toLowerCase() !== "identity")) return false;
  const contentType = result.contentType?.trim() || headerValueCaseInsensitive(result.headers, "content-type");
  const type = contentType || headerValueCaseInsensitive(requestHeaders, "accept");
  if (!type || type.includes(",")) return false;
  const mime = type.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  return (
    mime.startsWith("text/") ||
    mime === "application/json" ||
    mime === "application/xml" ||
    mime === "application/javascript" ||
    mime.endsWith("+json") ||
    mime.endsWith("+xml")
  );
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
    let bodyBytes: Uint8Array | undefined;
    const rawBody = init?.body;
    if (typeof rawBody === "string") {
      bodyText = rawBody;
    } else if (rawBody instanceof Uint8Array) {
      bodyBytes = rawBody;
    } else if (rawBody instanceof ArrayBuffer) {
      bodyBytes = new Uint8Array(rawBody);
    } else if (rawBody !== undefined && rawBody !== null && ArrayBuffer.isView(rawBody)) {
      bodyBytes = new Uint8Array(rawBody.buffer, rawBody.byteOffset, rawBody.byteLength);
    } else if (rawBody !== undefined && rawBody !== null) {
      throw new TypeError("Unsupported request body type.");
    }
    const result = await uploadPenBody({
      target,
      path,
      method,
      headers,
      bodyText,
      bodyBytes,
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
    // Mobile Response.text() maps buffer bytes directly to characters, including for json().
    let body: string | Uint8Array<ArrayBuffer> | null = null;
    if (hasBody && isTextResponse(result, headers)) {
      body = typeof TextDecoder === "function"
        ? new TextDecoder("utf-8").decode(await tempFile.bytes())
        : await tempFile.text();
    } else if (hasBody) {
      body = await tempFile.bytes();
    }
    return new Response(body?.length ? body : null, {
      status: result.status,
      headers: result.headers,
    });
  } finally {
    deleteFileBestEffort(tempFile);
  }
}
