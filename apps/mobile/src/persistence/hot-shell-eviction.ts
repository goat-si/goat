import { isBotThreadBaselineKey } from "../connection/thread-baseline-retention";

// Which goat-hot-shell.db keys are caches a trim may evict, and in which order.
const THREAD_BASELINE_PREFIX = "goat2:thread-baseline:";
const THREAD_CURSOR_PREFIX = "goat2:thread-cursor:";
export const THREAD_BASELINE_INDEX_KEY = "goat2:thread-baseline-index";
const SHELL_INDEX_PREFIX = "goat2:shell-index:";
const SHELL_BASELINE_PREFIX = "goat2:shell-baseline:";
const SHELL_CURSOR_PREFIX = "goat2:shell-cursor:";
// A sealed display copy is "display:v1" plus a JSON pair; its index, epochs and query fences are not.
const DISPLAY_ENTRY_PREFIX = "display:v1[";

/** The evictable rows with their stored size (octet_length reads record headers only). */
export const HOT_SHELL_EVICTION_CANDIDATES_SQL = `SELECT key, octet_length(key) + octet_length(value) AS bytes, updated_at AS updatedAt
   FROM hot_shell_kv
   WHERE substr(key, 1, 11) = 'display:v1[' OR key GLOB 'artifacts:v1:*:text:*'
      OR substr(key, 1, 22) = 'goat2:thread-baseline:'
      OR substr(key, 1, 18) = 'goat2:shell-index:'
      OR substr(key, 1, 21) = 'goat2:shell-baseline:'`;

export interface HotShellEvictionCandidate {
  readonly key: string;
  readonly bytes: number;
  readonly updatedAt: number;
}

interface EvictionUnit {
  readonly tier: number;
  readonly keys: Array<string>;
  bytes: number;
  updatedAt: number;
  readonly threadKey?: string;
}

/**
 * The keys to delete so at least `excessBytes` go, as whole units: a sealed display copy or an
 * artifact text alone, a thread baseline with its cursor, a machine's shell index with its chunks,
 * legacy baseline and cursor (a cursor never outlives its baseline). Cheapest to rebuild first:
 * display copies and artifact texts, then ordinary threads, then bot conversations, then shell
 * indexes; least recently written first within each.
 */
export function planHotShellEviction(
  candidates: ReadonlyArray<HotShellEvictionCandidate>,
  excessBytes: number,
): { readonly keys: Array<string>; readonly threadKeys: Array<string>; readonly bytes: number } {
  const units: Array<EvictionUnit> = [];
  const shellUnits = new Map<string, EvictionUnit>();
  const shellUnit = (environmentId: string) => {
    let unit = shellUnits.get(environmentId);
    if (unit === undefined) {
      unit = {
        tier: 3,
        keys: [SHELL_CURSOR_PREFIX + environmentId],
        bytes: 0,
        updatedAt: Number.NEGATIVE_INFINITY,
      };
      shellUnits.set(environmentId, unit);
      units.push(unit);
    }
    return unit;
  };
  const indexed = new Set<string>();
  for (const { key } of candidates) {
    if (key.startsWith(SHELL_INDEX_PREFIX)) indexed.add(key.slice(SHELL_INDEX_PREFIX.length));
  }
  for (const candidate of candidates) {
    const { key } = candidate;
    let unit: EvictionUnit | undefined;
    if (key.startsWith(DISPLAY_ENTRY_PREFIX) || /^artifacts:v1:.*:text:/.test(key)) {
      unit = { tier: 0, keys: [], bytes: 0, updatedAt: candidate.updatedAt };
      units.push(unit);
    } else if (key.startsWith(THREAD_BASELINE_PREFIX)) {
      const threadKey = key.slice(THREAD_BASELINE_PREFIX.length);
      unit = {
        tier: isBotThreadBaselineKey(threadKey) ? 2 : 1,
        keys: [THREAD_CURSOR_PREFIX + threadKey],
        bytes: 0,
        updatedAt: candidate.updatedAt,
        threadKey,
      };
      units.push(unit);
    } else if (key.startsWith(SHELL_INDEX_PREFIX)) {
      // `<prefix><env>` is the header and `<prefix><env>:<n>` its chunks.
      const rest = key.slice(SHELL_INDEX_PREFIX.length);
      const chunkOf = /^(.*):\d+$/.exec(rest)?.[1];
      unit = shellUnit(chunkOf !== undefined && indexed.has(chunkOf) ? chunkOf : rest);
    } else if (key.startsWith(SHELL_BASELINE_PREFIX)) {
      unit = shellUnit(key.slice(SHELL_BASELINE_PREFIX.length));
    }
    if (unit === undefined) continue;
    unit.keys.push(key);
    unit.bytes += candidate.bytes;
    unit.updatedAt = Math.max(unit.updatedAt, candidate.updatedAt);
  }
  units.sort((left, right) => left.tier - right.tier || left.updatedAt - right.updatedAt);
  const keys: Array<string> = [];
  const threadKeys: Array<string> = [];
  let bytes = 0;
  for (const unit of units) {
    if (bytes >= excessBytes) break;
    keys.push(...unit.keys);
    if (unit.threadKey !== undefined) threadKeys.push(unit.threadKey);
    bytes += unit.bytes;
  }
  return { keys, threadKeys, bytes };
}
