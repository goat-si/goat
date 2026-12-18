import type {
  AckSleepIngressOptions,
  PostSealedSleepEnvelopeOptions,
  PullSleepIngressOptions,
  RestoredSleepIngressHandle,
  SleepDrainResult,
  SleepIngressHandle,
  SleepPostResult,
  SleepRelayPullResult,
} from "./penNativeTypes";
import {
  beginPenServiceOperation,
  settlePenServiceOperation,
  type PenServiceOutcome,
  type PenServiceTicket,
} from "../lib/penServicesSwitch";
import { loadExpo } from "../native/lazyNativeModules";

/**
 * The phone's sleep ingress API (Phase 2 L2-C-wire): the former GoatPen sleep functions with the same names, arguments
 * and results, served by `GoatPenRs.Sleep` (crates/goat2-client-ffi/src/pen_sleep_ffi.rs) through the sleep group of the
 * services switch (lib/penServicesSwitch.ts). Mobile Pen L3-A: Rust is the only backend. Pinning a sender takes its
 * nodeId: Rust checks it is the hash of the key.
 *
 * - A call on an id this runtime did not create rejects with ERR_PEN_SLEEP_RUST_UNAVAILABLE ("unknown-handle").
 * - Each call on a Rust handle takes a ticket. While reloading, or on a binary without the group, the call rejects with
 *   ERR_PEN_SLEEP_RUST_UNAVAILABLE and runs nothing. A result whose activation retired meanwhile rejects with ERR_PEN_SLEEP_STALE after undoing exactly
 *   what that call changed (a drain goes back to the queue, an enqueue is withdrawn, a pull's leases are released, a new
 *   handle is stopped); a stale pin or `requireAuth(false)` retires the handle, so a trust change reported as failed
 *   never stays in force.
 * - A fatal Rust fault stops (zeroizes) every Rust handle of this runtime; later calls on them reject with
 *   ERR_PEN_SLEEP_RUST_UNAVAILABLE ("fatal"). New handles start on a new Rust activation and restore the exported state.
 * - `stopSleepIngress` always reaches native (teardown is not an operation and takes no ticket).
 */

export type {
  AckSleepIngressOptions,
  PostSealedSleepEnvelopeOptions,
  PullSleepIngressOptions,
  RestoredSleepIngressHandle,
  SleepDrainResult,
  SleepIngressHandle,
  SleepPostResult,
  SleepRelayPullResult,
};

export const PEN_SLEEP_STALE = "ERR_PEN_SLEEP_STALE";
export const PEN_SLEEP_RUST_UNAVAILABLE = "ERR_PEN_SLEEP_RUST_UNAVAILABLE";
/** Native error codes that are refusals (validation, trust, lease, relay), not Rust faults. */
const REFUSAL_CODES = new Set(["ERR_PEN_SLEEP_REFUSED", "ERR_PEN_SLEEP_STOPPED", "ERR_PEN_SLEEP_UNKNOWN_HANDLE"]);

export class PenSleepRoutingError extends Error {
  readonly code: string;
  readonly reason: string;
  constructor(code: string, reason: string, message: string) {
    super(message);
    this.name = "PenSleepRoutingError";
    this.code = code;
    this.reason = reason;
  }
}

function stale(): PenSleepRoutingError {
  return new PenSleepRoutingError(PEN_SLEEP_STALE, "stale", "sleep ingress result retired with its Rust activation");
}

function unavailable(reason: string): PenSleepRoutingError {
  return reason === "stale-trust"
    ? new PenSleepRoutingError(PEN_SLEEP_STALE, reason, "sleep ingress handle retired after a stale trust change")
    : new PenSleepRoutingError(PEN_SLEEP_RUST_UNAVAILABLE, reason, "sleep ingress Rust handle unavailable (" + reason + ")");
}

/** GoatPenRs.Sleep (ios/GoatPenRs+Sleep.swift, android/.../GoatPenRsSleep.kt). */
export interface PenSleepRustNative {
  version(): number;
  create(maxDepth: number, maxPayload: number): Promise<SleepIngressHandle>;
  restore(state: string, maxDepth: number, maxPayload: number): Promise<RestoredSleepIngressHandle>;
  exportState(handleId: string): Promise<string>;
  setLeaseDuration(handleId: string, durationMs: number): Promise<void>;
  releaseLease(handleId: string, digest: string): Promise<void>;
  releaseDelivery(handleId: string, delivery: number): Promise<number>;
  pinSender(handleId: string, nodeId: string, signPub: string): Promise<void>;
  setRequireAuth(handleId: string, require: boolean): Promise<void>;
  enqueue(handleId: string, envelope: string): Promise<number>;
  withdraw(handleId: string, seq: number): Promise<boolean>;
  open(handleId: string, envelope: string): Promise<string>;
  drain(handleId: string): Promise<{ token: number; json: string }>;
  settleDrain(handleId: string, token: number, commit: boolean): Promise<boolean>;
  pull(options: Record<string, unknown>): Promise<{ delivery: number; json: string }>;
  ack(options: Record<string, unknown>): Promise<number>;
  post(options: Record<string, unknown>): Promise<string>;
  seal(recipientPub: string, plaintext: string): Promise<string>;
  sealSigned(recipientPub: string, noiseKey: string, plaintext: string): Promise<string>;
  stop(handleId: string): Promise<boolean>;
}

interface RustHandle {
  /** Why the handle no longer serves calls ("stopped", "fatal", "stale-trust", "uncertain"), or null while it does. */
  retired: string | null;
  /**
   * Settles when the handle's unsettled enqueue or trust change does. Later calls wait for it, so they never run on a
   * state a stale result is about to undo (a withdrawn envelope, a retired trust change).
   */
  fence: Promise<void> | null;
  /** Native stop succeeded; a later stop has nothing left to do. */
  stopped: boolean;
}

function newHandle(): RustHandle {
  return { retired: null, fence: null, stopped: false };
}

// One handle table per JS runtime, kept across module re-evaluation like the switch's own state.
const slot = globalThis as { __GOAT_PEN_SLEEP_HANDLES__?: Map<string, RustHandle> };
function rustHandles(): Map<string, RustHandle> {
  return (slot.__GOAT_PEN_SLEEP_HANDLES__ ??= new Map());
}

export function resetPenSleepIngressForTests(): void {
  delete slot.__GOAT_PEN_SLEEP_HANDLES__;
}

async function rustNative(): Promise<PenSleepRustNative | null> {
  const { requireOptionalNativeModule } = await loadExpo();
  const sleep = requireOptionalNativeModule<{ Sleep?: Partial<PenSleepRustNative> }>("GoatPenRs")?.Sleep;
  return sleep && typeof sleep.create === "function" && typeof sleep.stop === "function"
    ? (sleep as PenSleepRustNative)
    : null;
}

function outcomeOf(error: unknown): Exclude<PenServiceOutcome, "ok"> {
  const code = (error as { code?: unknown } | null)?.code;
  return typeof code === "string" && REFUSAL_CODES.has(code) ? "error" : "fatal";
}

/** Stops every live Rust handle of this runtime after a Rust fault (zeroization only; errors are dropped). */
function retireRustHandles(sleep: PenSleepRustNative | null, reason: string): void {
  for (const [handleId, handle] of rustHandles()) {
    if (handle.retired !== null) continue;
    handle.retired = reason;
    void sleep?.stop(handleId).catch(() => false);
  }
}

/**
 * A Rust ticket's call: settle it once, undo on stale, stop every handle on a processed fatal. A processed result is delivered only
 * while its handle still serves calls, and `onProcessed` runs synchronously with the settlement (a new handle is
 * registered before any other settlement can retire handles and miss it).
 */
async function settled<T>(
  ticket: PenServiceTicket,
  sleep: PenSleepRustNative,
  run: () => Promise<T>,
  undo: (result: T) => Promise<unknown> | undefined,
  handle: RustHandle | null = null,
  onProcessed: (result: T) => void = () => undefined,
  onUndoFailed: () => void = () => undefined,
): Promise<T> {
  let result: T;
  try {
    result = await run();
  } catch (error) {
    const outcome = outcomeOf(error);
    if (settlePenServiceOperation(ticket, outcome) !== "processed") throw stale();
    if (outcome === "fatal") retireRustHandles(sleep, "fatal");
    throw error;
  }
  const settlement = settlePenServiceOperation(ticket, "ok");
  if (settlement === "processed" && handle?.retired == null) {
    onProcessed(result);
    return result;
  }
  if (settlement === "processed") {
    // The handle retired while the call ran (a stale trust change before it): its result is not delivered.
    await undoQuietly(undo, result);
    throw unavailable(handle?.retired ?? "stopped");
  }
  // An undo that fails leaves the handle in an unknown state: it retires before a waiting call can run on it.
  if (settlement === "stale" && !(await undoQuietly(undo, result))) onUndoFailed();
  throw stale();
}

async function undoQuietly<T>(undo: (result: T) => Promise<unknown> | undefined, result: T): Promise<boolean> {
  try {
    await undo(result);
    return true;
  } catch {
    // The undo is cleanup of a retired result; the caller gets its rejection either way.
    return false;
  }
}

/**
 * One call on a Rust handle. `undo` reverts what it changed when its result is stale. A `fences` call (an enqueue or
 * a trust change) holds later calls on the handle until it has settled and undone.
 */
async function onRustHandle<T>(
  handleId: string,
  handle: RustHandle,
  run: (sleep: PenSleepRustNative) => Promise<T>,
  undo: (sleep: PenSleepRustNative, result: T) => Promise<unknown> | undefined = () => undefined,
  fences = false,
): Promise<T> {
  while (handle.fence !== null) await handle.fence;
  if (handle.retired !== null) throw unavailable(handle.retired);
  if (!fences) return dispatchOnHandle(handleId, handle, run, undo);
  let release: () => void = () => undefined;
  handle.fence = new Promise<void>((resolve) => {
    release = resolve;
  });
  try {
    return await dispatchOnHandle(handleId, handle, run, undo);
  } finally {
    handle.fence = null;
    release();
  }
}

async function dispatchOnHandle<T>(
  handleId: string,
  handle: RustHandle,
  run: (sleep: PenSleepRustNative) => Promise<T>,
  undo: (sleep: PenSleepRustNative, result: T) => Promise<unknown> | undefined,
): Promise<T> {
  const sleep = await rustNative();
  const ticket = beginPenServiceOperation("sleep");
  if (ticket.backend === "rust" && sleep !== null) {
    return settled(
      ticket,
      sleep,
      () => run(sleep),
      (result) => undo(sleep, result),
      handle,
      () => undefined,
      () => retireUncertain(sleep, handleId, handle),
    );
  }
  // A Rust ticket without the native class (it vanished after the launch check) is a fault: every handle stops.
  const missing = ticket.backend === "rust";
  settlePenServiceOperation(ticket, missing ? "fatal" : "ok");
  if (missing) retireRustHandles(sleep, "fatal");
  throw unavailable(handle.retired ?? (missing ? "native-missing" : ticket.reason));
}

/** A call bound to no handle (create, restore, seal, post) runs on a Rust ticket, or rejects (nothing runs). */
async function routed<T>(
  rust: (sleep: PenSleepRustNative) => Promise<T>,
  undo: (sleep: PenSleepRustNative, result: T) => Promise<unknown> | undefined = () => undefined,
  onRustProcessed: (result: T) => void = () => undefined,
): Promise<T> {
  const sleep = await rustNative();
  const ticket = beginPenServiceOperation("sleep");
  if (ticket.backend === "rust" && sleep !== null) {
    return settled(ticket, sleep, () => rust(sleep), (result) => undo(sleep, result), null, onRustProcessed);
  }
  const missing = ticket.backend === "rust";
  settlePenServiceOperation(ticket, missing ? "fatal" : "ok");
  if (missing) retireRustHandles(sleep, "fatal");
  throw unavailable(missing ? "native-missing" : ticket.reason);
}

/** The Rust handle record of `handleId`; an id this runtime did not create rejects (there is no other backend). */
function rustHandle(handleId: string): RustHandle {
  const handle = rustHandles().get(handleId);
  if (handle === undefined) throw unavailable("unknown-handle");
  return handle;
}

/** Registers a handle Rust created, synchronously with its settlement. */
function register(created: { handleId: string }): void {
  rustHandles().set(created.handleId, newHandle());
}

/**
 * Retires one handle whose state is in doubt (a failed undo or drain commit) and stops it. Only a Rust fault in a call's
 * own settlement latches the group; a failure after settlement has no activation of its own to report against.
 */
function retireUncertain(sleep: PenSleepRustNative | null, handleId: string, handle: RustHandle): void {
  if (handle.retired !== null) return;
  handle.retired = "uncertain";
  void sleep?.stop(handleId).catch(() => false);
}

/** Retires a handle whose trust may have changed under a stale result (fail closed). */
async function retireForTrust(sleep: PenSleepRustNative, handleId: string): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle !== null && handle.retired === null) handle.retired = "stale-trust";
  await sleep.stop(handleId);
}

export function createSleepIngress(maxDepth = 64, maxPayload = 16384): Promise<SleepIngressHandle> {
  return routed(
    (sleep) => sleep.create(maxDepth, maxPayload),
    (sleep, created) => sleep.stop(created.handleId),
    register,
  );
}

export function restoreSleepIngress(privateKey: string, maxDepth = 64, maxPayload = 16384): Promise<RestoredSleepIngressHandle> {
  return routed(
    (sleep) => sleep.restore(privateKey, maxDepth, maxPayload),
    (sleep, restored) => sleep.stop(restored.handleId),
    register,
  );
}

export function restoreSleepIngressState(state: string, maxDepth = 64, maxPayload = 16384): Promise<RestoredSleepIngressHandle> {
  return routed(
    (sleep) => sleep.restore(state, maxDepth, maxPayload),
    (sleep, restored) => sleep.stop(restored.handleId),
    register,
  );
}

/** Version 2 (leased digests, queue-bound ACK, exported replay state): the only version Rust speaks. */
export async function sleepIngressAckVersion(): Promise<number> {
  return 2;
}

export async function exportSleepIngressState(handleId: string): Promise<string> {
  const handle = rustHandle(handleId);
  return onRustHandle(handleId, handle, (sleep) => sleep.exportState(handleId));
}

export async function setSleepIngressLeaseDuration(handleId: string, durationMs: number): Promise<void> {
  const handle = rustHandle(handleId);
  return onRustHandle(handleId, handle, (sleep) => sleep.setLeaseDuration(handleId, durationMs));
}

export async function releaseSleepIngressLease(handleId: string, digest: string): Promise<void> {
  const handle = rustHandle(handleId);
  return onRustHandle(handleId, handle, (sleep) => sleep.releaseLease(handleId, digest));
}

/** Trusts a sender. `nodeId` is the sender's Pen nodeId: Rust refuses one that is not the hash of the key. */
export async function addSleepIngressTrustedSender(handleId: string, ed25519Pub: string, nodeId: string): Promise<void> {
  const handle = rustHandle(handleId);
  return onRustHandle(
    handleId,
    handle,
    (sleep) => sleep.pinSender(handleId, nodeId, ed25519Pub),
    (sleep) => retireForTrust(sleep, handleId),
    true,
  );
}

export async function setSleepIngressRequireAuth(handleId: string, require: boolean): Promise<void> {
  const handle = rustHandle(handleId);
  return onRustHandle(
    handleId,
    handle,
    (sleep) => sleep.setRequireAuth(handleId, require),
    // Requiring authentication only narrows trust; turning it off under a stale result fails closed.
    (sleep) => (require ? undefined : retireForTrust(sleep, handleId)),
    !require,
  );
}

export async function enqueueSleepIngressEnvelope(handleId: string, envelope: string): Promise<void> {
  const handle = rustHandle(handleId);
  await onRustHandle(
    handleId,
    handle,
    (sleep) => sleep.enqueue(handleId, envelope),
    (sleep, seq) => sleep.withdraw(handleId, seq),
    true,
  );
}

export async function openSleepIngressEnvelope(handleId: string, envelope: string): Promise<string> {
  const handle = rustHandle(handleId);
  return onRustHandle(handleId, handle, (sleep) => sleep.open(handleId, envelope));
}

export async function drainSleepIngress(handleId: string): Promise<SleepDrainResult> {
  const handle = rustHandle(handleId);
  let native: PenSleepRustNative | null = null;
  const drained = await onRustHandle(
    handleId,
    handle,
    (sleep) => {
      native = sleep;
      return sleep.drain(handleId);
    },
    (sleep, reserved) => sleep.settleDrain(handleId, reserved.token, false),
  );
  // Processed: the items are delivered, so their reservation is committed before they are returned. A commit that fails
  // leaves this handle's queue in doubt, so the handle retires; the items still go out.
  const sleep = native as PenSleepRustNative | null;
  const committed = await (sleep?.settleDrain(handleId, drained.token, true).catch(() => false) ?? false);
  if (!committed) retireUncertain(sleep, handleId, handle);
  return JSON.parse(drained.json) as SleepDrainResult;
}

export async function pullSleepIngressFromRelay(input: PullSleepIngressOptions): Promise<SleepRelayPullResult> {
  // One snapshot: the caller may reuse its options object while this call waits.
  const options = { ...input };
  const handleId = options.handleId;
  const handle = rustHandle(handleId);
  const autoAck = options.autoAck ?? false;
  const pulled = await onRustHandle(
    handleId,
    handle,
    (sleep) =>
      sleep.pull({
        handleId,
        noiseKey: options.noiseKey,
        baseUrl: options.baseUrl.trim(),
        accountId: options.accountId,
        deviceId: options.deviceId,
        cursor: options.cursor ?? "",
        limit: options.limit ?? 64,
        autoAck,
        timeoutMs: options.timeoutMs ?? 15_000,
      }),
    // Leases the pull still holds come back at once; items an auto-ACK consumed have no lease left to release.
    (sleep, result) => sleep.releaseDelivery(handleId, result.delivery),
  );
  const result = JSON.parse(pulled.json) as SleepRelayPullResult;
  return { ...result, items: result.items.map((item) => ({ ...item, handleId })) };
}

/** With a handle, `ackIds` are envelope digests and the ACK is bound to that queue (v2). */
export async function ackSleepIngressRelay(input: AckSleepIngressOptions): Promise<void> {
  const options = { ...input, ackIds: [...input.ackIds] };
  const handleId = options.handleId;
  // A queue-bound ACK (v2) needs its handle: Rust has no handle-less ACK.
  if (handleId === undefined) throw unavailable("unknown-handle");
  const handle = rustHandle(handleId);
  await onRustHandle(handleId, handle, (sleep) =>
    sleep.ack({
      handleId,
      noiseKey: options.noiseKey,
      baseUrl: options.baseUrl.trim(),
      accountId: options.accountId,
      deviceId: options.deviceId,
      ackIdsCsv: options.ackIds.join(","),
      timeoutMs: options.timeoutMs ?? 15_000,
    }),
  );
}

export async function postSealedSleepEnvelope(input: PostSealedSleepEnvelopeOptions): Promise<SleepPostResult> {
  const options = { ...input };
  return routed(
    async (sleep) =>
      JSON.parse(
        await sleep.post({
          noiseKey: options.noiseKey,
          baseUrl: options.baseUrl.trim(),
          accountId: options.accountId,
          deviceId: options.deviceId,
          envelope: options.envelope,
          timeoutMs: options.timeoutMs ?? 15_000,
        }),
      ) as SleepPostResult,
  );
}

export async function sealSleepEnvelope(recipientPub: string, plaintext: string): Promise<string> {
  return routed(
    (sleep) => sleep.seal(recipientPub, plaintext),
  );
}

export async function sealSleepEnvelopeSigned(recipientPub: string, noiseKey: string, plaintext: string): Promise<string> {
  return routed(
    (sleep) => sleep.sealSigned(recipientPub, noiseKey, plaintext),
  );
}

/** Stops a handle, also in the background (zeroizes its key and queue). */
export async function stopSleepIngress(handleId: string): Promise<void> {
  const handle = rustHandles().get(handleId);
  if (handle === undefined) {
    // An id this runtime did not record (a JS reload left it in native): stopping it still zeroizes it there.
    await (await rustNative())?.stop(handleId);
    return;
  }
  // The record stays (retired) so a later call says why. Once native stop succeeded, a later stop is a no-op;
  // after a failed one, the next stop tries again.
  if (handle.stopped) return;
  handle.retired = "stopped";
  await (await rustNative())?.stop(handleId);
  handle.stopped = true;
}
