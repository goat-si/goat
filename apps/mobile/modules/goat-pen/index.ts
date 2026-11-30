import { requireNativeModule } from "expo";

export interface NodeOptions {
  secret: string;
  nodeId: string;
  noisePub: string;
  relays: string[];
  service: string;
  timeoutMs: number;
}
export interface PairOptions extends NodeOptions { inviteSecret: string }
export interface SocketOptions extends NodeOptions { path: string }
export interface SocketMessage { socketId: string; text: string }
export interface SocketClose { socketId: string; code: number; reason: string; clean: boolean; error?: string }
type Subscription = { remove(): void };
interface NativePen {
  newIdentity(): Promise<{secret: string; noisePub: string}>;
  noisePubFromSecret(secret: string): Promise<string>;
  pair(options: PairOptions): Promise<{pairingId: string; code: string; sas: string}>;
  pairRequest(id: string, method: string, path: string, body: string, timeoutMs: number): Promise<{status: number; body: string}>;
  closePairing(id: string): Promise<void>;
  openSocket(options: SocketOptions): Promise<string>;
  sendText(id: string, text: string): Promise<void>;
  closeSocket(id: string, code: number, reason: string): Promise<void>;
  addListener(event: "onSocketMessage", listener: (value: SocketMessage) => void): Subscription;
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
  checkKey(options.secret, 64); checkKey(options.noisePub, 32);
  if (!Array.isArray(options.relays) || options.relays.length === 0 || options.relays.some((relay) => typeof relay !== "string" || relay.trim() === "" || relay.includes("\n"))) throw new TypeError("at least one relay is required");
  if (!Number.isInteger(options.timeoutMs) || options.timeoutMs < 1 || options.timeoutMs > 120000) throw new RangeError("timeoutMs must be 1..120000");
  if (!options.nodeId || !options.service) throw new TypeError("nodeId and service are required");
}
export const newIdentity = () => native.newIdentity();
export function noisePubFromSecret(secret: string) { checkKey(secret, 64); return native.noisePubFromSecret(secret); }
export function pair(options: PairOptions) { checkNode(options); checkKey(options.inviteSecret, 32); return native.pair(options); }
export function pairRequest(id: string, method: "GET" | "POST", path: string, body: string, timeoutMs: number) {
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 120000) throw new RangeError("timeoutMs must be 1..120000");
  if (!path.startsWith("/") || path.startsWith("//")) throw new TypeError("invalid path");
  return native.pairRequest(id, method, path, body, timeoutMs);
}
export const closePairing = (id: string) => native.closePairing(id);
export function openSocket(options: SocketOptions) { checkNode(options); if (!options.path.startsWith("/") || options.path.startsWith("//")) throw new TypeError("invalid path"); return native.openSocket(options); }
export const sendText = (id: string, text: string) => native.sendText(id, text);
export const closeSocket = (id: string, code: number, reason: string) => native.closeSocket(id, code, reason);
const messageListeners = new Map<string, Set<(event: SocketMessage) => void>>();
const closeListeners = new Map<string, Set<(event: SocketClose) => void>>();
const pendingMessages = new Map<string, { events: SocketMessage[]; chars: number }>();
const overflowing = new Set<string>();
const maxQueuedChars = 8 * 1024 * 1024;
const pendingCloses = new Map<string, SocketClose>();
native.addListener("onSocketMessage", (event) => {
  if (overflowing.has(event.socketId)) return;
  const listeners = messageListeners.get(event.socketId);
  if (listeners?.size) { listeners.forEach((listener) => listener(event)); return; }
  const queue = pendingMessages.get(event.socketId) ?? { events: [], chars: 0 };
  if (queue.chars + event.text.length > maxQueuedChars) {
    pendingMessages.delete(event.socketId);
    overflowing.add(event.socketId);
    const failure: SocketClose = { socketId: event.socketId, code: 1009, reason: "", clean: false, error: "socket message queue exceeded limit" };
    const closeHandlers = closeListeners.get(event.socketId);
    if (closeHandlers?.size) closeHandlers.forEach((listener) => listener(failure));
    else pendingCloses.set(event.socketId, failure);
    void native.closeSocket(event.socketId, 1009, "receive queue exceeded").catch((error: unknown) => {
      overflowing.delete(event.socketId);
      const failedClose = { ...failure, error: `${failure.error}: ${String(error)}` };
      if (closeHandlers?.size) closeHandlers.forEach((listener) => listener(failedClose));
      else pendingCloses.set(event.socketId, failedClose);
    });
    return;
  }
  queue.events.push(event); queue.chars += event.text.length;
  pendingMessages.set(event.socketId, queue);
});
native.addListener("onSocketClose", (event) => {
  if (overflowing.delete(event.socketId)) return;
  const listeners = closeListeners.get(event.socketId);
  if (listeners?.size) listeners.forEach((listener) => listener(event));
  else pendingCloses.set(event.socketId, event);
});
export function onSocketMessage(id: string, listener: (event: SocketMessage) => void): Subscription {
  let listeners = messageListeners.get(id);
  if (!listeners) messageListeners.set(id, listeners = new Set());
  listeners.add(listener);
  const queued = pendingMessages.get(id)?.events ?? [];
  pendingMessages.delete(id);
  queued.forEach(listener);
  return { remove() { listeners.delete(listener); if (!listeners.size) messageListeners.delete(id); } };
}
export function onSocketClose(id: string, listener: (event: SocketClose) => void): Subscription {
  let listeners = closeListeners.get(id);
  if (!listeners) closeListeners.set(id, listeners = new Set());
  listeners.add(listener);
  const queued = pendingCloses.get(id);
  pendingCloses.delete(id);
  if (queued) listener(queued);
  return { remove() { listeners.delete(listener); if (!listeners.size) closeListeners.delete(id); } };
}
