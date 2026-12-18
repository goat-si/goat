import { isGoatBotConversationThreadId } from "@goat2/contracts";

/**
 * Which persisted thread baselines the phone keeps. Bot conversations (the main bot, each member
 * bot and their chat sessions) are pinned against the count limit; ordinary threads are an LRU of
 * the most recently opened ones and give way first whenever the total passes the byte budget. Only
 * when ordinary threads alone cannot make room do the least recently used bot conversations go
 * too: a phone with dozens of bot chats must not grow goat-hot-shell.db without bound. The
 * baseline being saved or opened is never evicted.
 */

/** Ordinary (non-bot) thread baselines kept. */
export const MAX_PERSISTED_THREAD_BASELINES = 24;
/**
 * UTF-8 bytes of every kept baseline together, bots included. A 20-machine phone held 29
 * baselines in 3.1 MB, and goat-hot-shell.db is capped at 6 MiB as a whole.
 */
export const MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES = 3 * 1024 * 1024;

export interface ThreadBaselineIndexEntry {
  /** `<environmentId>:<threadId>`. */
  readonly key: string;
  readonly bytes: number;
  readonly bot: boolean;
}

export interface ThreadBaselineRetentionLimits {
  readonly maxOrdinary: number;
  readonly maxTotalBytes: number;
}

const DEFAULT_LIMITS: ThreadBaselineRetentionLimits = {
  maxOrdinary: MAX_PERSISTED_THREAD_BASELINES,
  maxTotalBytes: MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES,
};

const BOT_THREAD_PREFIXES = ["goat-bot-session:", "channel-bot:", "channel-member-bot:"];

export function isBotThreadBaseline(threadId: string): boolean {
  return isGoatBotConversationThreadId(threadId);
}

// Entries written before sizes were recorded are plain keys; the thread id follows the first ':'
// of the environment id, so a bot thread shows up as ':<prefix>' inside the key.
function legacyKeyIsBot(key: string): boolean {
  return BOT_THREAD_PREFIXES.some((prefix) => key.includes(`:${prefix}`));
}

/** Whether a `<environmentId>:<threadId>` baseline key belongs to a bot conversation. */
export function isBotThreadBaselineKey(threadKey: string): boolean {
  return legacyKeyIsBot(threadKey);
}

/** Oldest first. Unknown sizes count as `unknownBytes` until the thread is saved again. */
export function parseThreadBaselineIndex(
  raw: string | null,
  unknownBytes: number,
): Array<ThreadBaselineIndexEntry> {
  if (raw === null || raw.trim() === "") return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const entries: Array<ThreadBaselineIndexEntry> = [];
  const seen = new Set<string>();
  for (let index = parsed.length - 1; index >= 0; index -= 1) {
    const item: unknown = parsed[index];
    let entry: ThreadBaselineIndexEntry | null = null;
    if (typeof item === "string" && item.length > 0) {
      entry = { key: item, bytes: unknownBytes, bot: legacyKeyIsBot(item) };
    } else if (
      Array.isArray(item) &&
      typeof item[0] === "string" &&
      item[0].length > 0 &&
      typeof item[1] === "number" &&
      Number.isFinite(item[1]) &&
      item[1] >= 0
    ) {
      entry = { key: item[0], bytes: item[1], bot: item[2] === 1 };
    }
    if (entry === null || seen.has(entry.key)) continue;
    seen.add(entry.key);
    entries.push(entry);
  }
  return entries.reverse();
}

export function serializeThreadBaselineIndex(
  entries: ReadonlyArray<ThreadBaselineIndexEntry>,
): string {
  return JSON.stringify(entries.map((entry) => [entry.key, entry.bytes, entry.bot ? 1 : 0]));
}

/**
 * Moves `entry` to the most recent end and returns the keys that no longer fit: the oldest
 * ordinary threads past `maxOrdinary`, then, while the total is over budget, more of the oldest
 * ordinary threads and, once none is left, the oldest bot conversations. `entry` itself is never
 * evicted.
 */
export function touchThreadBaselineIndex(
  index: ReadonlyArray<ThreadBaselineIndexEntry>,
  entry: ThreadBaselineIndexEntry,
  limits: ThreadBaselineRetentionLimits = DEFAULT_LIMITS,
): { readonly index: Array<ThreadBaselineIndexEntry>; readonly evicted: Array<string> } {
  const next = index.filter((item) => item.key !== entry.key);
  next.push(entry);
  const evicted: Array<string> = [];
  const evictWhile = (
    bot: boolean,
    keepGoing: () => boolean,
    onEvict: (item: ThreadBaselineIndexEntry) => void,
  ) => {
    for (let position = 0; position < next.length && keepGoing(); ) {
      const item = next[position]!;
      if (item.bot !== bot || item.key === entry.key) {
        position += 1;
        continue;
      }
      next.splice(position, 1);
      evicted.push(item.key);
      onEvict(item);
    }
  };
  let ordinary = next.filter((item) => !item.bot).length;
  evictWhile(false, () => ordinary > limits.maxOrdinary, () => {
    ordinary -= 1;
  });
  let total = next.reduce((sum, item) => sum + item.bytes, 0);
  const shrink = (item: ThreadBaselineIndexEntry) => {
    total -= item.bytes;
  };
  evictWhile(false, () => total > limits.maxTotalBytes, shrink);
  evictWhile(true, () => total > limits.maxTotalBytes, shrink);
  return { index: next, evicted };
}

