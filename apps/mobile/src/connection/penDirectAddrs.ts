import { loadPenNative } from "../native/lazyNativeModules";
import { secureStore } from "../persistence/namespaced-secure-store";
import { MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX, type PenMachine } from "./penMachines";
import { nodeItems, type SecureItems } from "./penSecureItems";
import { activeRustPenAdapter } from "./penTransportBridge";
import { forgetPenSocketNodeState } from "./penSocket";

/** The part of the Pen native module that holds the direct addresses each paired node told this phone. */
export interface PenDirectAddrsNative {
  forgetDirectAddrs(nodeId: string): Promise<void>;
  clearDirectAddrs(): Promise<void>;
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
  const native = loadNative();
  await Promise.all(nodeIds.map(async (nodeId) => {
    forgetPenSocketNodeState(nodeId);
    await forgetNode(nodeId, native);
  }));
}

/**
 * Drops the direct addresses of these nodes (the machines an account signing out stored with its key): penMachines
 * runs it inside its write queue, before the records change.
 */
export async function forgetPenDirectAddrsForNodes(
  nodeIds: readonly string[],
  loadNative: () => Promise<PenDirectAddrsNative> = loadPenNative,
): Promise<void> {
  if (nodeIds.length === 0) return;
  const native = loadNative();
  await Promise.all(nodeIds.map((nodeId) => forgetNode(nodeId, native)));
}

/**
 * Rust's admission generation moves before Go forgets: a Rust dial that takes Go's token after Go's forget has then
 * already lost its admission, so it can neither use nor report what Go held before (the Rust transport holds no hints).
 */
async function forgetNode(nodeId: string, native: Promise<PenDirectAddrsNative>): Promise<void> {
  await activeRustPenAdapter()?.forgetDirectAddrs(nodeId);
  await (await native).forgetDirectAddrs(nodeId);
}

/** Drops every node's direct addresses (clearing all of the phone's caches); Rust's generations move first. */
export async function clearPenDirectAddrs(
  loadNative: () => Promise<PenDirectAddrsNative> = loadPenNative,
): Promise<void> {
  const native = loadNative();
  await activeRustPenAdapter()?.clearDirectAddrs();
  await (await native).clearDirectAddrs();
}
