// One SecureStore item per Pen node plus a small index of node ids. Expo SecureStore warns that values over 2048
// bytes may fail to store, so no value here may pass that; a longer one fails plainly instead of being written.
export interface SecureItems {
  getItem(key: string): Promise<string | null>;
  setItem(key: string, value: string): Promise<void>;
  removeItem(key: string): Promise<void>;
}

export const SECURE_STORE_VALUE_MAX_BYTES = 2048;
export const PEN_KEY_PREFIX = "goat.pen.key.";

/** Pen node ids: 26 characters of lowercase base32 (pen/internal/ident). */
export const validNodeId = (nodeId: string) => /^[a-z2-7]{25}[aeimquy4]$/.test(nodeId);

const encoder = new TextEncoder();

export function boundedValue(what: string, value: string): string {
  if (encoder.encode(value).length > SECURE_STORE_VALUE_MAX_BYTES) {
    throw new Error(`${what} exceeds SecureStore's ${SECURE_STORE_VALUE_MAX_BYTES}-byte value limit`);
  }
  return value;
}

const queues = new WeakMap<object, Map<string, Promise<unknown>>>();

/** Runs operation after every earlier operation queued under the same storage and name. */
export function serialized<T>(storage: object, name: string, operation: () => Promise<T>): Promise<T> {
  let byName = queues.get(storage);
  if (byName === undefined) { byName = new Map(); queues.set(storage, byName); }
  const run = (byName.get(name) ?? Promise.resolve()).catch(() => undefined).then(operation);
  byName.set(name, run);
  return run;
}

/**
 * Items under `${prefix}<nodeId>`, listed by the index item. Callers serialize writes. An item is written before its
 * id joins the index and removed after its id leaves it, so the index never names a missing item.
 */
export function nodeItems(storage: SecureItems, indexKey: string, prefix: string, what: string) {
  const itemKey = (nodeId: string) => {
    if (!validNodeId(nodeId)) throw new Error("invalid Pen node id");
    return prefix + nodeId;
  };
  const ids = async (): Promise<string[]> => {
    const raw = await storage.getItem(indexKey);
    if (raw === null) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed) || parsed.some((id) => typeof id !== "string" || !validNodeId(id))) throw new Error(`${what} index is damaged`);
    return parsed as string[];
  };
  /** Checks both values against the limit before anything is written; undefined index: the id is listed already. */
  const plan = async (nodeId: string, value: string) => {
    const key = itemKey(nodeId);
    boundedValue(what, value);
    const current = await ids();
    const index = current.includes(nodeId) ? undefined : boundedValue(`${what} index`, JSON.stringify([...current, nodeId]));
    return { key, index };
  };
  return {
    ids,
    get: (nodeId: string) => storage.getItem(itemKey(nodeId)),
    /** Fails, writing nothing, when the item or the index would pass the limit. */
    async check(nodeId: string, value: string) { await plan(nodeId, value); },
    async set(nodeId: string, value: string) {
      const { key, index } = await plan(nodeId, value);
      await storage.setItem(key, value);
      if (index !== undefined) await storage.setItem(indexKey, index);
    },
    async remove(nodeId: string) {
      const key = itemKey(nodeId);
      const current = await ids();
      if (current.includes(nodeId)) await storage.setItem(indexKey, JSON.stringify(current.filter((id) => id !== nodeId)));
      await storage.removeItem(key);
    },
  };
}

export const penPairingRecords = (storage: SecureItems) =>
  nodeItems(storage, "goat.pen.pairings", "goat.pen.pairing.", "Pen pairing record");
