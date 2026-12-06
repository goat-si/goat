import { secureStore } from "../persistence/namespaced-secure-store";
import { MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX, type PenMachine } from "./penMachines";
import { nodeItems, type SecureItems } from "./penSecureItems";
import { forgetPenSocketNodeState } from "./penSocket";

/** The part of the Pen native module that holds the direct addresses each paired node told this phone. */
export interface PenDirectAddrsNative {
  forgetDirectAddrs(nodeId: string): Promise<void>;
  clearDirectAddrs(): Promise<void>;
}

const loadPenNative = (): Promise<PenDirectAddrsNative> => import("@goat/mobile-pen-native");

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
  const native = await loadNative();
  for (const nodeId of nodeIds) {
    forgetPenSocketNodeState(nodeId);
    await native.forgetDirectAddrs(nodeId);
  }
}

/** Drops every node's direct addresses (clearing all of the phone's caches). */
export async function clearPenDirectAddrs(
  loadNative: () => Promise<PenDirectAddrsNative> = loadPenNative,
): Promise<void> {
  await (await loadNative()).clearDirectAddrs();
}
