import { loadPenNative } from "../native/lazyNativeModules";
import { secureStore } from "../persistence/namespaced-secure-store";
import { MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX, type PenMachine } from "./penMachines";
import { nodeItems, type SecureItems } from "./penSecureItems";
import { activeRustPenAdapter } from "./penTransportBridge";
import { forgetPenSocketNodeState } from "./penSocket";
import { armPenHintInit, penTransportLaunch } from "./penTransportSwitch";

export interface PenDirectHintNative {
  claimDirectHints(): boolean;
  directHintsReady(timeoutMs: number): Promise<boolean>;
  directHintsForget(nodeIds: readonly string[]): Promise<void>;
  directHintsForgetStoredBefore(nodeIds: readonly string[], atMs: number): Promise<void>;
  directHintsClear(): Promise<void>;
  directHintsNetworkChanged(): Promise<void>;
}

// undefined until App evaluates, null for Go. Keep the claimed module through JS re-evaluation.
const slot = globalThis as typeof globalThis & { __GOAT_PEN_DIRECT_HINT_OWNER__?: PenDirectHintNative | null };

export function rustPenDirectHints(): PenDirectHintNative | null {
  return slot.__GOAT_PEN_DIRECT_HINT_OWNER__ ?? null;
}

async function waitForLoad(native: PenDirectHintNative, loaded: () => void): Promise<void> {
  // Yield the serial queue to pending forgets between short waits, even during a slow file load.
  while (rustPenDirectHints() === native) {
    if (await native.directHintsReady(250)) {
      loaded();
      return;
    }
  }
}

export function claimPenDirectHintOwner(
  lookup: () => PenDirectHintNative | null,
  foreground: boolean,
): "rust" | "go" {
  if (slot.__GOAT_PEN_DIRECT_HINT_OWNER__ !== undefined) return rustPenDirectHints() ? "rust" : "go";
  let disarm: (() => void) | undefined;
  try {
    const native = penTransportLaunch().rolledBack ? null : lookup();
    if (typeof native?.claimDirectHints === "function") {
      const marker = foreground ? armPenHintInit() : undefined;
      if (typeof marker === "function") disarm = marker;
      if (marker !== "failed" && native.claimDirectHints() === true) {
        slot.__GOAT_PEN_DIRECT_HINT_OWNER__ = native;
        // A failed readiness check leaves the marker armed for crash recovery.
        if (disarm) void waitForLoad(native, disarm).catch(() => undefined);
        return "rust";
      }
    }
  } catch {
    // Older builds and failed native opens leave the registry available to Go.
  }
  disarm?.();
  slot.__GOAT_PEN_DIRECT_HINT_OWNER__ = null;
  return "go";
}

/** The part of the Pen native module that holds the direct addresses each paired node told this phone. */
export interface PenDirectAddrsNative {
  forgetDirectAddrs(nodeId: string): Promise<void>;
  clearDirectAddrs(): Promise<void>;
  /** The fenced sign-out forget (goat-pen forgetDirectAddrsStoredBefore); absent in older test doubles. */
  forgetDirectAddrsStoredBefore?(nodeId: string, atMs: number): Promise<void>;
}

/**
 * Unpairing a machine (removing its environment) drops the direct addresses its node told this phone, so they stay
 * on the phone no longer than the pairing (contract "Direct addresses"). The Pen machine records map the environment
 * to its node ids; the records themselves are left to the pairing store.
 */
export async function forgetPenDirectAddrsForEnvironment(
  environmentId: string,
  storage: SecureItems = secureStore,
  loadNative: () => Promise<PenDirectAddrsNative> = loadPenNative,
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
  const native = loadNative();
  await settleAll(nodeIds.map((nodeId) => forgetGoNode(nodeId, native)));
}

/**
 * Drops the direct addresses of these nodes learned up to storedBeforeMs, or later by a dial begun by then (the machines
 * an account signing out stored with its key): penMachines runs it inside its write queue, before the records change,
 * with a cutoff taken right before this call, so a forget that completes after the queue moved on leaves what a new
 * pairing's dials learned since. A native build without the fenced forget rejects (nothing is forgotten).
 * Every node is attempted; the first failure is reported after all settled.
 */
export async function forgetPenDirectAddrsForNodes(
  nodeIds: readonly string[],
  storedBeforeMs: number,
  loadNative: () => Promise<PenDirectAddrsNative> = loadPenNative,
): Promise<void> {
  if (!Number.isFinite(storedBeforeMs) || storedBeforeMs < 0 || storedBeforeMs >= 2 ** 63) {
    throw new Error("invalid direct address cutoff");
  }
  if (nodeIds.length === 0) return;
  // Fence every node before the serial native queue can block on its first disk operation.
  const store = rustPenDirectHints();
  if (store) return store.directHintsForgetStoredBefore(nodeIds, storedBeforeMs);
  const native = loadNative();
  await settleAll(nodeIds.map((nodeId) => forgetGoNode(nodeId, native, storedBeforeMs)));
}

/** With Go ownership, fence the independent Rust manager first and still attempt Go if that fails. */
async function forgetGoNode(nodeId: string, native: Promise<PenDirectAddrsNative>, storedBeforeMs?: number): Promise<void> {
  await inOrder(
    () => activeRustPenAdapter()?.forgetDirectAddrs(nodeId),
    async () => {
      const pen = await native;
      if (storedBeforeMs === undefined) {
        await pen.forgetDirectAddrs(nodeId);
      } else if (typeof pen.forgetDirectAddrsStoredBefore === "function") {
        await pen.forgetDirectAddrsStoredBefore(nodeId, storedBeforeMs);
      } else {
        // Never an unfenced forget for the sign-out: run late, it could erase what a new pairing learned.
        throw new Error("this native build has no fenced direct-address forget");
      }
    },
  );
}

/** Drops every node's direct addresses (clearing all of the phone's caches); Rust's generations move first. */
export async function clearPenDirectAddrs(
  loadNative: () => Promise<PenDirectAddrsNative> = loadPenNative,
): Promise<void> {
  const store = rustPenDirectHints();
  if (store) return store.directHintsClear();
  const native = loadNative();
  await inOrder(
    () => activeRustPenAdapter()?.clearDirectAddrs(),
    async () => (await native).clearDirectAddrs(),
  );
}

/** Runs first, then second whatever first did; rejects with the first failure once both ran. */
async function inOrder(first: () => Promise<unknown> | undefined, second: () => Promise<unknown>): Promise<void> {
  const firstResult = await Promise.allSettled([Promise.resolve().then(first)]);
  const secondResult = await Promise.allSettled([Promise.resolve().then(second)]);
  for (const result of [...firstResult, ...secondResult]) {
    if (result.status === "rejected") throw result.reason;
  }
}

/** Waits for every one; rejects with the first failure only after all settled. */
async function settleAll(work: readonly Promise<unknown>[]): Promise<void> {
  for (const result of await Promise.allSettled(work)) {
    if (result.status === "rejected") throw result.reason;
  }
}
