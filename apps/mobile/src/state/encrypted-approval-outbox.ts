/**
 * The phone's offline approval outbox for one machine (Part 9 P9-2).
 *
 * Approvals answered while the machine is unreachable are sealed end to end by the native outbox
 * (`pen/mobile/offline_outbox.go`, through the goat-pen bridge) and saved sealed before the answer
 * counts as queued. Delivery is `lease -> send -> ack`; a send that fails leaves the lease to run out
 * and the approvals go again. A request is answered once on the phone (first reply wins) and once on
 * the machine (its arbiter refuses a second answer). A revoked machine or a lost data key fails
 * closed: the native outbox zeroes its keys, the store writes a tombstone and deletes the sealed
 * state, and an approval decided before the tombstone is refused if anything tries to queue it again.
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

/** The goat-pen bridge's OfflineOutbox handle (apps/mobile/modules/goat-pen/go/offline_outbox.go). */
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
}

function makeOutbox(deps: {
  readonly environmentId: string;
  readonly store: EncryptedOfflineStore;
  readonly native: OfflineOutboxNative;
  readonly now: () => number;
  readonly floorMs: number;
}): EncryptedApprovalOutbox {
  const { environmentId, store, native, now } = deps;
  // Set synchronously by failClosed: no change in flight may ack, save or queue after it.
  let fenced = false;
  let closing: Promise<OfflineTombstone> | null = null;
  let closed: OfflineTombstone | null = null;
  // one change at a time: every change ends with the sealed state saved
  let chain: Promise<unknown> = Promise.resolve();
  const serial = <A>(run: () => Promise<A>): Promise<A> => {
    const next = chain.then(run, run);
    chain = next.catch(() => undefined);
    return next;
  };
  const refused = async (): Promise<AnswerResult> => ({
    kind: "refused",
    tombstone:
      closed ?? (await (closing ?? store.wipe(environmentId, "ws-4401", now(), { active: true }))),
  });
  /** Saves the sealed state unless the outbox was fenced meanwhile (the store refuses a stale save too). */
  const persist = async (): Promise<boolean> => {
    if (fenced) return false;
    const dek = await store.ensureDek(environmentId);
    const sealed = await native.exportSealedState(dek);
    if (fenced) return false;
    await store.save(environmentId, sealed);
    return true;
  };
  /**
   * Fences at once, writes the tombstone (deleting the sealed state and data key) without waiting for
   * any change in flight, then zeroes the native outbox.
   */
  const failClosed = (reason: OfflineTombstoneReason): Promise<OfflineTombstone> => {
    fenced = true;
    closing ??= (async () => {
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
    })();
    return closing;
  };
  return {
    answer: ({ requestId, payload, decidedAtMs, ttlMs = DEFAULT_APPROVAL_TTL_MS }) =>
      serial(async (): Promise<AnswerResult> => {
        if (fenced) return refused();
        const tombstone = await store.tombstone(environmentId);
        if (tombstone?.active) return { kind: "refused", tombstone };
        if (decidedAtMs <= Math.max(deps.floorMs, tombstone?.atMs ?? 0)) return { kind: "stale" };
        if (payload.byteLength > MAX_OFFLINE_APPROVAL_BYTES) return { kind: "too-large" };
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
          if (!(await persist())) return refused();
        } catch (error) {
          if (error instanceof OfflineStoreRefusedError)
            return { kind: "refused", tombstone: error.tombstone };
          throw error;
        }
        return { kind: "queued", sequence };
      }),
    deliver: (send, max = MAX_OFFLINE_APPROVALS) =>
      serial(async () => {
        if (fenced) return 0;
        await native.purge(now());
        const lease = parseLease(await native.leaseJSON(max, DELIVERY_LEASE_MS, now()));
        if (lease.items.length === 0 || fenced) return 0;
        const leased = new Set(lease.items.map((item) => item.sequence));
        const taken = (await send(lease.items)).filter((sequence) => leased.has(sequence));
        // revoked while the send was out: nothing is acked or saved
        if (taken.length === 0 || fenced) return 0;
        const acked = await native.ack(lease.token, taken.join(","), now());
        await persist();
        return acked;
      }),
    pendingCount: () => native.pendingCount(),
    failClosed,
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
        outbox: makeOutbox({ environmentId, store, native, now, floorMs: loaded.floorMs }),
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
  const tombstone = await deps.store.tombstone(deps.environmentId);
  if (tombstone?.active) throw new OfflineStoreRefusedError(tombstone);
  const dek = await deps.store.ensureDek(deps.environmentId);
  await deps.store.save(deps.environmentId, await deps.native.exportSealedState(dek));
  return makeOutbox({ ...deps, floorMs: tombstone?.atMs ?? 0 });
}
