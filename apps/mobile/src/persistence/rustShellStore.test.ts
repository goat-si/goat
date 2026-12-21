import { describe, expect, it } from "vite-plus/test";

import {
  RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE,
  RUST_PRIORITY_FLAG_NEEDS_YOU,
  RUST_PRIORITY_FLAG_PINNED,
  RUST_PRIORITY_FLAG_PROVIDER_WAIT,
  RUST_PRIORITY_FLAG_REMOTE_DELEGATED,
  RUST_PRIORITY_FLAG_RUNNING,
  RUST_PRIORITY_FLAG_UNREAD,
  RUST_PRIORITY_FLAG_WOKE,
  RUST_PRIORITY_RESCUE_MASK,
  RustShellDeferredError,
  createActiveRustShellStore,
  createRustShellCardSync,
  createRustShellKvAdapter,
  createRustShellQueryAdapter,
  getActiveRustShellStore,
  isRustShellStoreNative,
  queryCardsInMemoryFallback,
  setActiveRustShellStore,
  summarizeCardsInMemoryFallback,
  type RustCardQueryCursor,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellKvEntry,
  type RustShellSaveOutcome,
  type RustShellStoreNative,
} from "./rustShellStore";
import {
  createShellColdIndexMemo,
  deleteShellColdIndexOrRustDelta,
  readShellColdIndexOrRustDelta,
  rustShellBaselineManifestKey,
  rustShellScopedMachineId,
  writeShellColdIndexOrRustDelta,
  type ShellColdIndexKv,
} from "./shell-cold-index";

const RUST_MAX_KV_KEY_BYTES = 512;
const RUST_MAX_KV_VALUE_BYTES = 1024 * 1024;
const RUST_MAX_OPS_PER_BATCH = 1024;
const RUST_MAX_PAYLOAD_BYTES_PER_WRITE = 8 * 1024 * 1024;

function utf8Len(text: string): number {
  return Buffer.byteLength(text, "utf8");
}

function createFakeNativeRustShellStore(options?: { readonly enforceRustLimits?: boolean }): {
  readonly native: RustShellStoreNative;
  readonly kv: Map<string, RustShellKvEntry>;
  readonly cards: Map<string, RustShellCardRecord>;
  readonly stats: {
    upsertCalls: number;
    upsertedCards: number;
    deletedCards: number;
    syncDeltaCalls: number;
    kvPutCalls: number;
    kvDeleteCalls: number;
    maxKvValueBytes: number;
    maxKvKeyBytes: number;
    maxTxBytes: number;
    maxTxOps: number;
    queryCalls: number;
    summaryCalls: number;
    trimCalls: number;
  };
  setDeferral: (reason: string | null) => void;
  setDeferAfterCalls: (calls: number | null, reason?: string) => void;
  setRejectNext: (err: Error | null) => void;
  setRejectNextRead: (err: Error | null) => void;
  setDelayListKvOnce: (gate: Promise<void> | null) => void;
  setDelayNextSyncDelta: (gate: Promise<void> | null) => void;
} {
  const kv = new Map<string, RustShellKvEntry>();
  const cards = new Map<string, RustShellCardRecord>();
  let deferral: string | null = null;
  let deferAfter: { remaining: number; reason: string } | null = null;
  let rejectNext: Error | null = null;
  let rejectNextRead: Error | null = null;
  let delayListKvOnce: Promise<void> | null = null;
  let delayNextSyncDelta: Promise<void> | null = null;

  const enforceRustLimits = options?.enforceRustLimits ?? false;
  const stats = {
    upsertCalls: 0,
    upsertedCards: 0,
    deletedCards: 0,
    syncDeltaCalls: 0,
    kvPutCalls: 0,
    kvDeleteCalls: 0,
    maxKvValueBytes: 0,
    maxKvKeyBytes: 0,
    maxTxBytes: 0,
    maxTxOps: 0,
    queryCalls: 0,
    summaryCalls: 0,
    trimCalls: 0,
  };

  const validateKvPut = (key: string, value: string): number => {
    const keyBytes = utf8Len(key);
    const valueBytes = utf8Len(value);
    if (keyBytes > stats.maxKvKeyBytes) stats.maxKvKeyBytes = keyBytes;
    if (valueBytes > stats.maxKvValueBytes) stats.maxKvValueBytes = valueBytes;
    if (enforceRustLimits) {
      if (keyBytes === 0 || keyBytes > RUST_MAX_KV_KEY_BYTES) {
        throw new Error(`kv key ${keyBytes} bytes exceeds max ${RUST_MAX_KV_KEY_BYTES}`);
      }
      if (valueBytes > RUST_MAX_KV_VALUE_BYTES) {
        throw new Error(`kv value ${valueBytes} bytes exceeds max ${RUST_MAX_KV_VALUE_BYTES}`);
      }
    }
    return keyBytes + valueBytes;
  };

  const keyOf = (machineId: string, threadId: string) => `${machineId}\0${threadId}`;
  const outcome = (): RustShellSaveOutcome => {
    if (rejectNext !== null) {
      const err = rejectNext;
      rejectNext = null;
      throw err;
    }
    if (deferAfter !== null) {
      if (deferAfter.remaining <= 0) {
        return { status: "deferred", reason: deferAfter.reason };
      }
      deferAfter.remaining -= 1;
    }
    return deferral === null ? { status: "saved" } : { status: "deferred", reason: deferral };
  };

  const native: RustShellStoreNative = {
    start: async () => ({ phase: "active" }),
    getKv: async (key, nowMs) => {
      if (rejectNextRead !== null) {
        const err = rejectNextRead;
        rejectNextRead = null;
        throw err;
      }
      const entry = kv.get(key) ?? null;
      if (entry === null) return null;
      if (nowMs != null && entry.expiresAtMs != null && entry.expiresAtMs <= nowMs) return null;
      return entry;
    },
    getKvBatch: async (keys, nowMs) => {
      const out: Array<RustShellKvEntry> = [];
      for (const key of keys) {
        const entry = kv.get(key);
        if (entry === undefined) continue;
        if (nowMs != null && entry.expiresAtMs != null && entry.expiresAtMs <= nowMs) continue;
        out.push(entry);
      }
      return out;
    },
    listKvPrefix: async (prefix, afterKey = null, nowMs = null, limit = 1024) => {
      if (delayListKvOnce !== null) {
        const gate = delayListKvOnce;
        delayListKvOnce = null;
        await gate;
      }
      return [...kv.values()]
        .filter((entry) => {
          if (!entry.key.startsWith(prefix)) return false;
          if (afterKey != null && entry.key <= afterKey) return false;
          if (nowMs != null && entry.expiresAtMs != null && entry.expiresAtMs <= nowMs) return false;
          return true;
        })
        .sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0))
        .slice(0, limit);
    },
    putKv: async (key, value, version, updatedAtMs, expiresAtMs) => {
      validateKvPut(key, value);
      stats.kvPutCalls += 1;
      const res = outcome();
      if (res.status === "saved") {
        kv.set(key, { key, value, version, updatedAtMs, expiresAtMs });
      }
      return res;
    },
    deleteKv: async (key) => {
      if (enforceRustLimits && (utf8Len(key) === 0 || utf8Len(key) > RUST_MAX_KV_KEY_BYTES)) {
        throw new Error(`kv key ${utf8Len(key)} bytes exceeds max ${RUST_MAX_KV_KEY_BYTES}`);
      }
      stats.kvDeleteCalls += 1;
      const res = outcome();
      if (res.status === "saved") kv.delete(key);
      return res;
    },
    pruneExpiredKv: async (nowMs) => {
      const res = outcome();
      if (res.status === "saved") {
        for (const [key, entry] of kv) {
          if (entry.expiresAtMs != null && entry.expiresAtMs <= nowMs) kv.delete(key);
        }
      }
      return res;
    },
    clearKvPrefix: async (prefix) => {
      const res = outcome();
      if (res.status === "saved") {
        for (const key of [...kv.keys()]) {
          if (key.startsWith(prefix)) kv.delete(key);
        }
      }
      return res;
    },
    clearAllKv: async () => {
      const res = outcome();
      if (res.status === "saved") kv.clear();
      return res;
    },
    upsertShellCards: async (incoming) => {
      stats.upsertCalls += 1;
      const res = outcome();
      if (res.status === "saved") {
        stats.upsertedCards += incoming.length;
        for (const card of incoming) cards.set(keyOf(card.machineId, card.threadId), card);
      }
      return res;
    },
    deleteShellCards: async (keys: ReadonlyArray<RustShellCardKey>) => {
      const res = outcome();
      if (res.status === "saved") {
        stats.deletedCards += keys.length;
        for (const key of keys) cards.delete(keyOf(key.machineId, key.threadId));
      }
      return res;
    },
    syncShellDelta: async (upserts, deletes, kvPuts, kvDeletes) => {
      if (delayNextSyncDelta !== null) {
        const gate = delayNextSyncDelta;
        delayNextSyncDelta = null;
        await gate;
      }
      stats.syncDeltaCalls += 1;
      let txBytes = 0;
      const txOps =
        1 +
        (upserts.length > 0 ? 1 : 0) +
        (deletes.length > 0 ? 1 : 0) +
        kvPuts.length +
        kvDeletes.length;
      for (const card of upserts) {
        txBytes +=
          utf8Len(card.machineId) +
          utf8Len(card.threadId) +
          utf8Len(card.projectId) +
          utf8Len(card.parentThreadId ?? "") +
          utf8Len(card.title) +
          utf8Len(card.status) +
          utf8Len(card.payload ?? "");
      }
      for (const key of deletes) {
        txBytes += utf8Len(key.machineId) + utf8Len(key.threadId);
      }
      for (const entry of kvPuts) {
        txBytes += validateKvPut(entry.key, entry.value);
      }
      for (const key of kvDeletes) {
        const keyBytes = utf8Len(key);
        if (keyBytes > stats.maxKvKeyBytes) stats.maxKvKeyBytes = keyBytes;
        if (enforceRustLimits && (keyBytes === 0 || keyBytes > RUST_MAX_KV_KEY_BYTES)) {
          throw new Error(`kv key ${keyBytes} bytes exceeds max ${RUST_MAX_KV_KEY_BYTES}`);
        }
      }
      if (txBytes > stats.maxTxBytes) stats.maxTxBytes = txBytes;
      if (txOps > stats.maxTxOps) stats.maxTxOps = txOps;
      if (enforceRustLimits) {
        if (upserts.length + deletes.length > 512) {
          throw new Error(`${upserts.length + deletes.length} shell card ops in one write (max 512)`);
        }
        if (txOps > RUST_MAX_OPS_PER_BATCH) {
          throw new Error(`${txOps} ops in one write (max ${RUST_MAX_OPS_PER_BATCH})`);
        }
        if (txBytes > RUST_MAX_PAYLOAD_BYTES_PER_WRITE) {
          throw new Error(`${txBytes} payload bytes in one write (max ${RUST_MAX_PAYLOAD_BYTES_PER_WRITE})`);
        }
      }
      const res = outcome();
      if (res.status === "saved") {
        stats.upsertedCards += upserts.length;
        stats.deletedCards += deletes.length;
        stats.kvPutCalls += kvPuts.length;
        stats.kvDeleteCalls += kvDeletes.length;
        for (const card of upserts) cards.set(keyOf(card.machineId, card.threadId), card);
        for (const key of deletes) cards.delete(keyOf(key.machineId, key.threadId));
        for (const entry of kvPuts) kv.set(entry.key, entry);
        for (const key of kvDeletes) kv.delete(key);
      }
      return res;
    },
    clearShellMachine: async (machineId) => {
      const res = outcome();
      if (res.status === "saved") {
        for (const [k, card] of cards) {
          if (card.machineId === machineId) cards.delete(k);
        }
      }
      return res;
    },
    clearAllShellCards: async () => {
      const res = outcome();
      if (res.status === "saved") cards.clear();
      return res;
    },
    queryShellCards: async (filter, cursor, limit) => {
      stats.queryCalls += 1;
      return queryCardsInMemoryFallback([...cards.values()], filter, cursor, limit);
    },
    shellSummary: async () => {
      stats.summaryCalls += 1;
      return summarizeCardsInMemoryFallback([...cards.values()]);
    },
    trimMemory: async () => {
      stats.trimCalls += 1;
      return {
        ran: true,
        closedReaders: 1,
        vacuumedPages: 4,
        walBytesBefore: 65536,
        walBytesAfter: 0,
      };
    },
  };

  return {
    native,
    kv,
    cards,
    stats,
    setDeferral: (reason) => {
      deferral = reason;
    },
    setDeferAfterCalls: (calls, reason = "paused") => {
      deferAfter = calls === null ? null : { remaining: calls, reason };
    },
    setRejectNext: (err) => {
      rejectNext = err;
    },
    setRejectNextRead: (err) => {
      rejectNextRead = err;
    },
    setDelayListKvOnce: (gate) => {
      delayListKvOnce = gate;
    },
    setDelayNextSyncDelta: (gate) => {
      delayNextSyncDelta = gate;
    },
  };
}

function createMemoryColdKv(): ShellColdIndexKv {
  const map = new Map<string, string>();
  return {
    getStringSync: (k) => map.get(k) ?? null,
    setStringSync: (k, v) => { map.set(k, v); },
    deleteKeySync: (k) => { map.delete(k); },
  };
}

function makeRawThreadCard(overrides: Record<string, unknown> & { id: string }): Record<string, unknown> {
  return {
    title: `Title ${overrides.id}`,
    projectId: "proj-1",
    status: "idle",
    updatedAt: "2026-12-18T10:00:00.000Z",
    cardSeq: 1,
    engine: { id: "codex", kind: "codex" },
    ...overrides,
  };
}

function makeCard(machineIdx: number, idx: number): RustShellCardRecord {
  const archived = Math.floor(idx / 100) % 20 === 19;
  const needsYou = Math.floor(idx / 100) % 20 === 0;
  const running = !archived && idx % 7 === 0;
  return {
    machineId: `machine-${String(machineIdx).padStart(3, "0")}`,
    threadId: `thr-${String(idx).padStart(5, "0")}`,
    projectId: `proj-${String(idx % 10).padStart(2, "0")}`,
    parentThreadId: null,
    title: idx % 50 === 0 ? `Urgent deploy #${idx}` : `Task #${idx}`,
    status: running ? "running" : needsYou ? "waiting" : "idle",
    running,
    needsYou,
    archived,
    updatedAtMs: 1_700_000_000_000 + idx * 1_000,
    cardSeq: idx + 1,
  };
}

describe("rustShellStore", () => {
  it("validates the complete native surface (rejects partial modules)", () => {
    const { native } = createFakeNativeRustShellStore();
    expect(isRustShellStoreNative(native)).toBe(true);
    expect(isRustShellStoreNative(null)).toBe(false);
    const { clearAllKv: _drop, ...partial } = native;
    expect(isRustShellStoreNative(partial)).toBe(false);
  });

  it("delta-syncs 10,000 cards across 100 machines without rewriting unchanged rows", async () => {
    const { native, stats } = createFakeNativeRustShellStore();
    const sync = createRustShellCardSync(native);
    const query = createRustShellQueryAdapter(native);

    const byMachine = new Map<string, Array<RustShellCardRecord>>();
    for (let i = 0; i < 10_000; i++) {
      const card = makeCard(i % 100, i);
      const list = byMachine.get(card.machineId) ?? [];
      list.push(card);
      byMachine.set(card.machineId, list);
    }

    for (const [machineId, list] of byMachine) {
      const res = await sync.syncMachineCards(machineId, list);
      expect(res.outcome.status).toBe("saved");
      expect(res.upserted).toBe(100);
    }
    expect(stats.upsertedCards).toBe(10_000);

    const m0 = byMachine.get("machine-000")!;
    const noop = await sync.syncMachineCards("machine-000", m0);
    expect(noop.upserted).toBe(0);
    expect(noop.deleted).toBe(0);
    expect(noop.skipped).toBe(100);

    const nextM0 = [
      { ...m0[0]!, title: "Urgent deploy #0 [edited]", updatedAtMs: m0[0]!.updatedAtMs + 500_000 },
      { ...m0[1]!, needsYou: true, updatedAtMs: m0[1]!.updatedAtMs + 500_000 },
      ...m0.slice(3),
    ];
    const delta = await sync.syncMachineCards("machine-000", nextM0);
    expect(delta.upserted).toBe(2);
    expect(delta.deleted).toBe(1);
    expect(delta.skipped).toBe(97);

    const collected: Array<RustShellCardRecord> = [];
    let cursor: RustCardQueryCursor | null = null;
    while (true) {
      const page = await query.queryCards({ archived: false, needsYou: true }, cursor, 50);
      expect(page.cards.length).toBeLessThanOrEqual(50);
      collected.push(...page.cards);
      cursor = page.nextCursor ?? null;
      if (!page.hasMore) break;
    }
    expect(new Set(collected.map((card) => card.machineId)).size).toBe(100);
    expect(collected.length).toBe(501);

    const summary = await query.shellSummary();
    expect(summary.machines.length).toBe(100);
    expect(summary.totalNeedsYou).toBe(501);
  });

  it("handles remote-machine deletes, overlapping saves, cold restart, and partial chunk deferral", async () => {
    const fake = createFakeNativeRustShellStore();
    const sync = createRustShellCardSync(fake.native);

    // 1. Remote card hosted under env-home uses its real remote machineId on delete (no stale row).
    const remoteCard: RustShellCardRecord = { ...makeCard(42, 7), machineId: "remote-node-42", threadId: "shared-tid" };
    const localCard: RustShellCardRecord = { ...makeCard(0, 8), machineId: "env-home", threadId: "shared-tid" };
    await sync.syncMachineCards("env-home", [remoteCard, localCard]);
    expect(fake.cards.size).toBe(2);
    await sync.syncMachineCards("env-home", []);
    expect(fake.cards.size).toBe(0);

    // 2. Overlapping [A] then [] serializes cleanly -> 0 stale rows remain.
    const [r1, r2] = await Promise.all([
      sync.syncMachineCards("env-home", [remoteCard]),
      sync.syncMachineCards("env-home", []),
    ]);
    expect(r1.outcome.status).toBe("saved");
    expect(r2.outcome.status).toBe("saved");
    expect(fake.cards.size).toBe(0);

    // 3. Cold restart (brand-new sync instance) followed by [] deletes previously persisted remote card.
    await sync.syncMachineCards("env-home", [remoteCard]);
    expect(fake.cards.size).toBe(1);
    const afterRestart = createRustShellCardSync(fake.native);
    await afterRestart.syncMachineCards("env-home", []);
    expect(fake.cards.size).toBe(0);

    // 4. 513-card seed where chunk 2 defers: cursor NOT published, and next [] deletes all 512 committed rows.
    const big = Array.from({ length: 513 }, (_, i) => makeCard(1, i));
    fake.setDeferAfterCalls(1, "paused");
    const partial = await afterRestart.syncMachineCards("env-big", big, {
      kvPuts: [{ key: "cursor:env-big", value: "c513", version: 1, updatedAtMs: 1_000, expiresAtMs: null }],
    });
    expect(partial.outcome).toEqual({ status: "deferred", reason: "paused" });
    expect(partial.upserted).toBe(512);
    expect(fake.kv.has("cursor:env-big")).toBe(false);
    expect(fake.cards.size).toBe(512);
    fake.setDeferAfterCalls(null);
    await afterRestart.syncMachineCards("env-big", []);
    expect(fake.cards.size).toBe(0);

    // 5. Deferred single-card transaction reports 0 committed rows and retries cleanly on flushPending.
    fake.setDeferral("paused");
    const deferred = await afterRestart.syncMachineCards("env-home", [remoteCard]);
    expect(deferred.outcome).toEqual({ status: "deferred", reason: "paused" });
    expect(deferred.upserted).toBe(0);
    expect(afterRestart.pendingCount()).toBe(1);
    fake.setDeferral(null);
    await afterRestart.flushPending();
    expect(afterRestart.pendingCount()).toBe(0);
    expect(fake.cards.size).toBe(1);
  });

  it("paginates KV hydration, guards against late overwrites, clears >1024 keys, and propagates flush errors", async () => {
    const fake = createFakeNativeRustShellStore();
    for (let i = 0; i < 1_030; i++) {
      const k = `k:${String(i).padStart(4, "0")}`;
      fake.kv.set(k, { key: k, value: `v${i}`, version: 1, updatedAtMs: 1_000, expiresAtMs: null });
    }
    const adapter = createRustShellKvAdapter(fake.native, { nowMs: () => 2_000 });
    expect(await adapter.hydratePrefix("k:", 256)).toBe(1_030);
    await adapter.clearAllAsync();
    expect(fake.kv.size).toBe(0);

    // Late hydration response must NOT overwrite a newer committed write.
    fake.kv.set("boot:route", { key: "boot:route", value: "OldRoute", version: 1, updatedAtMs: 1_000, expiresAtMs: null });
    let releaseHydrate!: () => void;
    fake.setDelayListKvOnce(new Promise<void>((resolve) => { releaseHydrate = resolve; }));
    const hydrating = adapter.hydratePrefix("boot:", 64);
    await adapter.kv.flushBatchAsync!([["boot:route", "NewRoute"]]);
    releaseHydrate();
    await hydrating;
    expect(adapter.kv.getStringSync("boot:route")).toBe("NewRoute");

    // Permanent failure rejects flushBatchAsync (never silently resolves).
    fake.setRejectNext(new Error("disk full"));
    await expect(adapter.kv.flushBatchAsync!([["boot:err", "1"]])).rejects.toThrow("disk full");

    // Deferred flushBatchAsync throws RustShellDeferredError and retries cleanly on flushPending.
    fake.setDeferral("paused");
    await expect(adapter.kv.flushBatchAsync!([["boot:def", "2"]])).rejects.toBeInstanceOf(RustShellDeferredError);
    expect(adapter.pendingCount()).toBeGreaterThanOrEqual(1);
    fake.setDeferral(null);
    await adapter.flushPending();
    expect(adapter.pendingCount()).toBe(0);
    expect(fake.kv.get("boot:def")?.value).toBe("2");
  });

  it("wires active singleton registration and revision notifications cleanly", async () => {
    const { native } = createFakeNativeRustShellStore();
    const active = createActiveRustShellStore(native);
    let revBumps = 0;
    const unsub = active.subscribe(() => { revBumps += 1; });
    setActiveRustShellStore(active);
    try {
      expect(getActiveRustShellStore()).toBe(active);
      await active.cardSync.syncMachineCards("m0", [makeCard(0, 0)]);
      expect(revBumps).toBe(1);
      expect(active.getRevision()).toBe(1);
      const trim = await active.query.trimMemory();
      expect(trim.ran).toBe(true);
      expect(trim.walBytesAfter).toBe(0);
    } finally {
      unsub();
      setActiveRustShellStore(null);
    }
    expect(getActiveRustShellStore()).toBeNull();
  });

  it("invalidates old baseline manifest on chunk 0 of a multi-chunk update so deferral never serves mixed rows", async () => {
    const fake = createFakeNativeRustShellStore();
    const store = createActiveRustShellStore(fake.native);
    const kv = createMemoryColdKv();
    const memo = createShellColdIndexMemo();

    const v1Cards = Array.from({ length: 513 }, (_, i) =>
      makeRawThreadCard({ id: `t-${i}`, title: `v1-${i}`, cardSeq: 1 }),
    );
    const first = await writeShellColdIndexOrRustDelta(
      kv,
      "env-1",
      { cursor: { seq: 1 }, cards: v1Cards, inbox: [{ id: "old-inbox" }] },
      memo,
      store,
    );
    expect(first.backend).toBe("rust");
    expect(fake.kv.has(rustShellBaselineManifestKey("env-1"))).toBe(true);

    const v2Cards = Array.from({ length: 513 }, (_, i) =>
      makeRawThreadCard({ id: `t-${i}`, title: `v2-${i}`, cardSeq: 2 }),
    );
    fake.setDeferAfterCalls(1, "paused");
    const partial = await writeShellColdIndexOrRustDelta(
      kv,
      "env-1",
      { cursor: { seq: 2 }, cards: v2Cards, inbox: [{ id: "new-inbox" }] },
      memo,
      store,
    );
    expect(partial.backend).toBe("rust");
    if (partial.backend === "rust") {
      expect(partial.outcome).toEqual({ status: "deferred", reason: "paused" });
    }
    // Old manifest MUST be gone so reads cannot combine 512 v2 cards + 1 v1 card with v1 cursor/inbox.
    expect(fake.kv.has(rustShellBaselineManifestKey("env-1"))).toBe(false);
    const loadedDuringPartial = await readShellColdIndexOrRustDelta(kv, "env-1", memo, store);
    expect(loadedDuringPartial.result.status).toBe("absent");

    // Once resumed, flushPending commits chunk 2 and publishes the v2 manifest cleanly.
    fake.setDeferAfterCalls(null);
    await store.cardSync.flushPending();
    const loadedAfterResume = await readShellColdIndexOrRustDelta(kv, "env-1", memo, store);
    expect(loadedAfterResume.result.status).toBe("ok");
    if (loadedAfterResume.result.status === "ok") {
      expect(loadedAfterResume.result.baseline.cursor).toEqual({ seq: 2 });
      expect(loadedAfterResume.result.baseline.cards.length).toBe(513);
      expect(loadedAfterResume.result.baseline.cards.every((c) => String(c.title).startsWith("v2-"))).toBe(true);
      expect(loadedAfterResume.result.baseline.inbox).toEqual([{ id: "new-inbox" }]);
    }
  });

  it("isolates shared remote node cards across environments and handles object ThreadFence", async () => {
    const fake = createFakeNativeRustShellStore();
    const store = createActiveRustShellStore(fake.native);
    const kv = createMemoryColdKv();
    const memo = createShellColdIndexMemo();

    const cardA = makeRawThreadCard({
      id: "shared-thread",
      title: "From Env A",
      machine: { nodeId: "remote-node-7" },
      status: "running",
      activeRunId: "run-1",
      needsYou: { kind: "approval" },
      fenced: { at: "2026-12-18T11:00:00.000Z", reason: "paused" },
    });
    const cardB = makeRawThreadCard({
      id: "shared-thread",
      title: "From Env B",
      machine: { nodeId: "remote-node-7" },
      status: "running",
      activeRunId: "run-2",
    });

    await writeShellColdIndexOrRustDelta(kv, "env-A", { cursor: { seq: 10 }, cards: [cardA] }, memo, store);
    await writeShellColdIndexOrRustDelta(kv, "env-B", { cursor: { seq: 20 }, cards: [cardB] }, memo, store);

    expect(fake.cards.size).toBe(2);
    const recA = fake.cards.get(`${rustShellScopedMachineId("env-A", "remote-node-7")}\0shared-thread`);
    expect(recA).toBeDefined();
    expect(recA!.running).toBe(false);
    expect(recA!.needsYou).toBe(false);

    const recB = fake.cards.get(`${rustShellScopedMachineId("env-B", "remote-node-7")}\0shared-thread`);
    expect(recB).toBeDefined();
    expect(recB!.running).toBe(true);

    // Deleting env-A must leave env-B's baseline and remote card completely untouched.
    await deleteShellColdIndexOrRustDelta(kv, "env-A", memo, store);
    const readA = await readShellColdIndexOrRustDelta(kv, "env-A", memo, store);
    const readB = await readShellColdIndexOrRustDelta(kv, "env-B", memo, store);
    expect(readA.result.status).toBe("absent");
    expect(readB.result.status).toBe("ok");
    if (readB.result.status === "ok") {
      expect(readB.result.baseline.cards.length).toBe(1);
      expect(readB.result.baseline.cards[0]!.title).toBe("From Env B");
    }
  });

  it("retains pending sync on cold reconciliation failure without unhandled rejections and aborts queued saves on global clear", async () => {
    const fake = createFakeNativeRustShellStore();
    const sync = createRustShellCardSync(fake.native);

    // Cold reconciliation throws (e.g. suspended initial read) -> queued in pendingByEnv & retried cleanly.
    fake.setRejectNextRead(new Error("suspended"));
    await expect(sync.syncMachineCards("env-cold", [makeCard(0, 1)])).rejects.toThrow("suspended");
    expect(sync.pendingCount()).toBe(1);
    await sync.flushPending();
    expect(sync.pendingCount()).toBe(0);
    expect(fake.cards.size).toBe(1);

    // Queued save behind an in-flight save MUST NOT resurrect rows after invalidateForGlobalClear().
    let releaseFirst!: () => void;
    fake.setDelayNextSyncDelta(new Promise<void>((resolve) => { releaseFirst = resolve; }));
    const first = sync.syncMachineCards("env-race", [makeCard(1, 10)]);
    const queued = sync.syncMachineCards("env-race", [makeCard(1, 11)]);
    sync.invalidateForGlobalClear();
    fake.cards.clear();
    fake.kv.clear();
    releaseFirst();
    await Promise.all([first, queued]);
    // Flush must also have nothing left to resurrect.
    await sync.flushPending();
    expect(sync.pendingCount()).toBe(0);
    expect(fake.cards.has("machine-001\0thr-00011")).toBe(false);
  });

  it("serializes multi-chunk 501-entry KV batches against newer writes and supports 3000-char L0 + getStringAsync read-through", async () => {
    const fake = createFakeNativeRustShellStore();
    const adapter = createRustShellKvAdapter(fake.native, { nowMs: () => 5_000 });

    // 3,000-char value stays cached in L0 and reads synchronously.
    const bigVal = "x".repeat(3_000);
    await adapter.kv.flushBatchAsync!([["big:3k", bigVal]]);
    expect(adapter.kv.getStringSync("big:3k")).toBe(bigVal);

    // Evicting L0 memory cache still allows getStringAsync read-through from Rust SQLite.
    adapter.evictMemoryCache();
    expect(adapter.kv.getStringSync("big:3k")).toBeNull();
    expect(await adapter.getStringAsync("big:3k")).toBe(bigVal);
    expect(adapter.kv.getStringSync("big:3k")).toBe(bigVal);

    // 501-entry batch where chunk 1 is delayed and key-500 receives a newer write concurrently.
    const entries: Array<readonly [string, string]> = Array.from({ length: 501 }, (_, i) => [
      `batch:k${String(i).padStart(3, "0")}`,
      i === 500 ? "old" : `v${i}`,
    ]);
    let releaseChunk1!: () => void;
    fake.setDelayNextSyncDelta(new Promise<void>((resolve) => { releaseChunk1 = resolve; }));
    const batchPromise = adapter.kv.flushBatchAsync!(entries);
    adapter.kv.setStringSync("batch:k500", "new");
    releaseChunk1();
    await batchPromise;
    await adapter.drainInFlight();

    expect(adapter.kv.getStringSync("batch:k500")).toBe("new");
    expect(fake.kv.get("batch:k500")?.value).toBe("new");
    expect(adapter.pendingCount()).toBe(0);
  });

  it("rejects torn multi-page reads during concurrent updates, prevents delimiter collisions, and commits 2049-key KV batches", async () => {
    // 1. Injective machine scoping prevents delimiter collision between ("A", "B") and ("A::remote::B", "A::remote::B").
    expect(rustShellScopedMachineId("A", "B")).not.toBe(
      rustShellScopedMachineId("A::remote::B", "A::remote::B"),
    );

    // 2. Torn read protection: reader fetches page 1 (256 v1 cards), concurrent multi-chunk v2 update
    // starts and defers on chunk 2 (invalidating v1 manifest) before page 2 -> reader returns absent, never mixed.
    const fake = createFakeNativeRustShellStore();
    const store = createActiveRustShellStore(fake.native);
    const kv = createMemoryColdKv();
    const memo = createShellColdIndexMemo();

    const v1Cards = Array.from({ length: 513 }, (_, i) =>
      makeRawThreadCard({ id: `c-${String(i).padStart(4, "0")}`, title: `v1-${i}`, cardSeq: 1 }),
    );
    await writeShellColdIndexOrRustDelta(kv, "env-torn", { cursor: { seq: 1 }, cards: v1Cards }, memo, store);

    let queryPageCount = 0;
    let resolvePage1!: () => void;
    let releasePage2!: () => void;
    const page1Done = new Promise<void>((resolve) => { resolvePage1 = resolve; });
    const origQuery = store.query.queryCards;
    const wrappedStore = {
      ...store,
      query: {
        ...store.query,
        queryCards: async (
          filter: Parameters<typeof origQuery>[0],
          cursor?: Parameters<typeof origQuery>[1],
          limit?: number,
        ) => {
          queryPageCount += 1;
          const res = await origQuery(filter, cursor, limit);
          if (queryPageCount === 1) {
            resolvePage1();
            await new Promise<void>((r) => { releasePage2 = r; });
          }
          return res;
        },
      },
    };

    const readPromise = readShellColdIndexOrRustDelta(kv, "env-torn", memo, wrappedStore);
    await page1Done;

    // Concurrent partial v2 update (chunk 0 overwrites 512 cards & deletes old manifest; chunk 1 defers).
    const v2Cards = Array.from({ length: 513 }, (_, i) =>
      makeRawThreadCard({ id: `c-${String(i).padStart(4, "0")}`, title: `v2-${i}`, cardSeq: 2 }),
    );
    fake.setDeferAfterCalls(1, "paused");
    await writeShellColdIndexOrRustDelta(kv, "env-torn", { cursor: { seq: 2 }, cards: v2Cards }, memo, store);
    releasePage2();

    const tornResult = await readPromise;
    expect(tornResult.result.status).toBe("absent");

    // 3. 2049-entry KV batch commits every single key (including key 0) without stranding.
    const kvFake = createFakeNativeRustShellStore();
    const adapter = createRustShellKvAdapter(kvFake.native, { nowMs: () => 10_000 });
    const bigBatch: Array<readonly [string, string]> = Array.from({ length: 2_049 }, (_, i) => [
      `k:${String(i).padStart(4, "0")}`,
      `val-${i}`,
    ]);
    await adapter.kv.flushBatchAsync!(bigBatch);
    expect(adapter.pendingCount()).toBe(0);
    expect(kvFake.kv.size).toBe(2_049);
    expect(kvFake.kv.get("k:0000")?.value).toBe("val-0");
    expect(kvFake.kv.get("k:2048")?.value).toBe("val-2048");
  });

  it("isolates literal tuple environment IDs on clear, prevents rejected clears from replaying pending saves, and keeps manifests intact on transient read errors", async () => {
    // 1. Clearing literal environment ID `["A","B"]` must NOT delete environment "A"'s remote "B" card.
    const fake = createFakeNativeRustShellStore();
    const store = createActiveRustShellStore(fake.native);
    const kv = createMemoryColdKv();
    const memo = createShellColdIndexMemo();

    const remoteCard = makeRawThreadCard({
      id: "t-remote",
      title: "Remote B on A",
      machine: { nodeId: "B" },
    });
    await writeShellColdIndexOrRustDelta(kv, "A", { cursor: { seq: 1 }, cards: [remoteCard] }, memo, store);
    expect(fake.cards.size).toBe(1);

    const freshSync = createRustShellCardSync(fake.native);
    await freshSync.clearMachine('["A","B"]');
    expect(fake.cards.size).toBe(1);
    const reloadedA = await readShellColdIndexOrRustDelta(kv, "A", memo, store);
    expect(reloadedA.result.status).toBe("ok");

    // 2. Transient query error during readShellColdIndexOrRustDelta must NOT delete the valid manifest.
    const throwingStore = {
      ...store,
      query: {
        ...store.query,
        queryCards: async () => {
          throw new Error("transient sqlite busy");
        },
      },
    };
    const transient = await readShellColdIndexOrRustDelta(kv, "A", memo, throwingStore);
    expect(transient.result.status).toBe("absent");
    expect(fake.kv.has(rustShellBaselineManifestKey("A"))).toBe(true);

    // 3. Rejected clearMachine supersedes an older pending sync so flushPending never replays old cards.
    const fakeClear = createFakeNativeRustShellStore();
    const syncClear = createRustShellCardSync(fakeClear.native);
    fakeClear.setDeferral("paused");
    await syncClear.syncMachineCards("env-x", [makeCard(0, 1)]);
    expect(syncClear.pendingCount()).toBe(1);
    fakeClear.setDeferral(null);
    fakeClear.setRejectNext(new Error("io error on clear"));
    await expect(syncClear.clearMachine("env-x")).rejects.toThrow("io error on clear");
    expect(syncClear.hasPendingClear("env-x")).toBe(true);
    await syncClear.flushPending();
    expect(syncClear.pendingCount()).toBe(0);
    expect(fakeClear.cards.size).toBe(0);
  });

  it("shards large fleets (>1 MiB single-machine and multi-machine) under Rust KV limits with incremental updates and clean pruning", async () => {
    const fake = createFakeNativeRustShellStore({ enforceRustLimits: true });
    const sync = createRustShellCardSync(fake.native);
    const envId = "env-large-fleet-0001";
    const primaryMachine = rustShellScopedMachineId(
      envId,
      "node-primary-workstation-0123456789abcdef-0123456789abcdef",
    );

    // 1. Single machine with 20,000 long thread IDs (~3.3 MiB as a single JSON array)
    //    + 20 remote machines with 200 threads each (4,000 more cards -> >3.8 MiB total!).
    const singleMachineCards: Array<RustShellCardRecord> = [];
    for (let i = 0; i < 20_000; i++) {
      singleMachineCards.push({
        ...makeCard(0, i),
        machineId: primaryMachine,
        threadId: `thr_long_single_machine_identifier_${String(i).padStart(6, "0")}_aaaaaaaaaaaaaaaaaaaaaaaa`,
      });
    }
    const remoteMachineCards: Array<RustShellCardRecord> = [];
    for (let m = 0; m < 20; m++) {
      const remoteMachine = rustShellScopedMachineId(
        envId,
        `remote-node-${String(m).padStart(3, "0")}-abcdef0123456789abcdef0123456789`,
      );
      for (let t = 0; t < 200; t++) {
        remoteMachineCards.push({
          ...makeCard(m + 1, t),
          machineId: remoteMachine,
          threadId: `thr_remote_${String(m).padStart(3, "0")}_${String(t).padStart(5, "0")}_bbbbbbbbbbbbbbbb`,
        });
      }
    }
    const allCards = [...singleMachineCards, ...remoteMachineCards];
    // Confirm the raw combined (machineId, threadId) JSON array would exceed Rust's 1 MiB cap.
    const naiveBytes = utf8Len(
      JSON.stringify({ v: 1, keys: allCards.map((c) => [c.machineId, c.threadId]) }),
    );
    expect(naiveBytes).toBeGreaterThan(RUST_MAX_KV_VALUE_BYTES);

    const seedRes = await sync.syncMachineCards(envId, allCards);
    expect(seedRes.outcome.status).toBe("saved");
    expect(seedRes.upserted).toBe(24_000);
    expect(fake.cards.size).toBe(24_000);
    expect(fake.stats.maxKvValueBytes).toBeGreaterThan(0);
    expect(fake.stats.maxKvValueBytes).toBeLessThan(256 * 1024);
    expect(fake.stats.maxTxBytes).toBeLessThan(RUST_MAX_PAYLOAD_BYTES_PER_WRITE);
    expect(fake.stats.maxTxOps).toBeLessThanOrEqual(RUST_MAX_OPS_PER_BATCH);

    const shardKeysAfterSeed = [...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"));
    expect(shardKeysAfterSeed.length).toBeGreaterThan(20);

    // 2. Incremental update: edit 1 existing card, add 2 new cards, remove 3 cards -> touches only affected shard(s).
    const kvPutsBeforeDelta = fake.stats.kvPutCalls;
    const editedPrimary = { ...singleMachineCards[0]!, title: "Edited primary card #0", cardSeq: 99_999 };
    const addedCardA: RustShellCardRecord = {
      ...makeCard(0, 99_001),
      machineId: primaryMachine,
      threadId: "thr_added_incremental_000001_aaaaaaaaaaaaaaaaaaaaaaaa",
    };
    const addedCardB: RustShellCardRecord = {
      ...makeCard(0, 99_002),
      machineId: primaryMachine,
      threadId: "thr_added_incremental_000002_aaaaaaaaaaaaaaaaaaaaaaaa",
    };
    const nextCards = [
      editedPrimary,
      ...singleMachineCards.slice(4), // removed indices 1, 2, 3
      addedCardA,
      addedCardB,
      ...remoteMachineCards,
    ];
    const deltaRes = await sync.syncMachineCards(envId, nextCards);
    expect(deltaRes.outcome.status).toBe("saved");
    expect(deltaRes.upserted).toBe(3);
    expect(deltaRes.deleted).toBe(3);
    expect(deltaRes.skipped).toBe(23_996);
    expect(fake.cards.size).toBe(23_999);
    const kvPutsForDelta = fake.stats.kvPutCalls - kvPutsBeforeDelta;
    expect(kvPutsForDelta).toBeLessThanOrEqual(3);

    // 3. Cold restart: brand-new sync instance reads & merges all shards accurately and prunes removed machines cleanly.
    const afterRestart = createRustShellCardSync(fake.native);
    const keptRemoteCards = remoteMachineCards.filter(
      (c) => c.machineId !== remoteMachineCards[0]!.machineId,
    );
    const pruneRes = await afterRestart.syncMachineCards(envId, [
      editedPrimary,
      ...singleMachineCards.slice(4),
      addedCardA,
      addedCardB,
      ...keptRemoteCards,
    ]);
    expect(pruneRes.outcome.status).toBe("saved");
    expect(pruneRes.deleted).toBe(200);
    expect(fake.cards.size).toBe(23_799);
    const shardKeysAfterPrune = [...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"));
    expect(shardKeysAfterPrune.length).toBeLessThan(shardKeysAfterSeed.length);

    // 4. Cold restart + clearMachine removes every card and every shard (zero orphaned shards).
    const afterRestart2 = createRustShellCardSync(fake.native);
    const clearRes = await afterRestart2.clearMachine(envId);
    expect(clearRes.status).toBe("saved");
    expect(fake.cards.size).toBe(0);
    const remainingKeys = [...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"));
    expect(remainingKeys).toEqual([]);
  });

  it("migrates legacy single-key manifests, isolates overlapping env prefixes, handles zero-card syncs, and recovers partial sharded deferrals", async () => {
    const fake = createFakeNativeRustShellStore({ enforceRustLimits: true });

    // 1. Legacy v1 single-key fallback & migration on cold restart.
    const legacyCardA = { ...makeCard(0, 1), machineId: "m-leg", threadId: "t-leg-1" };
    const legacyCardB = { ...makeCard(0, 2), machineId: "m-leg", threadId: "t-leg-2" };
    fake.cards.set("m-leg\0t-leg-1", legacyCardA);
    fake.cards.set("m-leg\0t-leg-2", legacyCardB);
    fake.kv.set("goat2:shell-env-keys:env-legacy", {
      key: "goat2:shell-env-keys:env-legacy",
      value: JSON.stringify({
        v: 1,
        keys: [
          ["m-leg", "t-leg-1"],
          ["m-leg", "t-leg-2"],
        ],
      }),
      version: 1,
      updatedAtMs: 1_000,
      expiresAtMs: null,
    });

    const sync = createRustShellCardSync(fake.native);
    const legacyCardC = { ...makeCard(0, 3), machineId: "m-leg", threadId: "t-leg-3" };
    const migrated = await sync.syncMachineCards("env-legacy", [legacyCardA, legacyCardC]);
    expect(migrated.outcome.status).toBe("saved");
    expect(migrated.deleted).toBe(1);
    expect(fake.cards.has("m-leg\0t-leg-2")).toBe(false);
    expect(fake.cards.has("m-leg\0t-leg-1")).toBe(true);
    expect(fake.cards.has("m-leg\0t-leg-3")).toBe(true);
    expect(fake.kv.has("goat2:shell-env-keys:env-legacy")).toBe(false);

    // Cold restart after migration still knows about t-leg-1 and t-leg-3.
    const postMigrateSync = createRustShellCardSync(fake.native);
    await postMigrateSync.syncMachineCards("env-legacy", []);
    expect(fake.cards.size).toBe(0);
    expect([...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"))).toEqual([]);

    // 2. Zero-card sync on a fresh environment leaves zero shard entries.
    const emptyRes = await postMigrateSync.syncMachineCards("env-empty", []);
    expect(emptyRes.outcome.status).toBe("saved");
    expect([...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"))).toEqual([]);

    // 3. Prefix isolation: "env", "env:0", and "v2:env" never collide on read or clear.
    await postMigrateSync.syncMachineCards("env", [{ ...makeCard(1, 1), machineId: "m-env", threadId: "t-1" }]);
    await postMigrateSync.syncMachineCards("env:0", [{ ...makeCard(2, 2), machineId: "m-env0", threadId: "t-2" }]);
    await postMigrateSync.syncMachineCards("v2:env", [{ ...makeCard(3, 3), machineId: "m-v2env", threadId: "t-3" }]);
    const isolatedRestart = createRustShellCardSync(fake.native);
    await isolatedRestart.clearMachine("env");
    expect(fake.cards.has("m-env\0t-1")).toBe(false);
    expect(fake.cards.has("m-env0\0t-2")).toBe(true);
    expect(fake.cards.has("m-v2env\0t-3")).toBe(true);
    await isolatedRestart.clearAll();
    expect(fake.cards.size).toBe(0);
    expect([...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"))).toEqual([]);

    // 4. Partial deferral across chunks during sharded seed: cold restart cleans up committed chunks.
    const deferredCards = Array.from({ length: 1_200 }, (_, i) => ({
      ...makeCard(0, i),
      machineId: "m-partial",
      threadId: `thr_partial_${String(i).padStart(5, "0")}`,
    }));
    fake.setDeferAfterCalls(1, "paused");
    const partialRes = await isolatedRestart.syncMachineCards("env-partial", deferredCards);
    expect(partialRes.outcome).toEqual({ status: "deferred", reason: "paused" });
    expect(partialRes.upserted).toBe(512);
    expect(fake.cards.size).toBe(512);
    fake.setDeferAfterCalls(null);
    const restartedAfterPartial = createRustShellCardSync(fake.native);
    await restartedAfterPartial.syncMachineCards("env-partial", []);
    expect(fake.cards.size).toBe(0);
    expect([...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"))).toEqual([]);
  });

  it("shards upsertLiveCards owned-keys under the 1 MiB KV cap and clears 100% on cold restart", async () => {
    const fake = createFakeNativeRustShellStore({ enforceRustLimits: true });
    const sync = createRustShellCardSync(fake.native);
    const envId = "env-live-sharded";
    // ~1.3 MiB of thread IDs across live upserts (> 1 MiB single KV value cap).
    const liveCards = Array.from({ length: 16_000 }, (_, i) => ({
      ...makeCard(i % 4, i),
      machineId: `m-live-${i % 4}`,
      threadId: `thr_live_sharded_${"x".repeat(60)}_${String(i).padStart(6, "0")}`,
    }));
    const upRes = await sync.upsertLiveCards!(envId, liveCards, [], false);
    expect(upRes.status).toBe("saved");
    expect(fake.cards.size).toBe(16_000);
    const shardKeys = [...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"));
    expect(shardKeys.length).toBeGreaterThan(2);

    // Incremental live delete of a subset removes cards and shrinks/prunes shards without exceeding caps.
    const toDelete = liveCards.slice(0, 1_500).map((c) => ({
      machineId: c.machineId,
      threadId: c.threadId,
    }));
    const delRes = await sync.upsertLiveCards!(envId, [], toDelete, false);
    expect(delRes.status).toBe("saved");
    expect(fake.cards.size).toBe(14_500);

    // Cold restart + clearMachine wipes every remaining live card and every shard cleanly.
    const afterRestart = createRustShellCardSync(fake.native);
    const clearRes = await afterRestart.clearMachine(envId);
    expect(clearRes.status).toBe("saved");
    expect(fake.cards.size).toBe(0);
    expect([...fake.kv.keys()].filter((k) => k.startsWith("goat2:shell-env-keys:"))).toEqual([]);
  });

  it("supports v3 rootOnly, priorityOnly, launcherKey active-first paging with sortRank cursor, summary rollups, cardsEqual diffing, and raw cold-card mapping", async () => {
    const launcherKey = "env-1:goat2goat";
    const m1 = rustShellScopedMachineId("env-1", "env-1");
    const m2 = rustShellScopedMachineId("env-1", "node-2");
    const records: Array<RustShellCardRecord> = [
      // Root launcher
      {
        machineId: m1,
        threadId: "goat2goat",
        projectId: "proj-a",
        parentThreadId: null,
        launcherKey: null,
        isRoot: true,
        priorityFlags: 0,
        title: "GOAT2GOAT",
        status: "idle",
        running: false,
        needsYou: false,
        archived: false,
        updatedAtMs: 1_000,
        cardSeq: 1,
      },
      // Pinned root (priority bit, not running/needsYou)
      {
        machineId: m1,
        threadId: "root-pinned",
        projectId: "proj-a",
        parentThreadId: null,
        launcherKey: null,
        isRoot: true,
        priorityFlags: RUST_PRIORITY_FLAG_PINNED,
        title: "Pinned Root",
        status: "idle",
        running: false,
        needsYou: false,
        archived: false,
        updatedAtMs: 500,
        cardSeq: 2,
      },
      // Remote-delegated running child (counts in runningCards, NOT liftRunningCards!)
      {
        machineId: m2,
        threadId: "child-delegated",
        projectId: "proj-b",
        parentThreadId: null,
        launcherKey,
        isRoot: false,
        priorityFlags: RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_REMOTE_DELEGATED,
        title: "Delegated Worker",
        status: "running",
        running: true,
        needsYou: false,
        archived: false,
        updatedAtMs: 2_000,
        cardSeq: 3,
      },
      // Folded child: needsYou (sortRank 0)
      {
        machineId: m1,
        threadId: "child-needs",
        projectId: "proj-a",
        parentThreadId: null,
        launcherKey,
        isRoot: false,
        priorityFlags: RUST_PRIORITY_FLAG_NEEDS_YOU,
        title: "Child Needs You",
        status: "waiting",
        running: false,
        needsYou: true,
        archived: false,
        updatedAtMs: 1_100,
        cardSeq: 4,
      },
      // Folded child: running (sortRank 1)
      {
        machineId: m2,
        threadId: "child-running",
        projectId: "proj-b",
        parentThreadId: null,
        launcherKey,
        isRoot: false,
        priorityFlags: RUST_PRIORITY_FLAG_RUNNING,
        title: "Child Running",
        status: "running",
        running: true,
        needsYou: false,
        archived: false,
        updatedAtMs: 1_200,
        cardSeq: 5,
      },
      // Folded child: unread (sortRank 2)
      {
        machineId: m1,
        threadId: "child-unread",
        projectId: "proj-a",
        parentThreadId: null,
        launcherKey,
        isRoot: false,
        priorityFlags: RUST_PRIORITY_FLAG_UNREAD,
        title: "Child Unread",
        status: "idle",
        running: false,
        needsYou: false,
        archived: false,
        updatedAtMs: 1_500,
        cardSeq: 6,
      },
      // Folded child: quiet (sortRank 3, newest timestamp to verify active-first beats recency!)
      {
        machineId: m1,
        threadId: "child-quiet",
        projectId: "proj-a",
        parentThreadId: null,
        launcherKey,
        isRoot: false,
        priorityFlags: 0,
        title: "Child Quiet",
        status: "idle",
        running: false,
        needsYou: false,
        archived: false,
        updatedAtMs: 9_999,
        cardSeq: 7,
      },
    ];

    // rootOnly returns only roots
    const rootsPage = queryCardsInMemoryFallback(records, { archived: false, rootOnly: true }, null, 50);
    expect(rootsPage.cards.map((c) => c.threadId)).toEqual(["goat2goat", "root-pinned"]);

    // priorityOnly + rootOnly returns pinned root
    const priRoots = queryCardsInMemoryFallback(
      records,
      { archived: false, rootOnly: true, priorityOnly: true },
      null,
      50,
    );
    expect(priRoots.cards.map((c) => c.threadId)).toEqual(["root-pinned"]);
    expect(RUST_PRIORITY_RESCUE_MASK).toBe(0x7f);

    // launcherKey pages in active-first sortRank order across cursor boundaries with 0 duplicates
    const cp1 = queryCardsInMemoryFallback(records, { archived: false, launcherKey }, null, 2);
    expect(cp1.cards.map((c) => c.threadId)).toEqual(["child-needs", "child-delegated"]);
    expect(cp1.hasMore).toBe(true);
    expect(cp1.nextCursor?.sortRank).toBe(1);
    const cp2 = queryCardsInMemoryFallback(records, { archived: false, launcherKey }, cp1.nextCursor!, 2);
    expect(cp2.cards.map((c) => c.threadId)).toEqual(["child-running", "child-unread"]);
    expect(cp2.hasMore).toBe(true);
    expect(cp2.nextCursor?.sortRank).toBe(2);
    const cp3 = queryCardsInMemoryFallback(records, { archived: false, launcherKey }, cp2.nextCursor!, 2);
    expect(cp3.cards.map((c) => c.threadId)).toEqual(["child-quiet"]);
    expect(cp3.hasMore).toBe(false);

    // summarizeCardsInMemoryFallback returns exact totalRoots, rootCards, launchers, and projects
    const summary = summarizeCardsInMemoryFallback(records);
    expect(summary.totalRoots).toBe(2);
    expect(summary.machines.find((m) => m.machineId === m1)?.rootCards).toBe(2);
    expect(summary.machines.find((m) => m.machineId === m2)?.rootCards).toBe(0);
    expect(summary.projects).toEqual([{ machineId: m1, projectId: "proj-a", rootCards: 2 }]);
    expect(summary.launchers).toEqual([
      {
        launcherKey,
        totalCards: 5,
        runningCards: 2,
        needsYouCards: 1,
        unreadCards: 1,
        liftRunningCards: 1,
        latestUpdatedAtMs: 9_999,
      },
    ]);

    // Older native binary without optional `getShellCards` still passes isRustShellStoreNative
    const fake = createFakeNativeRustShellStore();
    expect(isRustShellStoreNative(fake.native)).toBe(true);

    // cardsEqual detects changes in launcherKey, isRoot, priorityFlags during syncMachineCards
    const sync = createRustShellCardSync(fake.native);
    await sync.syncMachineCards("env-1", [records[0]!]);
    const updatedFlag = await sync.syncMachineCards("env-1", [
      { ...records[0]!, priorityFlags: RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE | RUST_PRIORITY_FLAG_PROVIDER_WAIT | RUST_PRIORITY_FLAG_WOKE },
    ]);
    expect(updatedFlag.upserted).toBe(1);

    // writeShellColdIndexOrRustDelta maps raw ThreadCards into exact v3 launcherKey/isRoot/priorityFlags
    const kvStore = new Map<string, string>();
    const kv: ShellColdIndexKv = {
      getStringSync: (k) => kvStore.get(k) ?? null,
      setStringSync: (k, v) => { kvStore.set(k, v); },
      deleteKeySync: (k) => { kvStore.delete(k); },
    };
    const activeStore = createActiveRustShellStore(fake.native);
    await writeShellColdIndexOrRustDelta(
      kv,
      "env-cold",
      {
        cursor: null,
        cards: [
          {
            id: "raw-child",
            cardSeq: 1,
            projectId: "p1",
            title: "Raw Remote Child",
            status: "queued",
            unread: true,
            providerWait: { reason: "rate_limit" },
            wokeAt: "2026-12-18T11:00:00.000Z",
            machine: { nodeId: "peer-9", name: "Peer 9" },
            launchedBy: { kind: "launch", threadId: "parent-9", environmentId: null, via: "thread_launch" },
            engine: { providerInstanceId: "p" },
          },
          {
            id: "raw-fork",
            cardSeq: 2,
            projectId: "p1",
            title: "Forked Root",
            status: "idle",
            settledOverride: "active",
            forkedFrom: { threadId: "base-1" },
            engine: { providerInstanceId: "p" },
          },
          {
            id: "raw-side",
            cardSeq: 3,
            projectId: "p1",
            title: "Side Chat",
            status: "idle",
            sideChatOf: "raw-fork",
            engine: { providerInstanceId: "p" },
          },
        ],
      },
      createShellColdIndexMemo(),
      activeStore,
    );
    const rawChildRec = [...fake.cards.values()].find((c) => c.threadId === "raw-child");
    expect(rawChildRec?.isRoot).toBe(false);
    expect(rawChildRec?.launcherKey).toBe("env-cold:goat2-remote:peer-9:parent-9");
    expect(
      (rawChildRec?.priorityFlags ?? 0) &
        (RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_UNREAD | RUST_PRIORITY_FLAG_PROVIDER_WAIT | RUST_PRIORITY_FLAG_WOKE),
    ).toBe(
      RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_UNREAD | RUST_PRIORITY_FLAG_PROVIDER_WAIT | RUST_PRIORITY_FLAG_WOKE,
    );
    const rawForkRec = [...fake.cards.values()].find((c) => c.threadId === "raw-fork");
    expect(rawForkRec?.isRoot).toBe(true);
    expect((rawForkRec?.priorityFlags ?? 0) & RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE).toBe(
      RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE,
    );
    const rawSideRec = [...fake.cards.values()].find((c) => c.threadId === "raw-side");
    expect(rawSideRec?.isRoot).toBe(false);
  });

  it("P1-2 & P2-1: aligns relayed remote launcherKey with mapRemoteLaunchedBy, preserves fenced sticky flags, handles retrying/openResends, and matches Rust isRunning in fallback summary", async () => {
    const fake = createFakeNativeRustShellStore();
    const activeStore = createActiveRustShellStore(fake.native);
    const kvStore = new Map<string, string>();
    const kv: ShellColdIndexKv = {
      getStringSync: (k) => kvStore.get(k) ?? null,
      setStringSync: (k, v) => { kvStore.set(k, v); },
      deleteKeySync: (k) => { kvStore.delete(k); },
    };

    await writeShellColdIndexOrRustDelta(
      kv,
      "env-relay",
      {
        cursor: null,
        cards: [
          // Local launcher thread held on the relay host
          {
            id: "local-parent",
            cardSeq: 1,
            projectId: "p1",
            title: "Local Parent",
            status: "idle",
            engine: { providerInstanceId: "p" },
          },
          // Relayed remote card on peer-b launched by local-parent under an unknown Pen 2 host nodeId
          {
            id: "remote-from-local",
            cardSeq: 2,
            projectId: "p1",
            title: "Remote From Local",
            status: "retrying",
            openResends: 2,
            machine: { nodeId: "peer-b", name: "Peer B" },
            launchedBy: {
              kind: "launch",
              threadId: "local-parent",
              environmentId: "pen2-host-alias",
              via: "thread_launch",
            },
            engine: { providerInstanceId: "p" },
          },
          // Relayed remote card on peer-b launched by a thread on peer-c
          {
            id: "remote-from-peer-c",
            cardSeq: 3,
            projectId: "p1",
            title: "Remote From Peer C",
            status: "idle",
            machine: { nodeId: "peer-b", name: "Peer B" },
            launchedBy: {
              kind: "launch",
              threadId: "peer-c-launcher",
              environmentId: "peer-c",
              via: "delegate_task",
            },
            engine: { providerInstanceId: "p" },
          },
          // Fenced card with sticky flags (PINNED, UNREAD, ACTIVE_OVERRIDE, REMOTE_DELEGATED)
          {
            id: "fenced-sticky",
            cardSeq: 4,
            projectId: "p1",
            title: "Fenced Sticky",
            status: "running",
            fenced: { at: "2026-12-18T12:00:00.000Z", reason: "disconnect" },
            pinnedAt: "2026-12-18T10:00:00.000Z",
            unread: true,
            settledOverride: "active",
            openAsks: 1,
            launchedBy: {
              kind: "launch",
              threadId: "some-launcher",
              environmentId: "peer-x",
              via: "delegate_task",
            },
            engine: { providerInstanceId: "p" },
          },
        ],
      },
      createShellColdIndexMemo(),
      activeStore,
    );

    const fromLocal = [...fake.cards.values()].find((c) => c.threadId === "remote-from-local");
    // Pen 2 alias resolved via makeLauncherOwnerIndex to local host (owner === null) -> "env-relay:local-parent"
    expect(fromLocal?.launcherKey).toBe("env-relay:local-parent");
    // status === "retrying" -> running; openResends > 0 -> needsYou
    expect(fromLocal?.running).toBe(true);
    expect(fromLocal?.needsYou).toBe(true);
    expect((fromLocal?.priorityFlags ?? 0) & (RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_NEEDS_YOU)).toBe(
      RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_NEEDS_YOU,
    );

    const fromPeerC = [...fake.cards.values()].find((c) => c.threadId === "remote-from-peer-c");
    // Relayed remote card launched by peer-c -> always keyed under relay envId with encoded remote threadId!
    expect(fromPeerC?.launcherKey).toBe("env-relay:goat2-remote:peer-c:peer-c-launcher");
    expect((fromPeerC?.priorityFlags ?? 0) & RUST_PRIORITY_FLAG_REMOTE_DELEGATED).toBe(
      RUST_PRIORITY_FLAG_REMOTE_DELEGATED,
    );

    const fencedSticky = [...fake.cards.values()].find((c) => c.threadId === "fenced-sticky");
    expect(fencedSticky?.running).toBe(false);
    expect(fencedSticky?.needsYou).toBe(false);
    expect(
      (fencedSticky?.priorityFlags ?? 0) &
        (RUST_PRIORITY_FLAG_PINNED |
          RUST_PRIORITY_FLAG_UNREAD |
          RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE |
          RUST_PRIORITY_FLAG_REMOTE_DELEGATED),
    ).toBe(
      RUST_PRIORITY_FLAG_PINNED |
        RUST_PRIORITY_FLAG_UNREAD |
        RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE |
        RUST_PRIORITY_FLAG_REMOTE_DELEGATED,
    );
    expect(
      (fencedSticky?.priorityFlags ?? 0) &
        (RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_NEEDS_YOU | RUST_PRIORITY_FLAG_PROVIDER_WAIT | RUST_PRIORITY_FLAG_WOKE),
    ).toBe(0);

    // P2-1: summarizeCardsInMemoryFallback makes isRunning mutually exclusive with isNeedsYou and includes PROVIDER_WAIT
    const m = rustShellScopedMachineId("env-1", "env-1");
    const fallbackSummary = summarizeCardsInMemoryFallback([
      {
        machineId: m,
        threadId: "both-needs-and-running",
        projectId: "p1",
        parentThreadId: null,
        launcherKey: "env-1:root",
        isRoot: false,
        priorityFlags: RUST_PRIORITY_FLAG_NEEDS_YOU | RUST_PRIORITY_FLAG_RUNNING,
        title: "Needs + Running",
        status: "waiting",
        running: true,
        needsYou: true,
        archived: false,
        updatedAtMs: 1_000,
        cardSeq: 1,
      },
      {
        machineId: m,
        threadId: "provider-wait-only",
        projectId: "p1",
        parentThreadId: null,
        launcherKey: "env-1:root",
        isRoot: false,
        priorityFlags: RUST_PRIORITY_FLAG_PROVIDER_WAIT,
        title: "Provider Wait",
        status: "idle",
        running: false,
        needsYou: false,
        archived: false,
        updatedAtMs: 2_000,
        cardSeq: 2,
      },
    ]);
    expect(fallbackSummary.launchers).toEqual([
      {
        launcherKey: "env-1:root",
        totalCards: 2,
        runningCards: 1,
        needsYouCards: 1,
        unreadCards: 0,
        liftRunningCards: 1,
        latestUpdatedAtMs: 2_000,
      },
    ]);
  });
});
