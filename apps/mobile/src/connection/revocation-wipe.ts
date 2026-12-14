/**
 * Fail-closed wipe of a machine's offline data (Part 9 P9-2).
 *
 * When the machine refuses this phone (relay or socket close 4401, or a mesh-wide room revocation),
 * or the outbox's data key is lost, the open outbox zeroes its keys and the store writes a tombstone
 * and deletes the sealed state and data key. Forgetting a machine wipes the same way with a tombstone
 * that does not refuse a later pairing but still keeps approvals decided before it from coming back.
 */

import {
  encryptedOfflineStore,
  type EncryptedOfflineStore,
  type OfflineTombstone,
  type OfflineTombstoneReason,
} from "../persistence/encrypted-offline-store";
import { clearDisplayData } from "../persistence/pairedDisplayCache";
import type { EncryptedApprovalOutbox } from "../state/encrypted-approval-outbox";

/** The close code a machine or relay refuses a phone with. */
export const REVOCATION_CLOSE_CODE = 4401;

export type RevocationCause = Extract<
  OfflineTombstoneReason,
  "ws-4401" | "room-revoked" | "sealed-key-lost"
>;

export function isRevocationClose(code: number | null | undefined): boolean {
  return code === REVOCATION_CLOSE_CODE;
}

const openOutboxes = new Map<string, EncryptedApprovalOutbox>();

/** Registers the open outbox of a machine so a revocation reaches it; returns the unregister call. */
export function registerOfflineOutbox(
  environmentId: string,
  outbox: EncryptedApprovalOutbox,
): () => void {
  openOutboxes.set(environmentId, outbox);
  return () => {
    if (openOutboxes.get(environmentId) === outbox) openOutboxes.delete(environmentId);
  };
}

async function wipe(
  environmentId: string,
  reason: OfflineTombstoneReason,
  deps: { readonly store: EncryptedOfflineStore; readonly now: () => number },
): Promise<OfflineTombstone> {
  try {
    clearDisplayData(environmentId);
  } catch {
    console.warn("Could not clear local display data.");
  }
  const active = reason === "ws-4401" || reason === "room-revoked";
  const outbox = openOutboxes.get(environmentId);
  openOutboxes.delete(environmentId);
  if (outbox !== undefined) {
    try {
      await outbox.failClosed(reason);
    } catch {
      // the store wipe below still lands: the native handle may already be gone
    }
  }
  // the outbox wrote its tombstone already; this one also covers a machine whose outbox was not open
  return deps.store.wipe(environmentId, reason, deps.now(), { active });
}

/** A machine refused this phone or the data key is gone: fail closed. */
export function wipeRevokedEnvironment(
  environmentId: string,
  cause: RevocationCause,
  deps: { readonly store: EncryptedOfflineStore; readonly now: () => number } = {
    store: encryptedOfflineStore,
    now: Date.now,
  },
): Promise<OfflineTombstone> {
  return wipe(environmentId, cause, deps);
}

/** Wipes on a socket close: only a 4401 counts. Returns the tombstone, or null for other codes. */
export async function wipeOnRevocationClose(
  environmentId: string,
  closeCode: number | null | undefined,
  deps?: { readonly store: EncryptedOfflineStore; readonly now: () => number },
): Promise<OfflineTombstone | null> {
  if (!isRevocationClose(closeCode)) return null;
  return wipeRevokedEnvironment(environmentId, "ws-4401", deps);
}

/** The machine was forgotten (environment-owned data cleanup). */
export function clearEncryptedOfflineDataForEnvironment(
  environmentId: string,
  deps: { readonly store: EncryptedOfflineStore; readonly now: () => number } = {
    store: encryptedOfflineStore,
    now: Date.now,
  },
): Promise<OfflineTombstone> {
  return wipe(environmentId, "environment-removed", deps);
}
