/**
 * Sharded persisted `(machineId, threadId)` ownership index for `rustShellStore.ts`.
 *
 * Replaces the single monolithic `goat2:shell-env-keys:<env>` JSON entry (which exceeded Rust's
 * 1 MiB `MAX_KV_VALUE_BYTES` cap on large fleets) with bounded per-machine KV shards:
 * - Each shard is capped at `RUST_SHELL_ENV_KEYS_SHARD_MAX_BYTES` (64 KiB UTF-8) and
 *   `RUST_SHELL_ENV_KEYS_SHARD_MAX_ENTRIES` (512 threads), staying far below Rust's 1 MiB KV cap
 *   even for a single machine with 20,000+ long thread IDs.
 * - Shard keys live under `goat2:shell-env-keys:v2:<envToken>:<seq>` (all <= 512 UTF-8 bytes and
 *   under `RUST_SHELL_ENV_KEYS_PREFIX` so `clearAll` wipes them in one prefix delete).
 * - Copy-on-write transaction staging (`beginTx`) updates only affected shards per chunk, packs
 *   chunks within Rust's batch-op and 8 MiB payload caps, deletes emptied shards immediately,
 *   migrates legacy v1 single-key manifests cleanly, and leaves in-memory state untouched on
 *   deferred transactions.
 *
 * Hermes-safe: pure JS (`JSON`, `Map`, `Set`, `Math.imul`, `encodeURIComponent`), zero Node imports.
 */

import {
  RUST_SHELL_ENV_KEYS_PREFIX,
  RUST_SHELL_MAX_PAGE_LIMIT,
  type RustCardQueryCursor,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellKvEntry,
  type RustShellStoreNative,
} from "./rustShellStoreTypes";

export const RUST_SHELL_ENV_KEYS_SHARD_PREFIX = `${RUST_SHELL_ENV_KEYS_PREFIX}v2:`;
export const RUST_SHELL_ENV_KEYS_SHARD_MAX_BYTES = 64 * 1024;
export const RUST_SHELL_ENV_KEYS_SHARD_MAX_ENTRIES = 512;
export const RUST_SHELL_ENV_KEYS_MAX_TX_BYTES = 1024 * 1024;
export const RUST_SHELL_ENV_KEYS_MAX_TX_OPS = 512;
export const RUST_SHELL_MAX_KV_KEY_BYTES = 512;
const KV_LIST_PAGE_LIMIT = 1024;

export function compositeCardKey(machineId: string, threadId: string): string {
  return JSON.stringify([machineId, threadId]);
}

export function parseCompositeCardKey(key: string): RustShellCardKey | null {
  try {
    const parsed: unknown = JSON.parse(key);
    if (
      Array.isArray(parsed) &&
      parsed.length === 2 &&
      typeof parsed[0] === "string" &&
      typeof parsed[1] === "string"
    ) {
      return { machineId: parsed[0], threadId: parsed[1] };
    }
  } catch {
    // Malformed composite key ignored.
  }
  return null;
}

/** Exact UTF-8 byte length matching Rust `String::len()` (Hermes-safe, no TextEncoder). */
export function utf8ByteLengthExact(text: string): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code < 0x80) {
      bytes += 1;
    } else if (code < 0x800) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
      const next = text.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
  }
  return bytes;
}

function hash64Hex(text: string): string {
  let h1 = 0xdeadbeef ^ text.length;
  let h2 = 0x41c6ce57 ^ text.length;
  for (let i = 0; i < text.length; i++) {
    const ch = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return (h2 >>> 0).toString(16).padStart(8, "0") + (h1 >>> 0).toString(16).padStart(8, "0");
}

export function legacyEnvKeysManifestKey(environmentId: string): string | null {
  const key = `${RUST_SHELL_ENV_KEYS_PREFIX}${environmentId}`;
  return utf8ByteLengthExact(key) <= RUST_SHELL_MAX_KV_KEY_BYTES ? key : null;
}

/**
 * Injective, bounded-length shard prefix for `environmentId`.
 * `encodeURIComponent` never emits `:`, so distinct environment IDs (including `"env"` vs `"env:0"`
 * vs `"v2:env"`) never share a prefix, and shard payloads also verify `e === environmentId`.
 */
export function envKeysShardPrefix(environmentId: string): string {
  const encoded = encodeURIComponent(environmentId);
  const token =
    encoded.length <= 200 ? encoded : `${encoded.slice(0, 160)}~${hash64Hex(environmentId)}`;
  return `${RUST_SHELL_ENV_KEYS_SHARD_PREFIX}${token}:`;
}

function formatShardKey(shardPrefix: string, seq: number): string {
  return `${shardPrefix}${seq.toString(36).padStart(8, "0")}`;
}

function parseShardSeq(shardPrefix: string, key: string): number | null {
  if (!key.startsWith(shardPrefix)) return null;
  const suffix = key.slice(shardPrefix.length);
  if (suffix.length === 0 || !/^[0-9a-z]+$/.test(suffix)) return null;
  const parsed = Number.parseInt(suffix, 36);
  return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : null;
}

function shardHeaderBytes(environmentId: string, machineId: string): number {
  return utf8ByteLengthExact(JSON.stringify({ v: 2, e: environmentId, m: machineId, t: [] }));
}

function encodedThreadBytes(threadId: string): number {
  return utf8ByteLengthExact(JSON.stringify(threadId));
}

function encodeShardValue(
  environmentId: string,
  machineId: string,
  threads: ReadonlySet<string>,
): string {
  return JSON.stringify({
    v: 2,
    e: environmentId,
    m: machineId,
    t: [...threads],
  });
}

function decodeLegacyOwnedKeysManifest(raw: string): Array<RustShellCardKey> | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const obj = parsed as { readonly v?: unknown; readonly keys?: unknown };
    if (obj.v !== 1 || !Array.isArray(obj.keys)) return null;
    const out: Array<RustShellCardKey> = [];
    for (const item of obj.keys) {
      if (
        Array.isArray(item) &&
        item.length === 2 &&
        typeof item[0] === "string" &&
        typeof item[1] === "string"
      ) {
        out.push({ machineId: item[0], threadId: item[1] });
      }
    }
    return out;
  } catch {
    return null;
  }
}

interface DecodedShard {
  readonly machineId: string;
  readonly threads: Array<string>;
}

function decodeOwnedKeysShard(raw: string, expectedEnvId: string): DecodedShard | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const obj = parsed as {
      readonly v?: unknown;
      readonly e?: unknown;
      readonly m?: unknown;
      readonly t?: unknown;
    };
    if (obj.v !== 2 || obj.e !== expectedEnvId) return null;
    if (typeof obj.m !== "string" || obj.m.length === 0 || !Array.isArray(obj.t)) return null;
    const threads: Array<string> = [];
    for (const item of obj.t) {
      if (typeof item === "string" && item.length > 0) threads.push(item);
    }
    return { machineId: obj.m, threads };
  } catch {
    return null;
  }
}

interface OwnedKeysShard {
  readonly key: string;
  readonly machineId: string;
  readonly threads: Set<string>;
  bytes: number;
  readonly headerBytes: number;
}

interface StagedShard {
  readonly key: string;
  readonly machineId: string;
  readonly threads: Set<string>;
  bytes: number;
  readonly headerBytes: number;
  readonly isNew: boolean;
}

export interface OwnedKeysTxPlan {
  readonly kvPuts: ReadonlyArray<RustShellKvEntry>;
  readonly kvDeletes: ReadonlyArray<string>;
  readonly shardBytes: number;
  readonly kvOpCount: number;
  readonly commit: () => void;
}

export class EnvOwnedKeysIndex {
  readonly environmentId: string;
  readonly shardPrefix: string;
  readonly legacyKey: string | null;
  hasLegacyManifest = false;
  nextShardSeq = 0;

  readonly shards = new Map<string, OwnedKeysShard>();
  readonly shardsByMachine = new Map<string, Set<string>>();
  readonly keyToShard = new Map<string, string>();
  readonly extraKeyShards = new Map<string, Set<string>>();
  readonly unshardedKeys = new Set<string>();
  readonly strayShardKeys = new Set<string>();

  constructor(environmentId: string) {
    this.environmentId = environmentId;
    this.shardPrefix = envKeysShardPrefix(environmentId);
    this.legacyKey = legacyEnvKeysManifestKey(environmentId);
  }

  hasPendingMigrationOrCleanup(): boolean {
    return this.hasLegacyManifest || this.unshardedKeys.size > 0 || this.strayShardKeys.size > 0;
  }

  shardKeyFor(ck: string): string | null {
    return this.keyToShard.get(ck) ?? null;
  }

  registerLoadedShard(key: string, machineId: string, threads: ReadonlyArray<string>): void {
    const seq = parseShardSeq(this.shardPrefix, key);
    if (seq !== null && seq >= this.nextShardSeq) {
      this.nextShardSeq = seq + 1;
    }
    if (threads.length === 0) {
      this.strayShardKeys.add(key);
      return;
    }
    const threadSet = new Set<string>();
    const header = shardHeaderBytes(this.environmentId, machineId);
    let bytes = header;
    for (const threadId of threads) {
      if (threadSet.has(threadId)) continue;
      bytes += encodedThreadBytes(threadId) + (threadSet.size > 0 ? 1 : 0);
      threadSet.add(threadId);
      const ck = compositeCardKey(machineId, threadId);
      const existingShard = this.keyToShard.get(ck);
      if (existingShard === undefined) {
        this.keyToShard.set(ck, key);
      } else if (existingShard !== key) {
        let extra = this.extraKeyShards.get(ck);
        if (extra === undefined) {
          extra = new Set<string>();
          this.extraKeyShards.set(ck, extra);
        }
        extra.add(key);
      }
    }
    this.shards.set(key, { key, machineId, threads: threadSet, bytes, headerBytes: header });
    let machineSet = this.shardsByMachine.get(machineId);
    if (machineSet === undefined) {
      machineSet = new Set<string>();
      this.shardsByMachine.set(machineId, machineSet);
    }
    machineSet.add(key);
  }

  beginTx(): ShardTxStager {
    return new ShardTxStager(this);
  }

  clear(): void {
    this.hasLegacyManifest = false;
    this.shards.clear();
    this.shardsByMachine.clear();
    this.keyToShard.clear();
    this.extraKeyShards.clear();
    this.unshardedKeys.clear();
    this.strayShardKeys.clear();
  }
}

/**
 * Copy-on-write stager for one `syncShellDelta` transaction.
 * Mutates only local copies of affected shards and commits to `EnvOwnedKeysIndex` only after the
 * native transaction reports `{ status: "saved" }`.
 */
export class ShardTxStager {
  private readonly index: EnvOwnedKeysIndex;
  private readonly stagedShards = new Map<string, StagedShard>();
  private readonly stagedByMachine = new Map<string, Array<string>>();
  private readonly stagedAddedKeys = new Map<string, string>();
  private readonly stagedRemovedKeys = new Set<string>();
  private readonly stagedClearedUnsharded = new Set<string>();
  private readonly stagedDeletedStrays = new Set<string>();
  private stagedNextSeq: number;
  private dirtyBytes = 0;
  private kvOpCountValue = 0;

  constructor(index: EnvOwnedKeysIndex) {
    this.index = index;
    this.stagedNextSeq = index.nextShardSeq;
  }

  get shardBytes(): number {
    return this.dirtyBytes;
  }

  get kvOpCount(): number {
    return this.kvOpCountValue;
  }

  private isKeyPresentInShard(ck: string): boolean {
    if (this.stagedAddedKeys.has(ck)) return true;
    if (this.stagedRemovedKeys.has(ck)) return false;
    return this.index.keyToShard.has(ck);
  }

  private getOrStageExistingShard(shardKey: string): StagedShard | null {
    const existing = this.stagedShards.get(shardKey);
    if (existing !== undefined) return existing;
    const base = this.index.shards.get(shardKey);
    if (base === undefined) return null;
    const copy: StagedShard = {
      key: base.key,
      machineId: base.machineId,
      threads: new Set(base.threads),
      bytes: base.bytes,
      headerBytes: base.headerBytes,
      isNew: false,
    };
    this.stagedShards.set(shardKey, copy);
    this.trackMachineShard(base.machineId, shardKey);
    this.dirtyBytes += copy.bytes;
    this.kvOpCountValue += 1;
    return copy;
  }

  private trackMachineShard(machineId: string, shardKey: string): void {
    let list = this.stagedByMachine.get(machineId);
    if (list === undefined) {
      list = [];
      this.stagedByMachine.set(machineId, list);
    }
    if (!list.includes(shardKey)) list.push(shardKey);
  }

  private findOpenShardForAdd(
    machineId: string,
    itemBytes: number,
  ): { readonly shardKey: string; readonly alreadyStaged: boolean; readonly currentBytes: number; readonly addedBytes: number } | null {
    // 1. Prefer an already-staged dirty shard for this machine so sequential adds coalesce with 0 extra KV ops.
    const stagedList = this.stagedByMachine.get(machineId);
    if (stagedList !== undefined) {
      for (const key of stagedList) {
        const shard = this.stagedShards.get(key);
        if (shard === undefined) continue;
        const addedBytes = itemBytes + (shard.threads.size > 0 ? 1 : 0);
        if (
          shard.threads.size < RUST_SHELL_ENV_KEYS_SHARD_MAX_ENTRIES &&
          shard.bytes + addedBytes <= RUST_SHELL_ENV_KEYS_SHARD_MAX_BYTES
        ) {
          return { shardKey: key, alreadyStaged: true, currentBytes: shard.bytes, addedBytes };
        }
      }
    }
    // 2. Otherwise reuse an existing persisted shard for this machine that still has room.
    const persistedKeys = this.index.shardsByMachine.get(machineId);
    if (persistedKeys !== undefined) {
      for (const key of persistedKeys) {
        if (this.stagedShards.has(key)) continue;
        const shard = this.index.shards.get(key);
        if (shard === undefined) continue;
        const addedBytes = itemBytes + (shard.threads.size > 0 ? 1 : 0);
        if (
          shard.threads.size < RUST_SHELL_ENV_KEYS_SHARD_MAX_ENTRIES &&
          shard.bytes + addedBytes <= RUST_SHELL_ENV_KEYS_SHARD_MAX_BYTES
        ) {
          return { shardKey: key, alreadyStaged: false, currentBytes: shard.bytes, addedBytes };
        }
      }
    }
    return null;
  }

  /** Estimates incremental KV op and byte cost of adding `(machineId, threadId)` to this tx. */
  estimateAddCost(machineId: string, threadId: string): { readonly ops: number; readonly bytes: number } {
    const ck = compositeCardKey(machineId, threadId);
    if (this.isKeyPresentInShard(ck)) {
      return { ops: 0, bytes: 0 };
    }
    const itemBytes = encodedThreadBytes(threadId);
    const target = this.findOpenShardForAdd(machineId, itemBytes);
    if (target !== null) {
      if (target.alreadyStaged) {
        return { ops: 0, bytes: target.addedBytes };
      }
      return { ops: 1, bytes: target.currentBytes + target.addedBytes };
    }
    const header = shardHeaderBytes(this.index.environmentId, machineId);
    return { ops: 1, bytes: header + itemBytes };
  }

  /** Stages inserting `(machineId, threadId)` into a bounded shard (no-op if already sharded). */
  stageAdd(machineId: string, threadId: string): void {
    const ck = compositeCardKey(machineId, threadId);
    if (this.index.unshardedKeys.has(ck)) {
      this.stagedClearedUnsharded.add(ck);
    }
    if (this.isKeyPresentInShard(ck)) {
      return;
    }
    const itemBytes = encodedThreadBytes(threadId);
    const target = this.findOpenShardForAdd(machineId, itemBytes);
    let shard: StagedShard;
    if (target !== null) {
      shard = this.getOrStageExistingShard(target.shardKey)!;
    } else {
      const key = formatShardKey(this.index.shardPrefix, this.stagedNextSeq);
      this.stagedNextSeq += 1;
      const header = shardHeaderBytes(this.index.environmentId, machineId);
      shard = {
        key,
        machineId,
        threads: new Set<string>(),
        bytes: header,
        headerBytes: header,
        isNew: true,
      };
      this.stagedShards.set(key, shard);
      this.trackMachineShard(machineId, key);
      this.dirtyBytes += header;
      this.kvOpCountValue += 1;
    }
    const prevCount = shard.threads.size;
    const delta = itemBytes + (prevCount > 0 ? 1 : 0);
    if (prevCount === 0 && !shard.isNew) {
      // Reviving an existing shard that had been emptied earlier in the same tx.
      this.dirtyBytes += shard.headerBytes;
    }
    shard.threads.add(threadId);
    shard.bytes += delta;
    this.dirtyBytes += delta;
    this.stagedRemovedKeys.delete(ck);
    this.stagedAddedKeys.set(ck, shard.key);
  }

  private shardsHoldingKey(ck: string): Array<string> {
    const out: Array<string> = [];
    const added = this.stagedAddedKeys.get(ck);
    if (added !== undefined) out.push(added);
    if (!this.stagedRemovedKeys.has(ck)) {
      const primary = this.index.keyToShard.get(ck);
      if (primary !== undefined && !out.includes(primary)) out.push(primary);
      const extra = this.index.extraKeyShards.get(ck);
      if (extra !== undefined) {
        for (const k of extra) {
          if (!out.includes(k)) out.push(k);
        }
      }
    }
    return out;
  }

  /** Estimates incremental KV op and byte cost of removing `(machineId, threadId)` in this tx. */
  estimateRemoveCost(machineId: string, threadId: string): { readonly ops: number; readonly bytes: number } {
    const ck = compositeCardKey(machineId, threadId);
    const holding = this.shardsHoldingKey(ck);
    if (holding.length === 0) return { ops: 0, bytes: 0 };
    const itemBytes = encodedThreadBytes(threadId);
    let ops = 0;
    let bytes = 0;
    for (const shardKey of holding) {
      if (this.stagedShards.has(shardKey)) continue;
      const base = this.index.shards.get(shardKey);
      if (base === undefined || !base.threads.has(threadId)) continue;
      ops += 1;
      if (base.threads.size > 1) {
        bytes += base.bytes - (itemBytes + 1);
      }
    }
    return { ops, bytes };
  }

  /** Stages removing `(machineId, threadId)` from every shard holding it. */
  stageRemove(machineId: string, threadId: string): void {
    const ck = compositeCardKey(machineId, threadId);
    if (this.index.unshardedKeys.has(ck)) {
      this.stagedClearedUnsharded.add(ck);
    }
    const holding = this.shardsHoldingKey(ck);
    const itemBytes = encodedThreadBytes(threadId);
    for (const shardKey of holding) {
      const shard = this.getOrStageExistingShard(shardKey);
      if (shard === null || !shard.threads.has(threadId)) continue;
      const prevCount = shard.threads.size;
      const delta = itemBytes + (prevCount > 1 ? 1 : 0);
      shard.threads.delete(threadId);
      shard.bytes -= delta;
      this.dirtyBytes -= delta;
      if (shard.threads.size === 0) {
        // Emptied shard becomes a DeleteKv (0 payload bytes) or disappears if newly created in this tx.
        this.dirtyBytes -= shard.headerBytes;
        if (shard.isNew) {
          this.stagedShards.delete(shardKey);
          this.kvOpCountValue -= 1;
        }
      }
    }
    this.stagedAddedKeys.delete(ck);
    this.stagedRemovedKeys.add(ck);
  }

  stageDeleteStrayShard(key: string): void {
    if (this.stagedDeletedStrays.has(key) || !this.index.strayShardKeys.has(key)) return;
    this.stagedDeletedStrays.add(key);
    this.kvOpCountValue += 1;
  }

  buildPlan(
    updatedAtMs: number,
    options?: { readonly forceDeleteLegacyKey?: boolean },
  ): OwnedKeysTxPlan {
    const kvPuts: Array<RustShellKvEntry> = [];
    const kvDeletes: Array<string> = [];
    for (const shard of this.stagedShards.values()) {
      if (shard.threads.size > 0) {
        kvPuts.push({
          key: shard.key,
          value: encodeShardValue(this.index.environmentId, shard.machineId, shard.threads),
          version: 2,
          updatedAtMs,
          expiresAtMs: null,
        });
      } else if (!shard.isNew) {
        kvDeletes.push(shard.key);
      }
    }
    for (const stray of this.stagedDeletedStrays) {
      kvDeletes.push(stray);
    }
    const allUnshardedCleared = this.stagedClearedUnsharded.size >= this.index.unshardedKeys.size;
    const shouldDeleteLegacy =
      this.index.legacyKey !== null &&
      ((this.index.hasLegacyManifest && allUnshardedCleared) ||
        (options?.forceDeleteLegacyKey === true && allUnshardedCleared));
    if (shouldDeleteLegacy && this.index.legacyKey !== null) {
      kvDeletes.push(this.index.legacyKey);
    }

    const commit = () => {
      if (this.stagedNextSeq > this.index.nextShardSeq) {
        this.index.nextShardSeq = this.stagedNextSeq;
      }
      for (const shard of this.stagedShards.values()) {
        if (shard.threads.size > 0) {
          this.index.shards.set(shard.key, {
            key: shard.key,
            machineId: shard.machineId,
            threads: new Set(shard.threads),
            bytes: shard.bytes,
            headerBytes: shard.headerBytes,
          });
          let machineSet = this.index.shardsByMachine.get(shard.machineId);
          if (machineSet === undefined) {
            machineSet = new Set<string>();
            this.index.shardsByMachine.set(shard.machineId, machineSet);
          }
          machineSet.add(shard.key);
        } else {
          this.index.shards.delete(shard.key);
          const machineSet = this.index.shardsByMachine.get(shard.machineId);
          if (machineSet !== undefined) {
            machineSet.delete(shard.key);
            if (machineSet.size === 0) this.index.shardsByMachine.delete(shard.machineId);
          }
        }
      }
      for (const ck of this.stagedRemovedKeys) {
        this.index.keyToShard.delete(ck);
        this.index.extraKeyShards.delete(ck);
      }
      for (const [ck, shardKey] of this.stagedAddedKeys) {
        this.index.keyToShard.set(ck, shardKey);
        this.index.extraKeyShards.delete(ck);
      }
      for (const ck of this.stagedClearedUnsharded) {
        this.index.unshardedKeys.delete(ck);
      }
      for (const stray of this.stagedDeletedStrays) {
        this.index.strayShardKeys.delete(stray);
      }
      if (shouldDeleteLegacy) {
        this.index.hasLegacyManifest = false;
      }
    };

    return {
      kvPuts,
      kvDeletes,
      shardBytes: this.dirtyBytes,
      kvOpCount: kvPuts.length + kvDeletes.length,
      commit,
    };
  }
}

/**
 * Loads all persisted `(machineId, threadId)` ownership shards for `environmentId` on cold start,
 * with backward-compatible fallback to any legacy v1 single-key manifest and crash-recovery scan.
 */
export async function loadPersistedEnvOwnedKeys(
  native: RustShellStoreNative,
  environmentId: string,
): Promise<{
  readonly cards: Map<string, RustShellCardRecord | null>;
  readonly index: EnvOwnedKeysIndex;
}> {
  const index = new EnvOwnedKeysIndex(environmentId);
  const cards = new Map<string, RustShellCardRecord | null>();

  let loadedAnyShard = false;
  let afterKey: string | null = null;
  while (true) {
    const rows = await native.listKvPrefix(index.shardPrefix, afterKey, null, KV_LIST_PAGE_LIMIT);
    for (const row of rows) {
      const decoded = decodeOwnedKeysShard(row.value, environmentId);
      if (decoded === null) continue;
      loadedAnyShard = true;
      index.registerLoadedShard(row.key, decoded.machineId, decoded.threads);
      for (const threadId of decoded.threads) {
        cards.set(compositeCardKey(decoded.machineId, threadId), null);
      }
    }
    if (rows.length < KV_LIST_PAGE_LIMIT) break;
    const last = rows[rows.length - 1];
    if (last === undefined) break;
    afterKey = last.key;
  }

  let legacyEntry: RustShellKvEntry | null = null;
  if (index.legacyKey !== null) {
    legacyEntry = await native.getKv(index.legacyKey, null);
    if (legacyEntry !== null) {
      index.hasLegacyManifest = true;
      const parsed = decodeLegacyOwnedKeysManifest(legacyEntry.value);
      if (parsed !== null) {
        for (const key of parsed) {
          const ck = compositeCardKey(key.machineId, key.threadId);
          if (!cards.has(ck)) cards.set(ck, null);
          if (!index.keyToShard.has(ck)) index.unshardedKeys.add(ck);
        }
      }
    }
  }

  // If neither v2 shards nor a legacy manifest exist yet (e.g. crash before first manifest commit),
  // scan only the injective local tuple `JSON.stringify([environmentId, environmentId])` — never
  // raw `environmentId`, which could collide with another environment's encoded remote tuple.
  if (!loadedAnyShard && legacyEntry === null) {
    const localTupleId = JSON.stringify([environmentId, environmentId]);
    let cursor: RustCardQueryCursor | null = null;
    while (true) {
      const page = await native.queryShellCards(
        { machineId: localTupleId },
        cursor,
        RUST_SHELL_MAX_PAGE_LIMIT,
      );
      for (const card of page.cards) {
        const ck = compositeCardKey(card.machineId, card.threadId);
        cards.set(ck, card);
        index.unshardedKeys.add(ck);
      }
      cursor = page.nextCursor ?? null;
      if (!page.hasMore || cursor === null) break;
    }
  }

  return { cards, index };
}
