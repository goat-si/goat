import { requireNativeModule } from "expo";

export type SocketPurpose = "machine" | "pairing";

export interface NodeOptions {
  noiseKey: string;
  requestId: string;
  nodeId: string;
  noisePub: string;
  relays: string[];
  service: string;
  timeoutMs: number;
}
export interface PairOptions extends NodeOptions { inviteSecret: string }
export interface SocketOptions extends NodeOptions { path: string; purpose?: SocketPurpose }
export type HttpFetchMethod = "GET" | "HEAD";
export type HttpUploadMethod = "POST" | "PUT" | "PATCH";
export interface FetchToSinkOptions extends NodeOptions {
  method?: HttpFetchMethod;
  path: string;
  headers?: Record<string, string>;
  sinkPath: string;
  maxBytes?: number;
}
export interface FetchToSinkResult {
  status: number;
  headers: Record<string, string>;
  contentType: string;
  bytesWritten: number;
}
export interface UploadOptions extends NodeOptions {
  method?: HttpUploadMethod;
  path: string;
  headers?: Record<string, string>;
  sourcePath?: string;
  bodyBase64?: string;
  bodyText?: string;
}
export interface UploadResult {
  status: number;
  headers: Record<string, string>;
  contentType: string;
  body: string;
}
export interface SocketMessage { socketId: string; text: string }
export interface SocketMessages { socketId: string; texts: ReadonlyArray<string> }
export interface SocketClose { socketId: string; code: number; reason: string; clean: boolean; error?: string }
type Subscription = { remove(): void };
interface NativeSocketOptions extends NodeOptions { path: string }
interface NativePen {
  allowedRelays(): Promise<string[]>;
  newIdentity(): Promise<{noiseKey: string; noisePub: string}>;
  noisePubFromKey(noiseKey: string): Promise<string>;
  cancelOpen(requestId: string): Promise<void>;
  pair(options: PairOptions): Promise<{pairingId: string; code: string; sas: string; handshakeHash: string}>;
  pairRequest(id: string, method: string, path: string, body: string, timeoutMs: number): Promise<{status: number; body: string}>;
  closePairing(id: string): Promise<void>;
  openSocket(options: NativeSocketOptions): Promise<string>;
  sendText(id: string, text: string): Promise<void>;
  closeSocket(id: string, code: number, reason: string): Promise<void>;
  fetchToSink(options: FetchToSinkOptions): Promise<FetchToSinkResult>;
  upload(options: UploadOptions): Promise<UploadResult>;
  addListener(event: "onSocketMessage", listener: (value: SocketMessage) => void): Subscription;
  addListener(event: "onSocketMessages", listener: (value: SocketMessages) => void): Subscription;
  addListener(event: "onSocketClose", listener: (value: SocketClose) => void): Subscription;
}
const native = requireNativeModule<NativePen>("GoatPen");
function checkKey(value: string, bytes: number): void {
  if (typeof value !== "string" || !/^[A-Za-z0-9_-]+$/.test(value) || value.length !== Math.ceil(bytes * 8 / 6)) throw new TypeError("invalid base64url key");
  // The unused bits of the final base64 digit must be zero.
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  const remainder = bytes % 3;
  if ((remainder === 1 && (alphabet.indexOf(value[value.length - 1]!) & 15) !== 0) || (remainder === 2 && (alphabet.indexOf(value[value.length - 1]!) & 3) !== 0)) throw new TypeError("noncanonical base64url key");
}
function checkNode(options: NodeOptions): void {
  checkKey(options.noiseKey, 32); checkKey(options.noisePub, 32);
  if (!Array.isArray(options.relays) || options.relays.length === 0 || options.relays.some((relay) => typeof relay !== "string" || relay.trim() === "" || relay.includes("\n"))) throw new TypeError("at least one relay is required");
  if (!Number.isInteger(options.timeoutMs) || options.timeoutMs < 1 || options.timeoutMs > 120000) throw new RangeError("timeoutMs must be 1..120000");
  if (!options.nodeId || !options.service) throw new TypeError("nodeId and service are required");
}
export const newIdentity = () => native.newIdentity();
export function noisePubFromKey(noiseKey: string) { checkKey(noiseKey, 32); return native.noisePubFromKey(noiseKey); }
export const MAX_ACTIVE_SOCKETS = 2;
export const MAX_PAIRING_SOCKETS = 1;
export const MAX_QUEUED_CHARS = 8 * 1024 * 1024;
export const BACKPRESSURE_CHUNK_BYTES = 64 * 1024;

export interface SocketBackpressureState {
  readonly queuedChars: number;
  readonly highWaterChars: number;
  readonly maxQueuedChars: number;
  readonly pressured: boolean;
}

const inFlight = new Set<string>();
const inFlightSocketOpens = new Set<string>();
const activeSockets = new Set<string>();
const inFlightPairingSocketOpens = new Set<string>();
const activePairingSockets = new Set<string>();
const outboundQueuedBytes = new Map<string, number>();
const outboundChains = new Map<string, Promise<void>>();

export function activeSocketCount(): number {
  return activeSockets.size + inFlightSocketOpens.size;
}

export function activePairingSocketCount(): number {
  return activePairingSockets.size + inFlightPairingSocketOpens.size;
}

export function getSocketBackpressure(id: string): SocketBackpressureState {
  const inbound = pendingMessages.get(id)?.bytes ?? 0;
  const outbound = outboundQueuedBytes.get(id) ?? 0;
  const queuedChars = inbound + outbound;
  return {
    queuedChars,
    highWaterChars: BACKPRESSURE_CHUNK_BYTES,
    maxQueuedChars: MAX_QUEUED_CHARS,
    pressured: queuedChars >= BACKPRESSURE_CHUNK_BYTES,
  };
}

function open<T>(requestId: string, start: () => Promise<T>): Promise<T> {
  if (typeof requestId !== "string" || !requestId.trim() || inFlight.has(requestId)) throw new TypeError("requestId must be non-empty and unique while in flight");
  inFlight.add(requestId);
  try { return Promise.resolve(start()).finally(() => { inFlight.delete(requestId); }); }
  catch (error) { inFlight.delete(requestId); throw error; }
}
export function cancelOpen(requestId: string) {
  inFlightSocketOpens.delete(requestId);
  inFlightPairingSocketOpens.delete(requestId);
  return native.cancelOpen(requestId);
}
export function allowedRelays() { return native.allowedRelays(); }
export function pair(options: PairOptions) { checkNode(options); checkKey(options.inviteSecret, 32); return open(options.requestId, () => native.pair(options)); }
export function pairRequest(id: string, method: "GET" | "POST", path: string, body: string, timeoutMs: number) {
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 120000) throw new RangeError("timeoutMs must be 1..120000");
  if (!path.startsWith("/") || path.startsWith("//")) throw new TypeError("invalid path");
  return native.pairRequest(id, method, path, body, timeoutMs);
}
export const closePairing = (id: string) => native.closePairing(id);
let enforceMachineSocketCap = process.env.EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP === "1";

export function isMachineSocketCapEnforced(): boolean {
  return enforceMachineSocketCap;
}

export function setEnforceMachineSocketCap(enabled: boolean): void {
  enforceMachineSocketCap = enabled;
}

const MAX_HTTP_FETCH_BYTES = 256 * 1024 * 1024;
const HTTP_HEADER_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const FORBIDDEN_HTTP_HEADERS = new Set([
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

function checkHttpPath(path: string): void {
  if (
    typeof path !== "string" ||
    !path.startsWith("/") ||
    path.startsWith("//") ||
    /[\r\n\0]/.test(path)
  ) {
    throw new TypeError("invalid path");
  }
}

function checkFilePath(value: string, label: string): void {
  if (typeof value !== "string" || value.trim() === "" || /[\r\n\0]/.test(value)) {
    throw new TypeError(`invalid ${label}`);
  }
}

function sanitizeHttpHeaders(headers: Record<string, string> | undefined): Record<string, string> | undefined {
  if (headers === undefined) return undefined;
  const clean: Record<string, string> = {};
  for (const [name, value] of Object.entries(headers)) {
    if (!HTTP_HEADER_TOKEN.test(name)) {
      throw new TypeError(`invalid header name: ${name}`);
    }
    if (FORBIDDEN_HTTP_HEADERS.has(name.toLowerCase())) {
      throw new TypeError(`forbidden header name: ${name}`);
    }
    if (typeof value !== "string" || /[\r\n\0]/.test(value)) {
      throw new TypeError(`invalid header value for ${name}`);
    }
    clean[name] = value;
  }
  return clean;
}

export function fetchToSink(options: FetchToSinkOptions): Promise<FetchToSinkResult> {
  checkNode(options);
  checkHttpPath(options.path);
  checkFilePath(options.sinkPath, "sinkPath");
  const method = options.method ?? "GET";
  if (method !== "GET" && method !== "HEAD") {
    throw new TypeError("fetchToSink method must be GET or HEAD");
  }
  if (
    options.maxBytes !== undefined &&
    (!Number.isInteger(options.maxBytes) || options.maxBytes < 1 || options.maxBytes > MAX_HTTP_FETCH_BYTES)
  ) {
    throw new RangeError(`maxBytes must be 1..${MAX_HTTP_FETCH_BYTES}`);
  }
  const headers = sanitizeHttpHeaders(options.headers);
  return open(options.requestId, () =>
    native.fetchToSink({
      ...options,
      method,
      ...(headers !== undefined ? { headers } : {}),
    }),
  );
}

export function upload(options: UploadOptions): Promise<UploadResult> {
  checkNode(options);
  checkHttpPath(options.path);
  const method = options.method ?? "POST";
  if (method !== "POST" && method !== "PUT" && method !== "PATCH") {
    throw new TypeError("upload method must be POST, PUT, or PATCH");
  }
  const payloadKinds = [
    options.sourcePath !== undefined,
    options.bodyBase64 !== undefined,
    options.bodyText !== undefined,
  ].filter(Boolean).length;
  if (payloadKinds > 1) {
    throw new TypeError("specify at most one of sourcePath, bodyBase64, or bodyText");
  }
  if (options.sourcePath !== undefined) {
    checkFilePath(options.sourcePath, "sourcePath");
  }
  if (options.bodyBase64 !== undefined && typeof options.bodyBase64 !== "string") {
    throw new TypeError("bodyBase64 must be a string");
  }
  if (options.bodyText !== undefined && typeof options.bodyText !== "string") {
    throw new TypeError("bodyText must be a string");
  }
  const headers = sanitizeHttpHeaders(options.headers);
  return open(options.requestId, () =>
    native.upload({
      ...options,
      method,
      ...(headers !== undefined ? { headers } : {}),
    }),
  );
}

export function openSocket(options: SocketOptions) {
  checkNode(options);
  if (!options.path.startsWith("/") || options.path.startsWith("//")) throw new TypeError("invalid path");
  const { purpose = "machine", ...nativeOptions } = options;
  const inFlightPool = purpose === "pairing" ? inFlightPairingSocketOpens : inFlightSocketOpens;
  const activePool = purpose === "pairing" ? activePairingSockets : activeSockets;
  const limit = purpose === "pairing" ? MAX_PAIRING_SOCKETS : MAX_ACTIVE_SOCKETS;
  const shouldEnforceLimit = purpose === "pairing" || enforceMachineSocketCap;
  if (shouldEnforceLimit && activePool.size + inFlightPool.size >= limit) {
    throw new RangeError(
      purpose === "pairing"
        ? `active Pen pairing socket limit reached (max ${limit})`
        : `active Pen socket limit reached (max ${limit})`,
    );
  }
  inFlightPool.add(options.requestId);
  try {
    return open(options.requestId, () => native.openSocket(nativeOptions)).then(
      (socketId) => {
        inFlightPool.delete(options.requestId);
        if (!closed.has(socketId)) {
          activePool.add(socketId);
        }
        return socketId;
      },
      (error: unknown) => {
        inFlightPool.delete(options.requestId);
        throw error;
      },
    );
  } catch (error) {
    inFlightPool.delete(options.requestId);
    throw error;
  }
}
export function sendText(id: string, text: string): Promise<void> {
  const byteLength = utf8Length(text);
  const queued = outboundQueuedBytes.get(id) ?? 0;
  if (queued + byteLength > MAX_QUEUED_CHARS) {
    return Promise.reject(new RangeError("outbound socket queue exceeded 8 MiB limit"));
  }
  outboundQueuedBytes.set(id, queued + byteLength);
  const runSend = (): Promise<void> =>
    native.sendText(id, text).finally(() => {
      const current = outboundQueuedBytes.get(id);
      if (current === undefined) return;
      const remaining = current - byteLength;
      if (remaining <= 0) outboundQueuedBytes.delete(id);
      else outboundQueuedBytes.set(id, remaining);
    });
  // Start immediately when idle, but always record the in-flight send in outboundChains so later
  // frames never jump ahead of an earlier frame before it settles (strict FIFO ordering).
  const previous = outboundChains.get(id);
  const nextChain = previous === undefined ? runSend() : previous.then(runSend, runSend);
  const tracked = nextChain.then(
    () => {
      if (outboundChains.get(id) === tracked) outboundChains.delete(id);
    },
    () => {
      if (outboundChains.get(id) === tracked) outboundChains.delete(id);
    },
  );
  outboundChains.set(id, tracked);
  return nextChain;
}
/** Bytes of a string as UTF-8, without TextEncoder (counts surrogate pairs as 4 bytes). */
function utf8Length(value: string): number {
  let bytes = 0;
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff && i + 1 < value.length) { bytes += 4; i++; }
    else bytes += 3;
  }
  return bytes;
}
/** Same rule as the browser WebSocket.close: 1000 or 3000-4999, reason at most 123 UTF-8 bytes. */
export function closeSocket(id: string, code: number, reason: string) {
  if (!Number.isInteger(code) || (code !== 1000 && (code < 3000 || code > 4999))) throw new RangeError("close code must be 1000 or 3000-4999");
  if (typeof reason !== "string" || utf8Length(reason) > 123) throw new RangeError("close reason must be at most 123 UTF-8 bytes");
  activeSockets.delete(id);
  activePairingSockets.delete(id);
  outboundQueuedBytes.delete(id);
  outboundChains.delete(id);
  return native.closeSocket(id, code, reason);
}

// Per-socket event routing. Messages that arrive before a message listener are queued (bounded); a close is held until
// every queued message was handed to a listener, so a listener never sees the close before earlier messages. Each socket
// gets exactly one close event: the first one wins, later native closes for it are dropped.
const messageListeners = new Map<string, Set<(event: SocketMessage) => void>>();
const closeListeners = new Map<string, Set<(event: SocketClose) => void>>();
const pendingMessages = new Map<string, { events: SocketMessage[]; bytes: number }>();
const pendingCloses = new Map<string, SocketClose>();
const MAX_CLOSED_HISTORY = 256;
const closed = new Set<string>();
// Bounded 8 MiB per-socket receive queue (UTF-8 byte cap, 64 KiB backpressure watermark).
const maxQueuedBytes = MAX_QUEUED_CHARS;

function markClosed(id: string): void {
  if (closed.has(id)) return;
  closed.add(id);
  if (closed.size > MAX_CLOSED_HISTORY) {
    for (const candidate of closed) {
      if (closed.size <= MAX_CLOSED_HISTORY) break;
      // Never evict an entry whose close event has not yet been delivered to a listener.
      if (pendingCloses.has(candidate)) continue;
      closed.delete(candidate);
    }
  }
}

export function closedSocketHistorySize(): number {
  return closed.size;
}

function flushClose(id: string): void {
  const event = pendingCloses.get(id);
  if (!event || pendingMessages.get(id)?.events.length) return;
  const listeners = closeListeners.get(id);
  if (!listeners?.size) return;
  pendingCloses.delete(id);
  listeners.forEach((listener) => listener(event));
}
function deliverClose(event: SocketClose): void {
  if (closed.has(event.socketId)) return;
  markClosed(event.socketId);
  activeSockets.delete(event.socketId);
  activePairingSockets.delete(event.socketId);
  outboundQueuedBytes.delete(event.socketId);
  outboundChains.delete(event.socketId);
  pendingCloses.set(event.socketId, event);
  flushClose(event.socketId);
}

function deliverMessage(event: SocketMessage): void {
  if (closed.has(event.socketId)) return;
  const listeners = messageListeners.get(event.socketId);
  if (listeners?.size && !pendingMessages.get(event.socketId)?.events.length) {
    listeners.forEach((listener) => listener(event));
    return;
  }
  const queue = pendingMessages.get(event.socketId) ?? { events: [], bytes: 0 };
  const byteLength = utf8Length(event.text);
  if (queue.bytes + byteLength > maxQueuedBytes) {
    pendingMessages.delete(event.socketId);
    activeSockets.delete(event.socketId);
    activePairingSockets.delete(event.socketId);
    const failure: SocketClose = { socketId: event.socketId, code: 1009, reason: "", clean: false, error: "socket message queue exceeded limit" };
    // Mark closed first so the native close that follows is not a second event; report once the close request settles.
    markClosed(event.socketId);
    const report = (detail?: string) => {
      pendingCloses.set(event.socketId, detail ? { ...failure, error: `${failure.error}: ${detail}` } : failure);
      flushClose(event.socketId);
    };
    void native.closeSocket(event.socketId, 1009, "receive queue exceeded").then(() => report(), (error: unknown) => report(String(error)));
    return;
  }
  queue.events.push(event); queue.bytes += byteLength;
  pendingMessages.set(event.socketId, queue);
}

native.addListener("onSocketMessage", (event) => deliverMessage(event));
native.addListener("onSocketMessages", (batch) => {
  if (!batch || !Array.isArray(batch.texts) || closed.has(batch.socketId)) return;
  for (const text of batch.texts) {
    if (closed.has(batch.socketId)) break;
    deliverMessage({ socketId: batch.socketId, text });
  }
});
native.addListener("onSocketClose", (event) => deliverClose(event));

export function onSocketMessage(id: string, listener: (event: SocketMessage) => void): Subscription {
  let listeners = messageListeners.get(id);
  if (!listeners) messageListeners.set(id, listeners = new Set());
  listeners.add(listener);
  const queued = pendingMessages.get(id)?.events ?? [];
  pendingMessages.delete(id);
  for (const event of queued) {
    listener(event);
  }
  flushClose(id);
  return { remove() { listeners.delete(listener); if (!listeners.size) messageListeners.delete(id); } };
}
export function onSocketClose(id: string, listener: (event: SocketClose) => void): Subscription {
  let listeners = closeListeners.get(id);
  if (!listeners) closeListeners.set(id, listeners = new Set());
  listeners.add(listener);
  flushClose(id);
  return { remove() { listeners.delete(listener); if (!listeners.size) closeListeners.delete(id); } };
}
