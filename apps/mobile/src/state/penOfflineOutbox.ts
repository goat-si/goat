import { requireOptionalNativeModule } from "expo";

import {
  beginPenServiceOperation,
  penServicesLaunch,
  settlePenServiceOperation,
  type PenServiceBackend,
  type PenServiceOutcome,
  type PenServiceTicket,
  type PenServiceTicketReason,
} from "../lib/penServicesSwitch";
import { type OfflineOutboxFactory, type OfflineOutboxNative, offlineErrorCode } from "./encrypted-approval-outbox";

/**
 * The phone's offline approval outbox v3 on Rust (Phase 2 L2-D-wire): `GoatPenRs.Outbox`
 * (apps/mobile/modules/goat-pen-rs, `GoatPenRs+Outbox.swift` / `GoatPenRsOutbox.kt`) over `PenOutboxRegistry`
 * (crates/goat2-client-ffi/src/pen_outbox_ffi.rs), shaped as the `OfflineOutboxFactory` / `OfflineOutboxNative` contract
 * of encrypted-approval-outbox.ts.
 *
 * Every call goes through the `outbox` group of penServicesSwitch.ts: it takes a ticket right before dispatch, calls the
 * synchronous native function and settles the ticket in the same JS turn, so an activation that retires (background,
 * reload, a fatal latch) before the call leaves nothing dispatched. `create` and `restore` read the phone identity first,
 * and only when the group launched on Rust; a failed read is `ERR_OFFLINE_IDENTITY`, never a lost key. A ticket that is not `rust` (the default
 * record, an older binary, a latch, the background, an app update reload) rejects with `ERR_OFFLINE_UNAVAILABLE` and
 * runs no native code: the outbox has no Go implementation. A Rust fault (`ERR_OFFLINE_INTERNAL`) or a broken binary
 * settles `fatal` and latches the group. A result whose activation retired is dropped: the native handle is closed and
 * every later call rejects `ERR_OFFLINE_STALE`. Dropping keys never waits for a ticket: `close` and a `revoke` the
 * switch refuses close the native handle at once.
 */

/** The functions of `GoatPenRs.Outbox` this module calls (besides `version`, which the switch reads). */
export const PEN_OUTBOX_NATIVE_FUNCTIONS = [
  "closeAll", "close", "create", "restore", "recipientPublicKey", "uplinkEpoch", "tombstone", "openDownlinkJson",
  "commitDownlink", "enqueueApproval", "leaseJson", "ack", "release", "purge", "pendingCount", "exportSealedState",
  "revoke",
] as const;

/** `GoatPenRs.Outbox`. Binary values are unpadded base64url, the data key 64 hex digits, numbers safe integers. */
export interface PenOutboxNativeClass {
  readonly closeAll: () => number;
  readonly close: (handle: number) => boolean;
  /** JSON `{identity, deviceId, hostNodeId, hostSignPub, recipientKey?, maxDepth?, maxPayload?}`; returns a handle. */
  readonly create: (optionsJson: string) => number;
  readonly restore: (sealed: string, dekHex: string, identityJson: string) => number;
  readonly recipientPublicKey: (handle: number) => string;
  readonly uplinkEpoch: (handle: number) => number;
  readonly tombstone: (handle: number) => string;
  readonly openDownlinkJson: (handle: number, envelope: string, nowMs: number) => string;
  readonly commitDownlink: (handle: number, sequence: number) => unknown;
  readonly enqueueApproval: (handle: number, requestId: string, payload: string, ttlMs: number, nowMs: number) => number;
  readonly leaseJson: (handle: number, max: number, leaseMs: number, nowMs: number) => string;
  readonly ack: (handle: number, token: string, sequencesCsv: string, nowMs: number) => number;
  readonly release: (handle: number, token: string) => number;
  readonly purge: (handle: number, nowMs: number) => number;
  readonly pendingCount: (handle: number) => number;
  readonly exportSealedState: (handle: number, dekHex: string) => string;
  readonly revoke: (handle: number, reason: string, nowMs: number) => string;
}

/** The phone's Pen identity (unpadded base64url keys), as the Rust transport takes it (`localNoiseKey`, `localSignKey`). */
export interface PenOutboxIdentity {
  readonly noiseKey: string;
  readonly signKey?: string;
}

export interface PenOfflineOutboxCreateInput {
  readonly deviceId: string;
  readonly hostNodeId: string;
  /** The machine's pinned Ed25519 key (unpadded base64url). */
  readonly hostSignPub: string;
  /** Omit to let Rust generate the P-256 key the machine seals to (read it with `recipientPublicKey`). */
  readonly recipientKey?: string;
  readonly maxDepth?: number;
  readonly maxPayload?: number;
}

/** An opened host envelope; `payload` (base64url) is absent for an uplink key grant, which is applied at once. */
export interface PenOfflineDownlink {
  readonly kind: number;
  readonly requestId: string;
  readonly sequence: number;
  readonly payload?: string;
}

export interface PenOfflineOutboxHandle extends OfflineOutboxNative {
  /** Drops the native outbox (its keys are zeroized). Idempotent; needs no ticket. */
  readonly close: () => Promise<void>;
  /** The unpadded base64url P-256 key the machine seals to ("" once revoked). */
  readonly recipientPublicKey: () => Promise<string>;
  readonly uplinkEpoch: () => Promise<number>;
  readonly openDownlink: (envelope: string, nowMs: number) => Promise<PenOfflineDownlink>;
  /** Records a message as applied (after the app applied and saved it); its redelivery is then ERR_OFFLINE_REPLAY. */
  readonly commitDownlink: (sequence: number) => Promise<void>;
  readonly release: (token: string) => Promise<number>;
}

export interface PenOfflineOutboxFactory extends OfflineOutboxFactory {
  readonly create: (input: PenOfflineOutboxCreateInput) => Promise<PenOfflineOutboxHandle>;
  readonly restore: (sealed: string, dekHex: string) => Promise<PenOfflineOutboxHandle>;
}

export interface PenOfflineOutboxDependencies {
  readonly identity: () => PenOutboxIdentity | Promise<PenOutboxIdentity>;
  readonly native?: () => PenOutboxNativeClass | null | undefined;
  /** The outbox group's backend for this launch (default: `penServicesLaunch().outbox.backend`). */
  readonly launchBackend?: () => PenServiceBackend;
  readonly begin?: (group: "outbox") => PenServiceTicket;
  readonly settle?: (ticket: PenServiceTicket, outcome: PenServiceOutcome) => ReturnType<typeof settlePenServiceOperation>;
}

/** A refusal of this layer: `ERR_OFFLINE_UNAVAILABLE` (the switch served the fallback) or `ERR_OFFLINE_STALE`. */
export class PenOutboxError extends Error {
  readonly code: "ERR_OFFLINE_UNAVAILABLE" | "ERR_OFFLINE_STALE" | "ERR_OFFLINE_CLOSED" | "ERR_OFFLINE_IDENTITY";
  readonly reason: PenServiceTicketReason | "stale" | "closed" | "identity";
  constructor(code: PenOutboxError["code"], reason: PenOutboxError["reason"]) {
    super(`${code}: the offline outbox is not available (${reason})`);
    this.name = "PenOutboxError";
    this.code = code;
    this.reason = reason;
  }
}

const stale = () => new PenOutboxError("ERR_OFFLINE_STALE", "stale");

/** Coded outbox errors are domain results; anything else from Rust or the bridge is a fault. */
function outcomeOf(error: unknown): "error" | "fatal" {
  const code = offlineErrorCode(error);
  if (code === null || code === "ERR_OFFLINE_INTERNAL") return "fatal";
  return code.startsWith("ERR_OFFLINE_") || code === "ERR_SEALED_KEY_LOST" ? "error" : "fatal";
}

const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/** Unpadded base64url. */
export function toBase64Url(bytes: Uint8Array): string {
  const out: string[] = [];
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i]!;
    const b = bytes[i + 1];
    const c = bytes[i + 2];
    out.push(ALPHABET[a >> 2]!, ALPHABET[((a & 3) << 4) | ((b ?? 0) >> 4)]!);
    if (b !== undefined) out.push(ALPHABET[((b & 15) << 2) | ((c ?? 0) >> 6)]!);
    if (c !== undefined) out.push(ALPHABET[c & 63]!);
  }
  return out.join("");
}

function parseDownlink(raw: string): PenOfflineDownlink {
  const value: unknown = JSON.parse(raw);
  const { kind, requestId, sequence, payload } = (value ?? {}) as Record<string, unknown>;
  if (typeof kind !== "number" || typeof requestId !== "string" || typeof sequence !== "number" ||
    (payload !== undefined && typeof payload !== "string")) {
    throw new TypeError("Bad offline downlink.");
  }
  return payload === undefined ? { kind, requestId, sequence } : { kind, requestId, sequence, payload };
}

// closeAll once per JS runtime: handles an earlier runtime opened can never be reached again.
const slot = globalThis as typeof globalThis & { __GOAT_PEN_OUTBOX_RUNTIME_CLEARED__?: boolean };

export function resetPenOfflineOutboxForTests(): void {
  delete slot.__GOAT_PEN_OUTBOX_RUNTIME_CLEARED__;
}

interface Resolved {
  readonly native: () => PenOutboxNativeClass | null | undefined;
  readonly launchBackend: () => PenServiceBackend;
  readonly begin: (group: "outbox") => PenServiceTicket;
  readonly settle: (ticket: PenServiceTicket, outcome: PenServiceOutcome) => ReturnType<typeof settlePenServiceOperation>;
}

const defaultNative = () =>
  requireOptionalNativeModule<{ readonly Outbox?: PenOutboxNativeClass }>("GoatPenRs")?.Outbox;

/** A Rust ticket for one operation, or ERR_OFFLINE_UNAVAILABLE (the fallback ticket is settled, nothing runs). */
function admit(deps: Resolved): PenServiceTicket {
  const ticket = deps.begin("outbox");
  if (ticket.backend !== "rust") {
    deps.settle(ticket, "ok");
    throw new PenOutboxError("ERR_OFFLINE_UNAVAILABLE", ticket.reason);
  }
  return ticket;
}

/**
 * One ticketed native call, synchronous from begin to settle. `onStale` sees the native result (undefined when the
 * call threw) of a call whose activation retired; the call then rejects ERR_OFFLINE_STALE.
 */
function dispatch<T>(deps: Resolved, call: (native: PenOutboxNativeClass) => T, onStale: (value: T | undefined) => void): T {
  return run(deps, admit(deps), call, onStale);
}

/** Calls native under an admitted Rust ticket and settles it once. */
function run<T>(
  deps: Resolved,
  ticket: PenServiceTicket,
  call: (native: PenOutboxNativeClass) => T,
  onStale: (value: T | undefined) => void,
): T {
  let value: T;
  try {
    const native = deps.native();
    if (!native) throw new TypeError("GoatPenRs.Outbox is missing.");
    value = call(native);
  } catch (error) {
    if (deps.settle(ticket, outcomeOf(error)) === "stale") {
      onStale(undefined);
      throw stale();
    }
    throw error;
  }
  if (deps.settle(ticket, "ok") === "stale") {
    onStale(value);
    throw stale();
  }
  return value;
}

/** Runs a synchronous body as a promise (a throw becomes a rejection). */
function settled<T>(body: () => T): Promise<T> {
  try {
    return Promise.resolve(body());
  } catch (error) {
    return Promise.reject(error);
  }
}

function closeQuietly(deps: Resolved, handle: number): void {
  try {
    deps.native()?.close(handle);
  } catch {
    // the handle is unreachable either way
  }
}

function makeHandle(deps: Resolved, handle: number): PenOfflineOutboxHandle {
  let state: "open" | "closed" | "stale" = "open";
  const drop = (next: "closed" | "stale") => {
    if (state === "open") closeQuietly(deps, handle);
    if (state !== "stale") state = next;
  };
  const op = <T>(call: (native: PenOutboxNativeClass) => T): Promise<T> =>
    settled(() => {
      if (state === "stale") throw stale();
      if (state === "closed") throw new PenOutboxError("ERR_OFFLINE_CLOSED", "closed");
      return dispatch(deps, call, () => drop("stale"));
    });
  return {
    enqueueApproval: (requestId, payload, ttlMs, nowMs) =>
      op((n) => n.enqueueApproval(handle, requestId, toBase64Url(payload), ttlMs, nowMs)),
    leaseJSON: (max, leaseMs, nowMs) => op((n) => n.leaseJson(handle, max, leaseMs, nowMs)),
    ack: (token, sequencesCsv, nowMs) => op((n) => n.ack(handle, token, sequencesCsv, nowMs)),
    purge: (nowMs) => op((n) => n.purge(handle, nowMs)),
    pendingCount: () => op((n) => n.pendingCount(handle)),
    exportSealedState: (dekHex) => op((n) => n.exportSealedState(handle, dekHex)),
    revoke: (reason, nowMs) =>
      op((n) => n.revoke(handle, reason, nowMs)).catch((error: unknown) => {
        // the switch refused Rust: the keys still go now
        if (error instanceof PenOutboxError && error.code === "ERR_OFFLINE_UNAVAILABLE") drop("closed");
        throw error;
      }),
    recipientPublicKey: () => op((n) => n.recipientPublicKey(handle)),
    uplinkEpoch: () => op((n) => n.uplinkEpoch(handle)),
    openDownlink: (envelope, nowMs) => op((n) => n.openDownlinkJson(handle, envelope, nowMs)).then(parseDownlink),
    commitDownlink: (sequence) => op((n) => void n.commitDownlink(handle, sequence)),
    release: (token) => op((n) => n.release(handle, token)),
    close: async () => {
      drop("closed");
    },
  };
}

/** The Rust outbox factory. `restore` fits `openEncryptedApprovalOutbox`; `create` makes the outbox of a new pairing. */
export function createPenOfflineOutboxFactory(dependencies: PenOfflineOutboxDependencies): PenOfflineOutboxFactory {
  const deps: Resolved = {
    native: dependencies.native ?? defaultNative,
    launchBackend: dependencies.launchBackend ?? (() => penServicesLaunch().outbox.backend),
    begin: dependencies.begin ?? beginPenServiceOperation,
    settle: dependencies.settle ?? settlePenServiceOperation,
  };
  const open = async (call: (native: PenOutboxNativeClass, identity: PenOutboxIdentity) => number) => {
    // a group that did not launch on Rust is refused (and counted) without reading the identity
    if (deps.launchBackend() !== "rust") {
      const ticket = deps.begin("outbox");
      deps.settle(ticket, "ok");
      throw new PenOutboxError("ERR_OFFLINE_UNAVAILABLE", ticket.reason);
    }
    let identity: PenOutboxIdentity;
    try {
      const { noiseKey, signKey } = await dependencies.identity();
      identity = signKey === undefined ? { noiseKey } : { noiseKey, signKey };
    } catch {
      throw new PenOutboxError("ERR_OFFLINE_IDENTITY", "identity");
    }
    // ticket, native call and settlement in one turn: a retirement during the read leaves nothing to dispatch
    const handle = dispatch(
      deps,
      (native) => {
        if (slot.__GOAT_PEN_OUTBOX_RUNTIME_CLEARED__ !== true) {
          native.closeAll();
          slot.__GOAT_PEN_OUTBOX_RUNTIME_CLEARED__ = true;
        }
        return call(native, identity);
      },
      (created) => {
        if (created !== undefined) closeQuietly(deps, created);
      },
    );
    return makeHandle(deps, handle);
  };
  return {
    create: ({ deviceId, hostNodeId, hostSignPub, recipientKey, maxDepth, maxPayload }) =>
      open((native, identity) =>
        native.create(JSON.stringify({ identity, deviceId, hostNodeId, hostSignPub, recipientKey, maxDepth, maxPayload })),
      ),
    restore: (sealed, dekHex) => open((native, identity) => native.restore(sealed, dekHex, JSON.stringify(identity))),
  };
}
