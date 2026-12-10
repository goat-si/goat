// Compact cold-start index for the phone's shell baseline (Part 9 Phase 0, PERF-P0-08 follow-up).
//
// The legacy baseline is one JSON string under goat2:shell-baseline:<env>, dropped past 512 KiB, so an account with
// hundreds of threads started every launch with a full cursorless replay. This index stores the same cards
// losslessly in a small header plus chunks of SHELL_COLD_INDEX_CHUNK_CARDS cards each. A chunk is columnar: one column
// per card field, and a column whose values repeat (engine config, cwd, status, epoch, ...) is stored as a dictionary
// plus indexes. Keys are written once per chunk instead of once per card, and decoding is one native JSON.parse plus
// one assignment per field, so it stays cheap on Hermes. A chunk whose card objects are unchanged since the last write
// keeps its encoded string and is not written again.
//
// Each chunk carries a token that the header lists; a missing, truncated, stale or malformed chunk makes the whole
// read report "invalid" and the caller falls back to the legacy key or a full subscribe. Nothing here throws.
// Hermes-safe: JSON, Map, Set, Array and Date.now only.
import { utf8ByteLength } from "@goat2/client";

export const SHELL_COLD_INDEX_VERSION = 2 as const;
export const SHELL_COLD_INDEX_CHUNK_CARDS = 128;
/** UTF-8 bytes of header plus chunks; past it the baseline is not kept (about 8,000 typical cards). */
export const MAX_SHELL_COLD_INDEX_BYTES = 4 * 1024 * 1024;

const HEADER_KEY_PREFIX = "goat2:shell-index:";

export interface ShellColdIndexKv {
  readonly getStringSync: (key: string) => string | null;
  readonly setStringSync: (key: string, value: string) => void;
  readonly deleteKeySync: (key: string) => void;
}

export interface ShellColdIndexBaseline {
  readonly cursor: unknown;
  readonly cards: ReadonlyArray<unknown>;
  readonly inbox?: ReadonlyArray<unknown>;
}

export interface DecodedShellColdIndex {
  readonly cursor: unknown;
  readonly cards: Array<Record<string, unknown>>;
  readonly inbox?: Array<Record<string, unknown>>;
}

export type ShellColdIndexRead =
  | { readonly status: "absent" }
  | { readonly status: "invalid" }
  | { readonly status: "ok"; readonly baseline: DecodedShellColdIndex };

export type ShellColdIndexWrite =
  | { readonly status: "written"; readonly chunksWritten: number; readonly bytes: number }
  | { readonly status: "over-cap"; readonly bytes: number };

interface MemoChunk {
  readonly cards: ReadonlyArray<unknown>;
  readonly json: string;
  readonly token: string;
  readonly n: number;
}

interface MemoEntry {
  readonly chunks: ReadonlyArray<MemoChunk>;
  readonly headerJson: string;
}

/** What one persistence instance last wrote or read per environment, so unchanged chunks are not encoded again. */
export interface ShellColdIndexMemo {
  readonly entries: Map<string, MemoEntry>;
}

export function createShellColdIndexMemo(): ShellColdIndexMemo {
  return { entries: new Map() };
}

export function shellColdIndexHeaderKey(environmentId: string): string {
  return HEADER_KEY_PREFIX + environmentId;
}

export function shellColdIndexChunkKey(environmentId: string, index: number): string {
  return HEADER_KEY_PREFIX + environmentId + ":" + index;
}

let tokenCounter = 0;
function nextToken(): string {
  tokenCounter = (tokenCounter + 1) % 0x7fffffff;
  return Date.now().toString(36) + "." + tokenCounter.toString(36);
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isIndex(value: unknown, below: number): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value < below;
}

function setOwn(target: Record<string, unknown>, key: string, value: unknown): void {
  if (key === "__proto__") {
    Object.defineProperty(target, key, { value, enumerable: true, writable: true, configurable: true });
  } else {
    target[key] = value;
  }
}

interface EncodedColumn {
  k: string;
  p?: Array<number>;
  d?: Array<unknown>;
  x?: Array<number>;
  v?: Array<unknown>;
}

function dictionaryKey(value: unknown): string {
  if (value === null) return "n";
  switch (typeof value) {
    case "string":
      return "s" + value;
    case "number":
      return "d" + String(value);
    case "boolean":
      return value ? "t" : "f";
    case "object":
      return "o" + JSON.stringify(value);
    default:
      return "u" + String(value);
  }
}

/** Columns of one chunk; undefined fields are left out, as JSON.stringify leaves them out. */
export function encodeShellColdIndexColumns(cards: ReadonlyArray<unknown>): Array<EncodedColumn> {
  const n = cards.length;
  const keys: Array<string> = [];
  const seen = new Set<string>();
  for (const card of cards) {
    if (!isPlainObject(card)) continue;
    for (const key of Object.keys(card)) {
      if (card[key] === undefined || typeof card[key] === "function" || seen.has(key)) continue;
      seen.add(key);
      keys.push(key);
    }
  }
  const columns: Array<EncodedColumn> = [];
  for (const key of keys) {
    const present: Array<number> = [];
    const values: Array<unknown> = [];
    for (let i = 0; i < n; i++) {
      const card = cards[i];
      if (!isPlainObject(card)) continue;
      const value = card[key];
      if (value === undefined || typeof value === "function") continue;
      present.push(i);
      values.push(value);
    }
    const dictionary: Array<unknown> = [];
    const byKey = new Map<string, number>();
    const byIdentity = new Map<object, number>();
    const indexes: Array<number> = new Array(values.length);
    for (let j = 0; j < values.length; j++) {
      const value = values[j];
      let slot = typeof value === "object" && value !== null ? byIdentity.get(value) : undefined;
      if (slot === undefined) {
        const dKey = dictionaryKey(value);
        slot = byKey.get(dKey);
        if (slot === undefined) {
          slot = dictionary.length;
          dictionary.push(value);
          byKey.set(dKey, slot);
        }
        if (typeof value === "object" && value !== null) byIdentity.set(value, slot);
      }
      indexes[j] = slot;
    }
    const column: EncodedColumn = { k: key };
    if (present.length !== n) column.p = present;
    if (dictionary.length * 2 <= values.length) {
      column.d = dictionary;
      column.x = indexes;
    } else {
      column.v = values;
    }
    columns.push(column);
  }
  return columns;
}

/**
 * Cards of one chunk, or null when the columns are malformed. Dictionary objects are shared between the cards that
 * hold the same value (cards are read-only everywhere; the shell compares them by value).
 */
export function decodeShellColdIndexColumns(
  columns: unknown,
  n: number,
): Array<Record<string, unknown>> | null {
  if (!Array.isArray(columns) || !Number.isInteger(n) || n < 0) return null;
  const cards: Array<Record<string, unknown>> = new Array(n);
  for (let i = 0; i < n; i++) cards[i] = {};
  const keys = new Set<string>();
  for (const column of columns) {
    if (!isPlainObject(column) || typeof column.k !== "string" || keys.has(column.k)) return null;
    const key = column.k;
    keys.add(key);
    const present = column.p;
    let count = n;
    if (present !== undefined) {
      if (!Array.isArray(present)) return null;
      let last = -1;
      for (const index of present) {
        if (!isIndex(index, n) || index <= last) return null;
        last = index;
      }
      count = present.length;
    }
    const dictionary = column.d;
    const indexes = column.x;
    const values = column.v;
    if (dictionary !== undefined || indexes !== undefined) {
      if (values !== undefined || !Array.isArray(dictionary) || !Array.isArray(indexes)) return null;
      if (indexes.length !== count) return null;
      const size = dictionary.length;
      for (let j = 0; j < count; j++) {
        const slot = indexes[j];
        if (!isIndex(slot, size)) return null;
        setOwn(cards[present === undefined ? j : (present[j] as number)]!, key, dictionary[slot]);
      }
    } else {
      if (!Array.isArray(values) || values.length !== count) return null;
      for (let j = 0; j < count; j++) {
        setOwn(cards[present === undefined ? j : (present[j] as number)]!, key, values[j]);
      }
    }
  }
  return cards;
}

function isValidCard(card: Record<string, unknown>): boolean {
  return (
    typeof card.id === "string" &&
    typeof card.cardSeq === "number" &&
    Number.isFinite(card.cardSeq) &&
    isPlainObject(card.engine)
  );
}

function sameCards(left: ReadonlyArray<unknown>, right: ReadonlyArray<unknown>): boolean {
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i++) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

function headerChunkCount(raw: string | null): number {
  if (raw === null) return 0;
  try {
    const parsed: unknown = JSON.parse(raw);
    return isPlainObject(parsed) && Array.isArray(parsed.chunks) ? parsed.chunks.length : 0;
  } catch {
    return 0;
  }
}

function overCap(chars: number, texts: () => ReadonlyArray<string>): { over: boolean; bytes: number } {
  // Every UTF-16 unit is 1-3 UTF-8 bytes (a surrogate pair is 4 for 2 units), so only the middle range needs a scan.
  if (chars * 3 <= MAX_SHELL_COLD_INDEX_BYTES) return { over: false, bytes: chars };
  if (chars > MAX_SHELL_COLD_INDEX_BYTES) return { over: true, bytes: chars };
  let bytes = 0;
  for (const text of texts()) {
    bytes += utf8ByteLength(text, MAX_SHELL_COLD_INDEX_BYTES - bytes);
    if (bytes > MAX_SHELL_COLD_INDEX_BYTES) return { over: true, bytes };
  }
  return { over: false, bytes };
}

/** Deletes the header and every chunk the header (or the memo) names. */
export function deleteShellColdIndex(
  kv: ShellColdIndexKv,
  environmentId: string,
  memo?: ShellColdIndexMemo,
): void {
  const headerKey = shellColdIndexHeaderKey(environmentId);
  const count = Math.max(
    headerChunkCount(kv.getStringSync(headerKey)),
    memo?.entries.get(environmentId)?.chunks.length ?? 0,
  );
  for (let i = 0; i < count; i++) kv.deleteKeySync(shellColdIndexChunkKey(environmentId, i));
  kv.deleteKeySync(headerKey);
  memo?.entries.delete(environmentId);
}

/**
 * Writes the baseline as header plus chunks, header last. Unchanged chunks (same card objects at the same positions
 * as the last write or read of this memo) are neither encoded nor written again. Past MAX_SHELL_COLD_INDEX_BYTES
 * nothing is written and "over-cap" is returned; the caller removes the old index.
 */
export function writeShellColdIndex(
  kv: ShellColdIndexKv,
  environmentId: string,
  baseline: ShellColdIndexBaseline,
  memo: ShellColdIndexMemo,
): ShellColdIndexWrite {
  const headerKey = shellColdIndexHeaderKey(environmentId);
  const storedHeader = kv.getStringSync(headerKey);
  let previous = memo.entries.get(environmentId);
  // Someone else changed or cleared the stored index (store reset, another writer): trust nothing remembered.
  if (previous !== undefined && previous.headerJson !== storedHeader) previous = undefined;
  const previousCount = previous?.chunks.length ?? headerChunkCount(storedHeader);

  const cards = baseline.cards;
  const chunks: Array<MemoChunk> = [];
  const dirty: Array<number> = [];
  let chars = 0;
  for (let start = 0, index = 0; start < cards.length; start += SHELL_COLD_INDEX_CHUNK_CARDS, index++) {
    const slice = cards.slice(start, start + SHELL_COLD_INDEX_CHUNK_CARDS);
    const old = previous?.chunks[index];
    if (old !== undefined && sameCards(old.cards, slice)) {
      chunks.push(old);
    } else {
      const token = nextToken();
      const json = JSON.stringify({
        v: SHELL_COLD_INDEX_VERSION,
        i: index,
        t: token,
        n: slice.length,
        c: encodeShellColdIndexColumns(slice),
      });
      chunks.push({ cards: slice, json, token, n: slice.length });
      dirty.push(index);
    }
    chars += chunks[index]!.json.length;
  }
  const headerJson = JSON.stringify({
    v: SHELL_COLD_INDEX_VERSION,
    cursor: baseline.cursor,
    n: cards.length,
    chunks: chunks.map((chunk) => ({ t: chunk.token, n: chunk.n })),
    ...(baseline.inbox !== undefined ? { inbox: [...baseline.inbox] } : {}),
  });
  chars += headerJson.length;
  const cap = overCap(chars, () => [headerJson, ...chunks.map((chunk) => chunk.json)]);
  if (cap.over) return { status: "over-cap", bytes: cap.bytes };

  for (const index of dirty) {
    kv.setStringSync(shellColdIndexChunkKey(environmentId, index), chunks[index]!.json);
  }
  for (let i = chunks.length; i < previousCount; i++) {
    kv.deleteKeySync(shellColdIndexChunkKey(environmentId, i));
  }
  if (headerJson !== storedHeader) kv.setStringSync(headerKey, headerJson);
  memo.entries.set(environmentId, { chunks, headerJson });
  return { status: "written", chunksWritten: dirty.length, bytes: cap.bytes };
}

/** Reads and checks the whole index; "invalid" for any malformed, truncated, missing or stale part. */
export function readShellColdIndex(
  kv: ShellColdIndexKv,
  environmentId: string,
  memo?: ShellColdIndexMemo,
): ShellColdIndexRead {
  const headerRaw = kv.getStringSync(shellColdIndexHeaderKey(environmentId));
  if (headerRaw === null) return { status: "absent" };
  try {
    const header: unknown = JSON.parse(headerRaw);
    if (!isPlainObject(header) || header.v !== SHELL_COLD_INDEX_VERSION) return { status: "invalid" };
    const total = header.n;
    const entries = header.chunks;
    if (!Number.isInteger(total) || (total as number) < 0 || !Array.isArray(entries)) return { status: "invalid" };
    if (entries.length !== Math.ceil((total as number) / SHELL_COLD_INDEX_CHUNK_CARDS)) return { status: "invalid" };
    const inbox = header.inbox;
    if (inbox !== undefined && (!Array.isArray(inbox) || !inbox.every(isPlainObject))) return { status: "invalid" };

    const cards: Array<Record<string, unknown>> = [];
    const memoChunks: Array<MemoChunk> = [];
    for (let index = 0; index < entries.length; index++) {
      const entry: unknown = entries[index];
      const expected = Math.min(SHELL_COLD_INDEX_CHUNK_CARDS, (total as number) - index * SHELL_COLD_INDEX_CHUNK_CARDS);
      if (!isPlainObject(entry) || typeof entry.t !== "string" || entry.n !== expected) return { status: "invalid" };
      const raw = kv.getStringSync(shellColdIndexChunkKey(environmentId, index));
      if (raw === null) return { status: "invalid" };
      const chunk: unknown = JSON.parse(raw);
      if (
        !isPlainObject(chunk) ||
        chunk.v !== SHELL_COLD_INDEX_VERSION ||
        chunk.i !== index ||
        chunk.t !== entry.t ||
        chunk.n !== expected
      ) {
        return { status: "invalid" };
      }
      const decoded = decodeShellColdIndexColumns(chunk.c, expected);
      if (decoded === null) return { status: "invalid" };
      for (const card of decoded) {
        if (!isValidCard(card)) return { status: "invalid" };
        cards.push(card);
      }
      memoChunks.push({ cards: decoded, json: raw, token: entry.t, n: expected });
    }
    memo?.entries.set(environmentId, { chunks: memoChunks, headerJson: headerRaw });
    return {
      status: "ok",
      baseline: {
        cursor: header.cursor,
        cards,
        ...(inbox !== undefined ? { inbox: inbox as Array<Record<string, unknown>> } : {}),
      },
    };
  } catch {
    return { status: "invalid" };
  }
}

