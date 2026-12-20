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
// The header starts with a 64-bit hash of itself and lists, per chunk, a token and a 64-bit hash of the chunk's
// stored string, so a chunk that is missing, truncated, stale, from another writer or changed in any byte (valid
// JSON or not) makes the whole read report "invalid"; the caller then falls back to the legacy key or a full
// subscribe. Nothing here throws. The hash is a JS loop (about 12 ms per 650 KB without a JIT), which is why the
// caller keeps baselines that fit the legacy 512 KiB string in that format and uses this index only past it.
// Hermes-safe: JSON, Map, Set, Array, Math.imul, Math.random and Date.now only.
import {
  encodeRemoteMachineThreadId,
  makeLauncherOwnerIndex,
  utf8ByteLength,
  type LauncherOwnerIndex,
} from "@goat2/client";

export const SHELL_COLD_INDEX_VERSION = 2 as const;
export const SHELL_COLD_INDEX_CHUNK_CARDS = 128;
/**
 * UTF-8 bytes of header plus chunks per machine; past it the baseline is not kept (about 2,000
 * typical cards) and that machine starts with a full subscribe. Twenty paired machines at 4 MiB
 * each could have filled goat-hot-shell.db with 80 MiB.
 */
export const MAX_SHELL_COLD_INDEX_BYTES = 1024 * 1024;

const HEADER_KEY_PREFIX = "goat2:shell-index:";
const HASH_CHARS = 16;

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
  readonly hash: string;
  readonly n: number;
}

interface MemoEntry {
  readonly chunks: ReadonlyArray<MemoChunk>;
  /** The stored header value (hash prefix plus JSON). */
  readonly headerValue: string;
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
  return (
    Date.now().toString(36) +
    "." +
    tokenCounter.toString(36) +
    "." +
    Math.floor(Math.random() * 0x7fffffff).toString(36)
  );
}

/** Two 32-bit multiply-xorshift lanes, fed UTF-16 units; finished to 16 hex chars. */
interface HashState {
  h1: number;
  h2: number;
}

function hashStart(seed: number): HashState {
  return { h1: 0xdeadbeef ^ seed, h2: 0x41c6ce57 ^ seed };
}

function hashFeed(state: HashState, text: string): void {
  let h1 = state.h1;
  let h2 = state.h2;
  // Two UTF-16 units per step (half the multiplies; the loop is the cost of verifying a chunk).
  const pairs = text.length - 1;
  let i = 0;
  for (; i < pairs; i += 2) {
    const code = text.charCodeAt(i) | (text.charCodeAt(i + 1) << 16);
    h1 = Math.imul(h1 ^ code, 2654435761);
    h2 = Math.imul(h2 ^ code, 1597334677);
  }
  if (i < text.length) {
    const code = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ code, 2654435761);
    h2 = Math.imul(h2 ^ code, 1597334677);
  }
  state.h1 = h1;
  state.h2 = h2;
}

function hashFinish(state: HashState): string {
  let h1 = state.h1;
  let h2 = state.h2;
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return (h2 >>> 0).toString(16).padStart(8, "0") + (h1 >>> 0).toString(16).padStart(8, "0");
}

/** 64-bit content hash of a string, 16 hex chars. */
export function shellColdIndexContentHash(text: string): string {
  const state = hashStart(text.length);
  hashFeed(state, text);
  return hashFinish(state);
}

/** The JSON of a stored header value, or null when its hash prefix does not match. */
function headerJsonOf(value: string | null): string | null {
  if (value === null || value.length <= HASH_CHARS) return null;
  const json = value.slice(HASH_CHARS);
  return shellColdIndexContentHash(json) === value.slice(0, HASH_CHARS) ? json : null;
}

function isEncodedField(value: unknown): boolean {
  return value !== undefined && typeof value !== "function";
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
      const value: unknown = card[key];
      if (!isEncodedField(value) || seen.has(key)) continue;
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
      // Own properties only: an inherited value (Object.prototype under "__proto__") is not a field of this card.
      if (!isPlainObject(card) || !Object.prototype.hasOwnProperty.call(card, key)) continue;
      const value = card[key];
      if (!isEncodedField(value)) continue;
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
  // An unverified header still names the chunks to delete; skip the hash prefix when it is there.
  if (raw === null || raw.length <= HASH_CHARS) return 0;
  try {
    const parsed: unknown = JSON.parse(raw.slice(HASH_CHARS));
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
  if (previous !== undefined && previous.headerValue !== storedHeader) previous = undefined;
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
      chunks.push({ cards: slice, json, token, hash: shellColdIndexContentHash(json), n: slice.length });
      dirty.push(index);
    }
    chars += chunks[index]!.json.length;
  }
  const headerJson = JSON.stringify({
    v: SHELL_COLD_INDEX_VERSION,
    cursor: baseline.cursor,
    n: cards.length,
    chunks: chunks.map((chunk) => ({ t: chunk.token, n: chunk.n, h: chunk.hash })),
    ...(baseline.inbox !== undefined ? { inbox: [...baseline.inbox] } : {}),
  });
  const headerValue = shellColdIndexContentHash(headerJson) + headerJson;
  chars += headerValue.length;
  const cap = overCap(chars, () => [headerValue, ...chunks.map((chunk) => chunk.json)]);
  if (cap.over) return { status: "over-cap", bytes: cap.bytes };

  for (const index of dirty) {
    kv.setStringSync(shellColdIndexChunkKey(environmentId, index), chunks[index]!.json);
  }
  for (let i = chunks.length; i < previousCount; i++) {
    kv.deleteKeySync(shellColdIndexChunkKey(environmentId, i));
  }
  if (headerValue !== storedHeader) kv.setStringSync(headerKey, headerValue);
  memo.entries.set(environmentId, { chunks, headerValue });
  return { status: "written", chunksWritten: dirty.length, bytes: cap.bytes };
}

/** Reads and checks the whole index; "invalid" for any malformed, truncated, missing, stale or changed part. */
export function readShellColdIndex(
  kv: ShellColdIndexKv,
  environmentId: string,
  memo?: ShellColdIndexMemo,
): ShellColdIndexRead {
  const result = readShellColdIndexUnchecked(kv, environmentId, memo);
  // A chunk this memo calls unchanged may be the bad one (a failed write, another writer): the next save rewrites all.
  if (result.status === "invalid") memo?.entries.delete(environmentId);
  return result;
}

function readShellColdIndexUnchecked(
  kv: ShellColdIndexKv,
  environmentId: string,
  memo?: ShellColdIndexMemo,
): ShellColdIndexRead {
  const headerRaw = kv.getStringSync(shellColdIndexHeaderKey(environmentId));
  if (headerRaw === null) return { status: "absent" };
  const headerJson = headerJsonOf(headerRaw);
  if (headerJson === null) return { status: "invalid" };
  try {
    const header: unknown = JSON.parse(headerJson);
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
      if (
        !isPlainObject(entry) ||
        typeof entry.t !== "string" ||
        typeof entry.h !== "string" ||
        entry.n !== expected
      ) {
        return { status: "invalid" };
      }
      const raw = kv.getStringSync(shellColdIndexChunkKey(environmentId, index));
      if (raw === null || shellColdIndexContentHash(raw) !== entry.h) return { status: "invalid" };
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
      memoChunks.push({ cards: decoded, json: raw, token: entry.t, hash: entry.h, n: expected });
    }
    memo?.entries.set(environmentId, { chunks: memoChunks, headerValue: headerRaw });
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

import {
  RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE,
  RUST_PRIORITY_FLAG_NEEDS_YOU,
  RUST_PRIORITY_FLAG_PINNED,
  RUST_PRIORITY_FLAG_PROVIDER_WAIT,
  RUST_PRIORITY_FLAG_REMOTE_DELEGATED,
  RUST_PRIORITY_FLAG_RUNNING,
  RUST_PRIORITY_FLAG_UNREAD,
  RUST_PRIORITY_FLAG_WOKE,
  type ActiveRustShellStore,
  type RustCardQueryCursor,
  type RustShellCardRecord,
  type RustShellSaveOutcome,
} from "./rustShellStore";

const RUST_SHELL_BASELINE_MANIFEST_PREFIX = "goat2:shell-rust-baseline:";

export function rustShellBaselineManifestKey(environmentId: string): string {
  return RUST_SHELL_BASELINE_MANIFEST_PREFIX + environmentId;
}

/**
 * Namespaces cards by their owning `(environmentId, nodeId)` pair with an injective JSON-tuple
 * encoding so two environments observing the same remote node — or environments whose IDs contain
 * arbitrary punctuation — can never collide, overwrite each other's rows, or delete each other's
 * baselines on clear.
 */
export function rustShellScopedMachineId(environmentId: string, nodeId: string): string {
  return JSON.stringify([environmentId, nodeId]);
}

export type ShellColdPersistResult =
  | {
      readonly backend: "rust";
      readonly upserted: number;
      readonly deleted: number;
      readonly skipped: number;
      readonly outcome: RustShellSaveOutcome;
    }
  | { readonly backend: "js-cold-index"; readonly result: ShellColdIndexWrite };

export type ShellColdLoadResult =
  | { readonly backend: "rust"; readonly result: ShellColdIndexRead }
  | { readonly backend: "js-cold-index"; readonly result: ShellColdIndexRead };

function parseCardTimestampMs(raw: unknown): number {
  if (typeof raw === "number" && Number.isFinite(raw)) return Math.floor(raw);
  if (typeof raw === "string" && raw.length > 0) {
    const parsed = Date.parse(raw);
    if (!Number.isNaN(parsed)) return parsed;
  }
  return 0;
}

const RAW_CARD_ACTIVE_STATUSES: ReadonlySet<string> = new Set([
  "running",
  "queued",
  "starting",
  "preparing",
  "waiting",
  "retrying",
]);

export function mapRawCardToRustRecord(
  environmentId: string,
  raw: Record<string, unknown>,
  options?: {
    readonly launchers?: LauncherOwnerIndex;
    readonly hostNodeId?: string;
  },
): RustShellCardRecord | null {
  if (typeof raw.id !== "string" || raw.id.length === 0) return null;
  const isRemoteCard =
    isPlainObject(raw.machine) && typeof raw.machine.nodeId === "string" && raw.machine.nodeId.length > 0;
  const rawNode = isRemoteCard ? (raw.machine as { readonly nodeId: string }).nodeId : environmentId;
  const machineNode = rustShellScopedMachineId(environmentId, rawNode);
  const isSubagent = isPlainObject(raw.parent) && typeof raw.parent.threadId === "string";
  const parentThreadId = isSubagent
    ? (raw.parent as { readonly threadId: string }).threadId
    : typeof raw.parentThreadId === "string"
      ? raw.parentThreadId
      : null;
  const status = typeof raw.status === "string" ? raw.status : "idle";
  const archived = raw.archivedAt != null && raw.archivedAt !== "";
  // Mirror CardIndexes::is_running / shellProjection: `ThreadFence` is an object `{ at, reason }`
  // (or `true` in compact fixtures); any non-null/non-false fence stops running & attention counts.
  const fenced = raw.fenced !== undefined && raw.fenced !== null && raw.fenced !== false;
  const pinned = raw.pinnedAt != null && raw.pinnedAt !== "";
  const isCodingBot = raw.botWorkKind === "coding";
  const isSideChat = raw.sideChatOf != null && raw.sideChatOf !== "";

  const launchedBy = isPlainObject(raw.launchedBy) ? raw.launchedBy : null;
  const launchedByKind = launchedBy && typeof launchedBy.kind === "string" ? launchedBy.kind : undefined;
  const launchedByVia = launchedBy && typeof launchedBy.via === "string" ? launchedBy.via : undefined;
  const launchedByThreadId =
    launchedBy && typeof launchedBy.threadId === "string" && launchedBy.threadId.length > 0
      ? launchedBy.threadId
      : null;
  const launchedByEnvId =
    launchedBy && typeof launchedBy.environmentId === "string" && launchedBy.environmentId.trim().length > 0
      ? launchedBy.environmentId.trim()
      : null;
  const isRemoteDelegated =
    !isSubagent &&
    launchedByKind === "launch" &&
    launchedByVia === "delegate_task" &&
    (launchedByEnvId !== null || isRemoteCard);
  const foldsUnder =
    !isSubagent &&
    !pinned &&
    launchedByKind === "launch" &&
    launchedByThreadId !== null &&
    (launchedByVia !== "delegate_task" || launchedByEnvId !== null || isRemoteCard);

  let launcherKey: string | null = null;
  const organizedParent = raw.organizedParentThreadId;
  if (organizedParent !== undefined) {
    if (typeof organizedParent === "string" && organizedParent.length > 0 && !pinned && !isSubagent) {
      const targetThreadId =
        isRemoteCard && !organizedParent.startsWith("goat2-remote:")
          ? encodeRemoteMachineThreadId(rawNode, organizedParent)
          : organizedParent;
      launcherKey = `${environmentId}:${targetThreadId}`;
    }
  } else if (foldsUnder && launchedByThreadId !== null) {
    if (isRemoteCard) {
      if (launchedByThreadId.startsWith("goat2-remote:")) {
        launcherKey = `${environmentId}:${launchedByThreadId}`;
      } else {
        // Mirror `mapRemoteLaunchedBy` in `packages/client-runtime/src/goat2/shellMethod.ts`:
        // relayed remote cards always resolve their launcher under the relay `environmentId`,
        // encoding non-local owners with `encodeRemoteMachineThreadId(ownerNode, threadId)`.
        const owner = options?.launchers
          ? options.launchers.ownerOf(
              { threadId: launchedByThreadId, environmentId: launchedByEnvId },
              { machine: { nodeId: rawNode } },
            )
          : launchedByEnvId === null
            ? rawNode
            : launchedByEnvId === "local" ||
                launchedByEnvId === environmentId ||
                (options?.hostNodeId !== undefined && launchedByEnvId === options.hostNodeId)
              ? null
              : undefined;
        const ownerNode = owner === undefined ? launchedByEnvId || rawNode : owner;
        const mappedThreadId =
          ownerNode === null
            ? launchedByThreadId
            : encodeRemoteMachineThreadId(ownerNode, launchedByThreadId);
        launcherKey = `${environmentId}:${mappedThreadId}`;
      }
    } else {
      launcherKey = `${launchedByEnvId ?? environmentId}:${launchedByThreadId}`;
    }
  }
  const isRoot = launcherKey === null && !(isSubagent && !isCodingBot) && !isSideChat;

  const running =
    !fenced &&
    !archived &&
    (typeof raw.activeRunId === "string" || RAW_CARD_ACTIVE_STATUSES.has(status));
  const needsYou =
    !fenced &&
    !archived &&
    ((isPlainObject(raw.needsYou) && typeof raw.needsYou.kind === "string") ||
      raw.needsYou === true ||
      (typeof raw.openAsks === "number" && raw.openAsks > 0) ||
      (typeof raw.openResends === "number" && raw.openResends > 0));

  let priorityFlags = 0;
  if (!archived) {
    if (pinned) priorityFlags |= RUST_PRIORITY_FLAG_PINNED;
    if (raw.unread === true) priorityFlags |= RUST_PRIORITY_FLAG_UNREAD;
    if (raw.settledOverride === "active") priorityFlags |= RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE;
    if (isRemoteDelegated) priorityFlags |= RUST_PRIORITY_FLAG_REMOTE_DELEGATED;
    if (!fenced) {
      if (needsYou) priorityFlags |= RUST_PRIORITY_FLAG_NEEDS_YOU;
      if (running) priorityFlags |= RUST_PRIORITY_FLAG_RUNNING;
      if (raw.providerWait != null || raw.queueHeld === true) {
        priorityFlags |= RUST_PRIORITY_FLAG_PROVIDER_WAIT;
      }
      if (raw.wokeAt != null && raw.wokeAt !== "" && raw.settledOverride !== "settled") {
        priorityFlags |= RUST_PRIORITY_FLAG_WOKE;
      }
    }
  }

  const updatedAtMs = Math.max(
    parseCardTimestampMs(raw.updatedAtMs),
    parseCardTimestampMs(raw.updatedAt),
    parseCardTimestampMs(raw.activeRunStartedAt),
    parseCardTimestampMs(raw.latestRunCompletedAt),
    parseCardTimestampMs(raw.createdAt),
  );
  return {
    machineId: machineNode,
    threadId: raw.id,
    projectId: typeof raw.projectId === "string" ? raw.projectId : "",
    parentThreadId,
    launcherKey,
    isRoot,
    priorityFlags,
    title: typeof raw.title === "string" ? raw.title : "",
    status,
    running,
    needsYou,
    archived,
    updatedAtMs,
    cardSeq:
      typeof raw.cardSeq === "number" && Number.isFinite(raw.cardSeq)
        ? Math.max(0, Math.floor(raw.cardSeq))
        : 0,
    // Store the full lossless ThreadCard JSON so cold restarts reconstruct every field (`engine`, etc.).
    payload: JSON.stringify(raw),
  };
}

/**
 * Persists a lossless shell baseline (every card's full JSON payload + inbox + cursor manifest)
 * through Rust incremental delta upserts when `rustStore` is active (bypassing the ~12ms JS
 * content hash and columnar chunk re-encode), falling back cleanly to the JS cold index otherwise.
 */
export async function writeShellColdIndexOrRustDelta(
  kv: ShellColdIndexKv,
  environmentId: string,
  baseline: ShellColdIndexBaseline,
  memo: ShellColdIndexMemo,
  rustStore?: Pick<ActiveRustShellStore, "cardSync"> | null,
  options?: {
    readonly essential?: boolean;
    readonly nowMs?: number;
    readonly hostNodeId?: string;
  },
): Promise<ShellColdPersistResult> {
  if (rustStore != null) {
    const nowMs = options?.nowMs ?? Date.now();
    const rawObjects: Array<Record<string, unknown>> = [];
    const heldCards: Array<{
      readonly id: string;
      readonly machine?: { readonly nodeId: string } | null;
    }> = [];
    for (const raw of baseline.cards) {
      if (isPlainObject(raw) && typeof raw.id === "string" && raw.id.length > 0) {
        rawObjects.push(raw);
        const machine =
          isPlainObject(raw.machine) && typeof raw.machine.nodeId === "string" && raw.machine.nodeId.length > 0
            ? { nodeId: raw.machine.nodeId }
            : null;
        heldCards.push({ id: raw.id, machine });
      }
    }
    const launchers = makeLauncherOwnerIndex(heldCards, {
      environmentId,
      ...(options?.hostNodeId !== undefined ? { hostNodeId: options.hostNodeId } : {}),
    });
    const mapped: Array<RustShellCardRecord> = [];
    const machineSet = new Set<string>();
    for (const raw of rawObjects) {
      const record = mapRawCardToRustRecord(environmentId, raw, {
        launchers,
        ...(options?.hostNodeId !== undefined ? { hostNodeId: options.hostNodeId } : {}),
      });
      if (record === null) continue;
      mapped.push(record);
      machineSet.add(record.machineId);
    }
    const manifest = JSON.stringify({
      v: 1,
      gen: nextToken(),
      cursor: baseline.cursor,
      cardCount: mapped.length,
      machines: [...machineSet].sort(),
      ...(baseline.inbox !== undefined ? { inbox: [...baseline.inbox] } : {}),
    });
    const kvPuts = [
      {
        key: rustShellBaselineManifestKey(environmentId),
        value: manifest,
        version: 1,
        updatedAtMs: nowMs,
        expiresAtMs: null,
      },
    ];
    const delta = await rustStore.cardSync.syncMachineCards(environmentId, mapped, {
      kvPuts,
      essential: options?.essential ?? false,
      nowMs,
    });
    return { backend: "rust", ...delta };
  }
  return {
    backend: "js-cold-index",
    result: writeShellColdIndex(kv, environmentId, baseline, memo),
  };
}

/**
 * Loads and validates a lossless shell baseline from the Rust shell store (verifying manifest
 * schema, exact card count, every decoded card's validity, and post-paging manifest generation
 * consistency). Purely read-only so concurrent writers or transient read errors never lose a
 * valid manifest; callers resubscribe fresh on `absent`/`invalid`.
 */
export async function readShellColdIndexOrRustDelta(
  kv: ShellColdIndexKv,
  environmentId: string,
  memo?: ShellColdIndexMemo,
  rustStore?: Pick<ActiveRustShellStore, "native" | "query"> | null,
): Promise<ShellColdLoadResult> {
  if (rustStore == null) {
    return { backend: "js-cold-index", result: readShellColdIndex(kv, environmentId, memo) };
  }
  const manifestKey = rustShellBaselineManifestKey(environmentId);
  for (let attempt = 0; attempt < 2; attempt += 1) {
    let manifestEntry: { readonly value: string } | null;
    try {
      manifestEntry = await rustStore.native.getKv(manifestKey, null);
    } catch {
      // Transient native read failure (e.g. suspended/busy): never delete persisted data.
      return { backend: "rust", result: { status: "absent" } };
    }
    if (manifestEntry === null) {
      return { backend: "rust", result: { status: "absent" } };
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(manifestEntry.value);
    } catch {
      // Malformed JSON manifest: report invalid without racing a concurrent newer writer.
      return { backend: "rust", result: { status: "invalid" } };
    }
    if (!isPlainObject(parsed) || parsed.v !== 1) {
      return { backend: "rust", result: { status: "invalid" } };
    }
    const expectedCount = parsed.cardCount;
    const machines = parsed.machines;
    const inbox = parsed.inbox;
    if (
      typeof expectedCount !== "number" ||
      !Number.isInteger(expectedCount) ||
      expectedCount < 0 ||
      !Array.isArray(machines) ||
      !machines.every((m) => typeof m === "string" && m.length > 0) ||
      (inbox !== undefined && (!Array.isArray(inbox) || !inbox.every(isPlainObject)))
    ) {
      return { backend: "rust", result: { status: "invalid" } };
    }
    const cards: Array<Record<string, unknown>> = [];
    let invalidCardFound = false;
    try {
      for (const machineId of machines) {
        let cursor: RustCardQueryCursor | null = null;
        while (true) {
          const page = await rustStore.query.queryCards({ machineId }, cursor, 256);
          for (const row of page.cards) {
            if (typeof row.payload !== "string" || row.payload.length === 0) {
              invalidCardFound = true;
              break;
            }
            let decoded: unknown;
            try {
              decoded = JSON.parse(row.payload);
            } catch {
              invalidCardFound = true;
              break;
            }
            if (!isPlainObject(decoded) || !isValidCard(decoded)) {
              invalidCardFound = true;
              break;
            }
            cards.push(decoded);
          }
          if (invalidCardFound) break;
          cursor = page.nextCursor ?? null;
          if (!page.hasMore || cursor === null) break;
        }
        if (invalidCardFound) break;
      }
    } catch {
      // Transient native query error: do not delete a valid manifest; let caller resubscribe.
      return { backend: "rust", result: { status: "absent" } };
    }
    // Verify the manifest did not change or get invalidated while we paged cards across machines
    // (prevents mixing pages from two generations during a concurrent single- or multi-chunk write).
    let confirmEntry: { readonly value: string } | null;
    try {
      confirmEntry = await rustStore.native.getKv(manifestKey, null);
    } catch {
      return { backend: "rust", result: { status: "absent" } };
    }
    if (confirmEntry === null) {
      return { backend: "rust", result: { status: "absent" } };
    }
    if (confirmEntry.value !== manifestEntry.value) {
      // Concurrent update committed a new manifest; retry once without deleting the newer manifest.
      continue;
    }
    if (invalidCardFound || cards.length !== expectedCount) {
      return { backend: "rust", result: { status: "invalid" } };
    }
    return {
      backend: "rust",
      result: {
        status: "ok",
        baseline: {
          cursor: parsed.cursor,
          cards,
          ...(inbox !== undefined ? { inbox: inbox as Array<Record<string, unknown>> } : {}),
        },
      },
    };
  }
  return { backend: "rust", result: { status: "absent" } };
}

/** Deletes both the Rust shell baseline (cards + manifest) and any legacy JS cold index entries. */
export async function deleteShellColdIndexOrRustDelta(
  kv: ShellColdIndexKv,
  environmentId: string,
  memo?: ShellColdIndexMemo,
  rustStore?: Pick<ActiveRustShellStore, "cardSync"> | null,
): Promise<void> {
  deleteShellColdIndex(kv, environmentId, memo);
  if (rustStore != null) {
    await rustStore.cardSync.clearMachine(environmentId, {
      kvDeletes: [rustShellBaselineManifestKey(environmentId)],
      essential: true,
    });
  }
}

