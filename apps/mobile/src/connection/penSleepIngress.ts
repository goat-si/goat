import type {
  AckSleepIngressOptions,
  PostSealedSleepEnvelopeOptions,
  PullSleepIngressOptions,
  RestoredSleepIngressHandle,
  SleepDrainResult,
  SleepIngressHandle,
  SleepPostResult,
  SleepRelayPullResult,
} from "@goat/mobile-pen-native";
import {
  beginPenServiceOperation,
  penServicesLaunch,
  settlePenServiceOperation,
  type PenServiceOutcome,
  type PenServiceTicket,
} from "../lib/penServicesSwitch";
import { loadExpo, loadPenNative } from "../native/lazyNativeModules";

/**
 * The phone's sleep ingress API (Phase 2 L2-C-wire): GoatPen's sleep functions with the same names, arguments and
 * results, routed by the sleep group of the services switch (lib/penServicesSwitch.ts). The default is Go (GoatPen).
 * With the group on Rust, `GoatPenRs.Sleep` (crates/goat2-client-ffi/src/pen_sleep_ffi.rs) serves everything without
 * a GoatPen call. Pinning a sender takes its nodeId: Rust checks it is the hash of the key; Go ignores it.
 *
 * - A handle stays on the backend that created it. Calls on a Go handle (or an id this runtime did not create) go to
 *   GoatPen without a ticket, so they never start the Rust group.
 * - Each call on a Rust handle takes a ticket. Away from the foreground, while reloading or after the group latched,
 *   the call rejects with ERR_PEN_SLEEP_RUST_UNAVAILABLE and touches neither backend: a Rust handle's key and leases
 *   never move to Go. A result whose activation retired meanwhile rejects with ERR_PEN_SLEEP_STALE after undoing exactly
 *   what that call changed (a drain goes back to the queue, an enqueue is withdrawn, a pull's leases are released, a new
 *   handle is stopped); a stale pin or `requireAuth(false)` retires the handle, so a trust change reported as failed
 *   never stays in force.
 * - A fatal Rust fault latches the group: this runtime's Rust handles are stopped and later calls on them reject with
 *   ERR_PEN_SLEEP_RUST_UNAVAILABLE ("latched"); new handles go to Go, which restores the same exported state v2.
 * - `stopSleepIngress` always reaches the handle's backend (teardown is not an operation and takes no ticket).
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

type GoatPen = Awaited<ReturnType<typeof loadPenNative>>;

interface RustHandle {
  /** Why the handle no longer serves calls, or null while it does. */
  retired: string | null;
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

/** Stops every live Rust handle of this runtime after the group latched (zeroization only; errors are dropped). */
function retireRustHandles(sleep: PenSleepRustNative | null, reason: string): void {
  for (const [handleId, handle] of rustHandles()) {
    if (handle.retired !== null) continue;
    handle.retired = reason;
    void sleep?.stop(handleId).catch(() => false);
  }
}

/** A Rust ticket's call: settle it once, undo on stale, latch on a processed fatal. */
async function settled<T>(
  ticket: PenServiceTicket,
  sleep: PenSleepRustNative,
  run: () => Promise<T>,
  undo: (result: T) => Promise<unknown> | undefined,
): Promise<T> {
  let result: T;
  try {
    result = await run();
  } catch (error) {
    const outcome = outcomeOf(error);
    if (settlePenServiceOperation(ticket, outcome) !== "processed") throw stale();
    if (outcome === "fatal") retireRustHandles(sleep, "latched");
    throw error;
  }
  const settlement = settlePenServiceOperation(ticket, "ok");
  if (settlement === "processed") return result;
  if (settlement === "stale") {
    try {
      await undo(result);
    } catch {
      // The undo is cleanup of a retired activation; the caller gets the stale rejection either way.
    }
  }
  throw stale();
}

/** One call on a Rust handle. `undo` reverts what it changed when its result is stale. */
async function onRustHandle<T>(
  handleId: string,
  handle: RustHandle,
  run: (sleep: PenSleepRustNative) => Promise<T>,
  undo: (sleep: PenSleepRustNative, result: T) => Promise<unknown> | undefined = () => undefined,
): Promise<T> {
  if (handle.retired !== null) throw unavailable(handle.retired);
  const sleep = await rustNative();
  const ticket = beginPenServiceOperation("sleep");
  if (ticket.backend === "rust" && sleep !== null) {
    return settled(ticket, sleep, () => run(sleep), (result) => undo(sleep, result));
  }
  // A Rust ticket without the native class (it vanished after the launch check) is a fault that latches the group.
  const missing = ticket.backend === "rust";
  settlePenServiceOperation(ticket, missing ? "fatal" : "ok");
  if (missing || ticket.reason === "latched") retireRustHandles(sleep, "latched");
  throw unavailable(handle.retired ?? (missing ? "native-missing" : ticket.reason));
}

/** A call bound to no handle (create, restore, seal, post) runs on its ticket's backend. */
async function routed<T>(
  rust: (sleep: PenSleepRustNative) => Promise<T>,
  go: (pen: GoatPen) => Promise<T>,
  undo: (sleep: PenSleepRustNative, result: T) => Promise<unknown> | undefined = () => undefined,
): Promise<{ value: T; rust: boolean }> {
  const sleep = await rustNative();
  const ticket = beginPenServiceOperation("sleep");
  if (ticket.backend === "rust" && sleep !== null) {
    const value = await settled(ticket, sleep, () => rust(sleep), (result) => undo(sleep, result));
    return { value, rust: true };
  }
  const missing = ticket.backend === "rust";
  settlePenServiceOperation(ticket, missing ? "fatal" : "ok");
  if (missing) retireRustHandles(sleep, "latched");
  return { value: await go(await loadPenNative()), rust: false };
}

/** The Rust handle record of `handleId`, or null for a Go handle (or one this runtime did not create). */
function rustHandle(handleId: string): RustHandle | null {
  return rustHandles().get(handleId) ?? null;
}

function registered<T extends { handleId: string }>(routedResult: { value: T; rust: boolean }): T {
  if (routedResult.rust) rustHandles().set(routedResult.value.handleId, { retired: null });
  return routedResult.value;
}

/** Retires a handle whose trust may have changed under a stale result (fail closed). */
async function retireForTrust(sleep: PenSleepRustNative, handleId: string): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle !== null && handle.retired === null) handle.retired = "stale-trust";
  await sleep.stop(handleId);
}

export async function createSleepIngress(maxDepth = 64, maxPayload = 16384): Promise<SleepIngressHandle> {
  return registered(
    await routed(
      (sleep) => sleep.create(maxDepth, maxPayload),
      (pen) => pen.createSleepIngress(maxDepth, maxPayload),
      (sleep, created) => sleep.stop(created.handleId),
    ),
  );
}

export async function restoreSleepIngress(privateKey: string, maxDepth = 64, maxPayload = 16384): Promise<RestoredSleepIngressHandle> {
  return registered(
    await routed(
      (sleep) => sleep.restore(privateKey, maxDepth, maxPayload),
      (pen) => pen.restoreSleepIngress(privateKey, maxDepth, maxPayload),
      (sleep, restored) => sleep.stop(restored.handleId),
    ),
  );
}

export async function restoreSleepIngressState(state: string, maxDepth = 64, maxPayload = 16384): Promise<RestoredSleepIngressHandle> {
  return registered(
    await routed(
      (sleep) => sleep.restore(state, maxDepth, maxPayload),
      (pen) => pen.restoreSleepIngressState(state, maxDepth, maxPayload),
      (sleep, restored) => sleep.stop(restored.handleId),
    ),
  );
}

/** Version 2 (leased digests, queue-bound ACK, exported replay state) on both backends of a Rust-capable launch. */
export async function sleepIngressAckVersion(): Promise<number> {
  if (penServicesLaunch().sleep.backend === "rust") return 2;
  return (await loadPenNative()).sleepIngressAckVersion();
}

export async function exportSleepIngressState(handleId: string): Promise<string> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).exportSleepIngressState(handleId);
  return onRustHandle(handleId, handle, (sleep) => sleep.exportState(handleId));
}

export async function setSleepIngressLeaseDuration(handleId: string, durationMs: number): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).setSleepIngressLeaseDuration(handleId, durationMs);
  return onRustHandle(handleId, handle, (sleep) => sleep.setLeaseDuration(handleId, durationMs));
}

export async function releaseSleepIngressLease(handleId: string, digest: string): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).releaseSleepIngressLease(handleId, digest);
  return onRustHandle(handleId, handle, (sleep) => sleep.releaseLease(handleId, digest));
}

/** Trusts a sender. `nodeId` is the sender's Pen nodeId: Rust refuses one that is not the hash of the key. */
export async function addSleepIngressTrustedSender(handleId: string, ed25519Pub: string, nodeId: string): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).addSleepIngressTrustedSender(handleId, ed25519Pub);
  return onRustHandle(
    handleId,
    handle,
    (sleep) => sleep.pinSender(handleId, nodeId, ed25519Pub),
    (sleep) => retireForTrust(sleep, handleId),
  );
}

export async function setSleepIngressRequireAuth(handleId: string, require: boolean): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).setSleepIngressRequireAuth(handleId, require);
  return onRustHandle(
    handleId,
    handle,
    (sleep) => sleep.setRequireAuth(handleId, require),
    // Requiring authentication only narrows trust; turning it off under a stale result fails closed.
    (sleep) => (require ? undefined : retireForTrust(sleep, handleId)),
  );
}

export async function enqueueSleepIngressEnvelope(handleId: string, envelope: string): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).enqueueSleepIngressEnvelope(handleId, envelope);
  await onRustHandle(
    handleId,
    handle,
    (sleep) => sleep.enqueue(handleId, envelope),
    (sleep, seq) => sleep.withdraw(handleId, seq),
  );
}

export async function openSleepIngressEnvelope(handleId: string, envelope: string): Promise<string> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).openSleepIngressEnvelope(handleId, envelope);
  return onRustHandle(handleId, handle, (sleep) => sleep.open(handleId, envelope));
}

export async function drainSleepIngress(handleId: string): Promise<SleepDrainResult> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).drainSleepIngress(handleId);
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
  // Processed: the items are delivered, so their reservation is committed before they are returned.
  await (native as PenSleepRustNative | null)?.settleDrain(handleId, drained.token, true).catch(() => false);
  return JSON.parse(drained.json) as SleepDrainResult;
}

export async function pullSleepIngressFromRelay(options: PullSleepIngressOptions): Promise<SleepRelayPullResult> {
  const handle = rustHandle(options.handleId);
  if (handle === null) return (await loadPenNative()).pullSleepIngressFromRelay(options);
  const autoAck = options.autoAck ?? false;
  const pulled = await onRustHandle(
    options.handleId,
    handle,
    (sleep) =>
      sleep.pull({
        handleId: options.handleId,
        noiseKey: options.noiseKey,
        baseUrl: options.baseUrl.trim(),
        accountId: options.accountId,
        deviceId: options.deviceId,
        cursor: options.cursor ?? "",
        limit: options.limit ?? 64,
        autoAck,
        timeoutMs: options.timeoutMs ?? 15_000,
      }),
    // An auto-ACK pull already consumed its items (at-most-once, as with Go); there is nothing to give back.
    (sleep, result) => (autoAck ? undefined : sleep.releaseDelivery(options.handleId, result.delivery)),
  );
  const result = JSON.parse(pulled.json) as SleepRelayPullResult;
  return { ...result, items: result.items.map((item) => ({ ...item, handleId: options.handleId })) };
}

/** With a handle, `ackIds` are envelope digests and the ACK is bound to that queue (v2). */
export async function ackSleepIngressRelay(options: AckSleepIngressOptions): Promise<void> {
  const handleId = options.handleId;
  const handle = handleId === undefined ? null : rustHandle(handleId);
  if (handle === null || handleId === undefined) return (await loadPenNative()).ackSleepIngressRelay(options);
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

export async function postSealedSleepEnvelope(options: PostSealedSleepEnvelopeOptions): Promise<SleepPostResult> {
  const posted = await routed(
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
    (pen) => pen.postSealedSleepEnvelope(options),
  );
  return posted.value;
}

export async function sealSleepEnvelope(recipientPub: string, plaintext: string): Promise<string> {
  const sealed = await routed(
    (sleep) => sleep.seal(recipientPub, plaintext),
    (pen) => pen.sealSleepEnvelope(recipientPub, plaintext),
  );
  return sealed.value;
}

export async function sealSleepEnvelopeSigned(recipientPub: string, noiseKey: string, plaintext: string): Promise<string> {
  const sealed = await routed(
    (sleep) => sleep.sealSigned(recipientPub, noiseKey, plaintext),
    (pen) => pen.sealSleepEnvelopeSigned(recipientPub, noiseKey, plaintext),
  );
  return sealed.value;
}

/** Stops a handle on its own backend, also in the background (zeroizes its key and queue). */
export async function stopSleepIngress(handleId: string): Promise<void> {
  const handle = rustHandle(handleId);
  if (handle === null) return (await loadPenNative()).stopSleepIngress(handleId);
  rustHandles().delete(handleId);
  await (await rustNative())?.stop(handleId);
}
