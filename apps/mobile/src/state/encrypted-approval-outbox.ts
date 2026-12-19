/**
 * The phone's offline approval outbox for one machine (Part 9 P9-2).
 *
 * Approvals answered while the machine is unreachable are sealed end to end by the native outbox
 * (goat2-mobile-transport `svc/outbox.rs`, through goat-pen-rs) and saved sealed before the answer
 * counts as queued. Delivery is `lease -> send -> ack`; a send that fails leaves the lease to run out
 * and the approvals go again. A request is answered once on the phone (first reply wins) and once on
 * the machine (its arbiter refuses a second answer). A revoked machine or a lost data key fails
 * closed: the native outbox zeroes its keys, the store writes a tombstone and deletes the sealed
 * state, and an approval decided before the tombstone is refused if anything tries to queue it again.
 *
 * The native outbox runs in memory and the sealed state on disk is the truth: when a change (a queued answer, an ack)
 * cannot be saved, the wrapper closes the native outbox and refuses every later call (`ERR_OFFLINE_CLOSED`), so an
 * answer reported as failed is never delivered. The owner reopens it from disk (`openEncryptedApprovalOutbox`).
 *
 * One wrapper per store and environment is live: opening or adopting another one first stops the live one from starting
 * changes, waits for its change in flight, closes it, and only then reads the disk, so two wrappers never overwrite each
 * other's saved state and a superseded one never sends. An open wrapper only reads the existing data key; when the key
 * is gone it fails closed (`sealed-key-lost`) instead of sealing the queue under a new one.
 */

import {
  type EncryptedOfflineStore,
  OfflineStoreRefusedError,
  type OfflineTombstone,
  type OfflineTombstoneReason,
} from "../persistence/encrypted-offline-store";

export const MAX_OFFLINE_APPROVALS = 256;
export const MAX_OFFLINE_APPROVAL_BYTES = 64 * 1024;
export const DEFAULT_APPROVAL_TTL_MS = 24 * 60 * 60 * 1000;
const DELIVERY_LEASE_MS = 30_000;

/** A native OfflineOutbox handle: GoatPenRs.Outbox since mobile Pen L3-A (penOfflineOutbox.ts adapts it). */
export interface OfflineOutboxNative {
  readonly enqueueApproval: (
    requestId: string,
    payload: Uint8Array,
    ttlMs: number,
    nowMs: number,
  ) => Promise<number>;
  /** `{token, items: [{sequence, requestId, envelope}]}` */
  readonly leaseJSON: (max: number, leaseMs: number, nowMs: number) => Promise<string>;
  readonly ack: (token: string, sequencesCsv: string, nowMs: number) => Promise<number>;
  readonly purge: (nowMs: number) => Promise<number>;
  readonly pendingCount: () => Promise<number>;
  /** Base64 sealed state under the hex data key. */
  readonly exportSealedState: (dekHex: string) => Promise<string>;
  /** Zeroes the keys and drops the queue; returns the tombstone JSON. */
  readonly revoke: (reason: string, nowMs: number) => Promise<string>;
  /** Drops the native outbox and its keys (idempotent). */
  readonly close?: () => Promise<void>;
}

export interface OfflineOutboxFactory {
  /** Rejects with code ERR_SEALED_KEY_LOST when the data key does not open the state. */
  readonly restore: (sealed: string, dekHex: string) => Promise<OfflineOutboxNative>;
}

export interface OfflineApprovalItem {
  readonly sequence: number;
  readonly requestId: string;
  /** Base64url sealed approval for the machine. */
  readonly envelope: string;
}

export type AnswerResult =
  | { readonly kind: "queued"; readonly sequence: number }
  | { readonly kind: "already-answered" }
  | { readonly kind: "stale" }
  | { readonly kind: "queue-full" }
  | { readonly kind: "too-large" }
  | { readonly kind: "refused"; readonly tombstone: OfflineTombstone };

export type OpenResult =
  | { readonly kind: "open"; readonly outbox: EncryptedApprovalOutbox }
  | { readonly kind: "empty"; readonly floorMs: number }
  | { readonly kind: "refused"; readonly tombstone: OfflineTombstone };

/** The ERR_* code of a bridge error (CodedError.code, or the code that starts the message). */
/** The outbox was disposed, or closed because a change could not be saved: reopen it from disk. */
export class OfflineOutboxClosedError extends Error {
  readonly code = "ERR_OFFLINE_CLOSED";
  constructor() {
    super("ERR_OFFLINE_CLOSED: the offline outbox was closed; reopen it from its saved state.");
    this.name = "OfflineOutboxClosedError";
  }
}

export function offlineErrorCode(error: unknown): string | null {
  if (typeof error !== "object" || error === null) return null;
  const { code, message } = error as { code?: unknown; message?: unknown };
  if (typeof code === "string" && code.startsWith("ERR_")) return code;
  if (typeof message === "string") return /^(ERR_[A-Z_]+):/.exec(message)?.[1] ?? null;
  return null;
}

function parseLease(raw: string): { token: string; items: ReadonlyArray<OfflineApprovalItem> } {
  const value: unknown = JSON.parse(raw);
  if (typeof value !== "object" || value === null) throw new TypeError("Bad offline lease.");
  const { token, items } = value as { token?: unknown; items?: unknown };
  if (typeof token !== "string" || !Array.isArray(items)) throw new TypeError("Bad offline lease.");
  return {
    token,
    items: items.map((item: unknown) => {
      const { sequence, requestId, envelope } = (item ?? {}) as Record<string, unknown>;
      if (
        typeof sequence !== "number" ||
        typeof requestId !== "string" ||
        typeof envelope !== "string"
      ) {
        throw new TypeError("Bad offline lease item.");
      }
      return { sequence, requestId, envelope };
    }),
  };
}

export interface EncryptedApprovalOutbox {
  readonly answer: (input: {
    readonly requestId: string;
    readonly payload: Uint8Array;
    /** When the person decided (an approval decided before a tombstone is stale). */
    readonly decidedAtMs: number;
    readonly ttlMs?: number;
  }) => Promise<AnswerResult>;
  /**
   * Leases queued approvals and hands them to `send`, which returns the sequences the machine took;
   * those are acked. Returns how many were acked.
   */
  readonly deliver: (
    send: (items: ReadonlyArray<OfflineApprovalItem>) => Promise<ReadonlyArray<number>>,
    max?: number,
  ) => Promise<number>;
  readonly pendingCount: () => Promise<number>;
  readonly failClosed: (reason: OfflineTombstoneReason) => Promise<OfflineTombstone>;
  /** Closes the native outbox (idempotent); every later call is refused. The saved state stays. */
  readonly dispose: () => Promise<void>;
}

/** The live wrapper of one store and environment, and the queue that serializes opening it. */
interface OwnerSlot {
  owner: {
    readonly supersede: () => Promise<void>;
    readonly failClosed: (reason: OfflineTombstoneReason) => Promise<OfflineTombstone>;
  } | null;
  turn: Promise<unknown>;
}

const ownerSlots = new WeakMap<EncryptedOfflineStore, Map<string, OwnerSlot>>();

function ownerSlot(store: EncryptedOfflineStore, environmentId: string): OwnerSlot {
  let slots = ownerSlots.get(store);
  if (!slots) {
    slots = new Map();
    ownerSlots.set(store, slots);
  }
  let slot = slots.get(environmentId);
  if (!slot) {
    slot = { owner: null, turn: Promise.resolve() };
    slots.set(environmentId, slot);
  }
  return slot;
}

/** Runs an open or adopt once the previous one finished and the live wrapper was drained and closed. */
function takeOwnership<A>(store: EncryptedOfflineStore, environmentId: string, run: (slot: OwnerSlot) => Promise<A>): Promise<A> {
  const slot = ownerSlot(store, environmentId);
  const next = slot.turn.then(async () => {
    await slot.owner?.supersede();
    return run(slot);
  });
  slot.turn = next.catch(() => undefined);
  return next;
}

async function closeNative(native: OfflineOutboxNative): Promise<void> {
  try {
    await native.close?.();
  } catch {
    // the native outbox is unreachable either way
  }
}

function makeOutbox(deps: {
  readonly environmentId: string;
  readonly store: EncryptedOfflineStore;
  readonly native: OfflineOutboxNative;
  readonly now: () => number;
  readonly floorMs: number;
  readonly slot: OwnerSlot;
}): EncryptedApprovalOutbox {
  const { environmentId, store, native, now } = deps;
  // Set synchronously by failClosed: no change in flight may ack, save or queue after it.
  let fenced = false;
  let closing: Promise<OfflineTombstone> | null = null;
  let closed: OfflineTombstone | null = null;
  // Set by dispose or by a change that could not be saved: the native state is no longer the saved one.
  let invalid = false;
  let closingNative: Promise<void> | null = null;
  const invalidate = (): Promise<void> => {
    invalid = true;
    if (deps.slot.owner === owner) deps.slot.owner = null;
    closingNative ??= closeNative(native);
    return closingNative;
  };
  // one change at a time: every change ends with the sealed state saved
  let chain: Promise<unknown> = Promise.resolve();
  const serial = <A>(run: () => Promise<A>): Promise<A> => {
    const next = chain.then(run, run);
    chain = next.catch(() => undefined);
    return next;
  };
  // Set when another wrapper takes over: no new change starts, the one in flight still finishes and saves.
  let stopping = false;
  const owner = {
    supersede: async () => {
      stopping = true;
      await chain;
      await invalidate();
    },
    failClosed: (reason: OfflineTombstoneReason) => failClosed(reason),
  };
  deps.slot.owner = owner;
  /** The existing data key; a vanished one fails the outbox closed (`sealed-key-lost`) and returns its tombstone. */
  const dataKey = async (): Promise<{ readonly dek: string } | { readonly tombstone: OfflineTombstone }> => {
    try {
      const dek = await store.existingDek(environmentId);
      return dek === null ? { tombstone: await failClosed("sealed-key-lost") } : { dek };
    } catch (error) {
      if (error instanceof OfflineStoreRefusedError) return { tombstone: error.tombstone };
      throw error;
    }
  };
  const refused = async (): Promise<AnswerResult> => ({
    kind: "refused",
    tombstone:
      closed ?? (await (closing ?? store.wipe(environmentId, "ws-4401", now(), { active: true }))),
  });
  /**
   * Saves the sealed state after a native change unless the outbox was fenced meanwhile (the store refuses a stale save
   * too). A failure closes the native outbox before it is rethrown: its change exists only in memory.
   */
  const persist = async (dek: string): Promise<boolean> => {
    try {
      if (fenced) return false;
      if (invalid) throw new OfflineOutboxClosedError();
      const sealed = await native.exportSealedState(dek);
      if (fenced) return false;
      await store.save(environmentId, sealed);
      return true;
    } catch (error) {
      await invalidate();
      throw error;
    }
  };
  /**
   * Fences at once, writes the tombstone (deleting the sealed state and data key) without waiting for
   * any change in flight, then zeroes the native outbox.
   */
  const failClosed = (reason: OfflineTombstoneReason): Promise<OfflineTombstone> => {
    // a superseded wrapper revokes through the live one, whose keys must go too
    const live = deps.slot.owner;
    if (live !== null && live !== owner && closing === null) return live.failClosed(reason);
    fenced = true;
    closing ??= (async () => {
      try {
        const atMs = now();
        closed = await store.wipe(environmentId, reason, atMs, {
          active: reason !== "sealed-key-lost" && reason !== "environment-removed",
        });
        try {
          await native.revoke(reason, atMs);
        } catch {
          // the tombstone already refuses everything; the handle may be gone
        }
        return closed;
      } finally {
        // the keys go even when the wipe or the revoke failed
        await invalidate();
      }
    })();
    return closing;
  };
  return {
    answer: ({ requestId, payload, decidedAtMs, ttlMs = DEFAULT_APPROVAL_TTL_MS }) =>
      serial(async (): Promise<AnswerResult> => {
        if (fenced) return refused();
        if (invalid || stopping) throw new OfflineOutboxClosedError();
        const tombstone = await store.tombstone(environmentId);
        if (tombstone?.active) return { kind: "refused", tombstone };
        if (decidedAtMs <= Math.max(deps.floorMs, tombstone?.atMs ?? 0)) return { kind: "stale" };
        if (payload.byteLength > MAX_OFFLINE_APPROVAL_BYTES) return { kind: "too-large" };
        // read the data key before the native change, so the change and its save are not split by a Keychain wait
        const key = await dataKey();
        if ("tombstone" in key) return { kind: "refused", tombstone: key.tombstone };
        const { dek } = key;
        if (fenced) return refused();
        if (invalid) throw new OfflineOutboxClosedError();
        let sequence: number;
        try {
          sequence = await native.enqueueApproval(requestId, payload, ttlMs, now());
        } catch (error) {
          if (fenced) return refused();
          switch (offlineErrorCode(error)) {
            case "ERR_OFFLINE_ALREADY_ANSWERED":
              return { kind: "already-answered" };
            case "ERR_OFFLINE_QUEUE_FULL":
              return { kind: "queue-full" };
            case "ERR_OFFLINE_PAYLOAD_TOO_LARGE":
              return { kind: "too-large" };
            default:
              throw error;
          }
        }
        try {
          if (!(await persist(dek))) return refused();
        } catch (error) {
          if (error instanceof OfflineStoreRefusedError)
            return { kind: "refused", tombstone: error.tombstone };
          throw error;
        }
        return { kind: "queued", sequence };
      }),
    deliver: async (send, max = MAX_OFFLINE_APPROVALS) => {
      // the send runs outside the change queue, so a reopen inside it never waits on itself
      const lease = await serial(async () => {
        if (fenced || invalid || stopping) return null;
        // a data key that vanished fails closed before anything is sent
        const key = await dataKey();
        if ("tombstone" in key || fenced || invalid || stopping) return null;
        await native.purge(now());
        const leased = parseLease(await native.leaseJSON(max, DELIVERY_LEASE_MS, now()));
        return leased.items.length === 0 || fenced || invalid || stopping ? null : leased;
      });
      // the queued step has finished: a revocation or takeover may have landed since its last check
      if (lease === null || fenced || invalid || stopping) return 0;
      const leased = new Set(lease.items.map((item) => item.sequence));
      const taken = (await send(lease.items)).filter((sequence) => leased.has(sequence));
      if (taken.length === 0) return 0;
      return serial(async () => {
        // revoked, superseded or closed while the send was out: nothing is acked or saved (the lease runs out)
        if (fenced || invalid || stopping) return 0;
        const key = await dataKey();
        if ("tombstone" in key || fenced || invalid || stopping) return 0;
        const acked = await native.ack(lease.token, taken.join(","), now());
        await persist(key.dek);
        return acked;
      });
    },
    pendingCount: () =>
      invalid || stopping ? Promise.reject(new OfflineOutboxClosedError()) : native.pendingCount(),
    failClosed,
    dispose: invalidate,
  };
}

/**
 * Opens the outbox saved for a machine. A lost data key (missing from the Keychain, or not opening the
 * sealed state) fails closed at once: tombstone, sealed state deleted, `refused`.
 */
export async function openEncryptedApprovalOutbox(deps: {
  readonly environmentId: string;
  readonly store: EncryptedOfflineStore;
  readonly factory: OfflineOutboxFactory;
  readonly now: () => number;
}): Promise<OpenResult> {
  const { environmentId, store, factory, now } = deps;
  return takeOwnership(store, environmentId, (slot) => openOwned({ ...deps, slot }));
}

async function openOwned(deps: {
  readonly environmentId: string;
  readonly store: EncryptedOfflineStore;
  readonly factory: OfflineOutboxFactory;
  readonly now: () => number;
  readonly slot: OwnerSlot;
}): Promise<OpenResult> {
  const { environmentId, store, factory, now, slot } = deps;
  const loaded = await store.load(environmentId);
  switch (loaded.kind) {
    case "tombstoned":
      return { kind: "refused", tombstone: loaded.tombstone };
    case "empty":
      return { kind: "empty", floorMs: loaded.floorMs };
    case "key-lost":
      return {
        kind: "refused",
        tombstone: await store.wipe(environmentId, "sealed-key-lost", now(), { active: false }),
      };
    case "sealed": {
      let native: OfflineOutboxNative;
      try {
        native = await factory.restore(loaded.sealed, loaded.dek);
      } catch (error) {
        if (offlineErrorCode(error) !== "ERR_SEALED_KEY_LOST") throw error;
        return {
          kind: "refused",
          tombstone: await store.wipe(environmentId, "sealed-key-lost", now(), { active: false }),
        };
      }
      return {
        kind: "open",
        outbox: makeOutbox({ environmentId, store, native, now, floorMs: loaded.floorMs, slot }),
      };
    }
  }
}

/** Wraps a freshly created native outbox (a new pairing) and saves it sealed at once. */
export async function adoptEncryptedApprovalOutbox(deps: {
  readonly environmentId: string;
  readonly store: EncryptedOfflineStore;
  readonly native: OfflineOutboxNative;
  readonly now: () => number;
}): Promise<EncryptedApprovalOutbox> {
  // the caller hands the native outbox over: it is closed unless the wrapper takes it
  try {
    return await takeOwnership(deps.store, deps.environmentId, async (slot) => {
      const tombstone = await deps.store.tombstone(deps.environmentId);
      if (tombstone?.active) throw new OfflineStoreRefusedError(tombstone);
      const dek = await deps.store.ensureDek(deps.environmentId);
      await deps.store.save(deps.environmentId, await deps.native.exportSealedState(dek));
      return makeOutbox({ ...deps, floorMs: tombstone?.atMs ?? 0, slot });
    });
  } catch (error) {
    await closeNative(deps.native);
    throw error;
  }
}
