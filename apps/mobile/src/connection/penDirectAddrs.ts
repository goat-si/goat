import { secureStore } from "../persistence/namespaced-secure-store";
import { MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX, type PenMachine } from "./penMachines";
import { nodeItems, type SecureItems } from "./penSecureItems";
import { activeRustPenAdapter } from "./penTransportBridge";
import { forgetPenSocketNodeState } from "./penSocket";
import { armPenHintInit, penTransportLaunch } from "./penTransportSwitch";
import { penDirectHintSlot as slot, rustPenDirectHints, type PenDirectHintNative } from "./penDirectHintOwner";

export { rustPenDirectHints, type PenDirectHintNative };

async function waitForLoad(native: PenDirectHintNative, loaded: () => void): Promise<void> {
  // Yield the serial queue to pending forgets between short waits, even during a slow file load.
  while (rustPenDirectHints() === native) {
    if (await native.directHintsReady(250)) {
      loaded();
      return;
    }
  }
}

/**
 * Claims the direct-hint file for the Rust store once per JS runtime ("claimed"), or adopts the provider this process
 * already has from an earlier JS runtime ("adopted": a JS reload keeps native state). Otherwise ("memory") the hint-load
 * crash guard latched the file off, the marker cannot be armed or the native build cannot claim it: Rust keeps hints in
 * memory, the file is never loaded, and a forget deletes it (mobile Pen L3-A: no Go owner remains).
 */
export function claimPenDirectHintOwner(
  lookup: () => PenDirectHintNative | null,
  foreground: boolean,
): "claimed" | "adopted" | "memory" {
  if (slot.__GOAT_PEN_DIRECT_HINT_OWNER__ !== undefined) return rustPenDirectHints() ? "claimed" : "memory";
  let disarm: (() => void) | undefined;
  let native: PenDirectHintNative | null = null;
  try {
    native = lookup();
    if (!penTransportLaunch().hintFile) {
      if (native?.directHintsClaimed?.() === true) {
        slot.__GOAT_PEN_DIRECT_HINT_OWNER__ = native;
        return "adopted";
      }
    } else if (typeof native?.claimDirectHints === "function") {
      const marker = foreground ? armPenHintInit() : undefined;
      if (typeof marker === "function") disarm = marker;
      if (marker !== "failed" && native.claimDirectHints() === true) {
        slot.__GOAT_PEN_DIRECT_HINT_OWNER__ = native;
        // A failed readiness check leaves the marker armed for crash recovery.
        if (disarm) void waitForLoad(native, disarm).catch(() => undefined);
        return "claimed";
      }
    }
  } catch {
    // A failed native open leaves the file unclaimed.
  }
  disarm?.();
  slot.__GOAT_PEN_DIRECT_HINT_OWNER__ = null;
  slot.__GOAT_PEN_DIRECT_HINT_UNOWNED__ = native;
  return "memory";
}

/**
 * A forget in a JS runtime that does not own the hint file: the running Rust transport forgets its memory, then the file
 * is deleted without being loaded (it holds only what earlier runtimes stored, so a full delete is exact for any cutoff).
 * If a provider exists after all (`discardDirectHints` answers false), the forget goes through it. Rejects when the
 * file could not be deleted or this build cannot delete it, so the caller never reports addresses forgotten.
 */
async function forgetUnowned(
  memory: () => Promise<unknown>,
  viaProvider: (native: PenDirectHintNative) => Promise<void>,
): Promise<void> {
  await memory();
  const native = slot.__GOAT_PEN_DIRECT_HINT_UNOWNED__ ?? null;
  if (typeof native?.discardDirectHints !== "function") {
    throw new Error("The direct addresses could not be erased: this build cannot delete its direct address file.");
  }
  if (!(await native.discardDirectHints())) await viaProvider(native);
}

/**
 * Unpairing a machine (removing its environment) drops the direct addresses its node told this phone, so they stay
 * on the phone no longer than the pairing (contract "Direct addresses"). The Pen machine records map the environment
 * to its node ids; the records themselves are left to the pairing store.
 */
export async function forgetPenDirectAddrsForEnvironment(
  environmentId: string,
  storage: SecureItems = secureStore,
): Promise<void> {
  const items = nodeItems(storage, MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX, "Pen machine record");
  const nodeIds: string[] = [];
  for (const nodeId of await items.ids()) {
    const raw = await items.get(nodeId);
    if (raw !== null && (JSON.parse(raw) as PenMachine).environmentId === environmentId) nodeIds.push(nodeId);
  }
  if (nodeIds.length === 0) return;
  for (const nodeId of nodeIds) forgetPenSocketNodeState(nodeId);
  const store = rustPenDirectHints();
  if (store) return store.directHintsForget(nodeIds);
  await forgetUnowned(() => forgetInMemory(nodeIds), (native) => native.directHintsForget(nodeIds));
}

/**
 * Drops the direct addresses of these nodes learned up to storedBeforeMs, or later by a dial begun by then (the machines
 * an account signing out stored with its key): penMachines runs it inside its write queue, before the records change,
 * with a cutoff taken right before this call, so a forget that completes after the queue moved on leaves what a new
 * pairing's dials learned since. Every node is attempted; the first failure is reported after all settled.
 */
export async function forgetPenDirectAddrsForNodes(nodeIds: readonly string[], storedBeforeMs: number): Promise<void> {
  if (!Number.isFinite(storedBeforeMs) || storedBeforeMs < 0 || storedBeforeMs >= 2 ** 63) {
    throw new Error("invalid direct address cutoff");
  }
  if (nodeIds.length === 0) return;
  // Fence every node before the serial native queue can block on its first disk operation.
  const store = rustPenDirectHints();
  if (store) return store.directHintsForgetStoredBefore(nodeIds, storedBeforeMs);
  await forgetUnowned(() => forgetInMemory(nodeIds), (native) => native.directHintsForgetStoredBefore(nodeIds, storedBeforeMs));
}

/** Drops every node's direct addresses (clearing all of the phone's caches). */
export async function clearPenDirectAddrs(): Promise<void> {
  const store = rustPenDirectHints();
  if (store) return store.directHintsClear();
  await forgetUnowned(async () => activeRustPenAdapter()?.clearDirectAddrs(), (native) => native.directHintsClear());
}

/** The running Rust transport's memory of these nodes (a transport this runtime never started holds none). */
function forgetInMemory(nodeIds: readonly string[]): Promise<void> {
  return settleAll(nodeIds.map((nodeId) => Promise.resolve().then(() => activeRustPenAdapter()?.forgetDirectAddrs(nodeId))));
}

/** Waits for every one; rejects with the first failure only after all settled. */
async function settleAll(work: readonly Promise<unknown>[]): Promise<void> {
  for (const result of await Promise.allSettled(work)) {
    if (result.status === "rejected") throw result.reason;
  }
}
