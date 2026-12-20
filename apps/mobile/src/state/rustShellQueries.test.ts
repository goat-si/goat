import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId, ProjectId, ThreadId } from "@goat2/contracts";
import { encodeRemoteMachineThreadId } from "@goat2/client";
import { threadSearchMatchKey } from "@goat2/client-runtime/state/thread-search";
import { afterEach, describe, expect, it } from "vite-plus/test";

import { remoteMachineKey } from "../lib/fleetMachineKey";
import {
  createActiveRustShellStore,
  queryCardsInMemoryFallback,
  setActiveRustShellStore,
  summarizeCardsInMemoryFallback,
  type RustCardQueryCursor,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellKvEntry,
  type RustShellStoreNative,
} from "../persistence/rustShellStore";
import { clearConversationCache, setLaunchConversationCache, type ConversationCacheNative } from "../connection/conversation-cache";
import { clearActiveRustShellEnvironment } from "../connection/rust-shell-persistence";
import { rustShellScopedMachineId } from "../persistence/shell-cold-index";
import {
  applyRustShellMachineCountsToSummaries,
  buildThreadByKeyMap,
  computeRustScopeTotalRoots,
  countLoadedRustRootsInScope,
  queryRustLauncherChildrenPage,
  queryRustShellThreadPage,
  resolveRustCardShellKey,
  summarizeRustShellMachines,
  syncLiveShellThreadsToRustIndex,
} from "./rustShellQueries";
import { buildThreadListV2Items } from "../features/threads/threadListV2";
import { resolveLauncherChildCounts } from "../features/threads/threadListV2LaunchFold";

function makeFixtureCardsAndShells(total = 10_000, machineCount = 100): {
  readonly cards: Array<RustShellCardRecord>;
  readonly shells: Array<EnvironmentThreadShell>;
  readonly threadByKey: ReadonlyMap<string, EnvironmentThreadShell>;
} {
  const cards: Array<RustShellCardRecord> = [];
  const shells: Array<EnvironmentThreadShell> = [];

  for (let i = 0; i < total; i += 1) {
    const machineIdx = i % machineCount;
    const isRemote = machineIdx % 2 === 1;
    const envId = (isRemote ? "env-hub" : `env-${String(machineIdx).padStart(3, "0")}`) as EnvironmentId;
    const nodeId = isRemote ? `node-${String(machineIdx).padStart(3, "0")}` : String(envId);
    const scopedMachineId = rustShellScopedMachineId(String(envId), nodeId);
    const rawThreadId = `thr-${String(i).padStart(5, "0")}`;
    const rawProjectId = `proj-${String(i % 10).padStart(2, "0")}`;
    const archived = Math.floor(i / 100) % 20 === 19;
    const needsYou = !archived && Math.floor(i / 100) % 20 === 0;
    const running = !archived && i % 7 === 0;
    const updatedAtMs = 1_700_000_000_000 + i * 1_000;
    const title = i % 50 === 0 ? `Deploy hotfix #${i}` : `Routine task #${i}`;

    const record: RustShellCardRecord = {
      machineId: scopedMachineId,
      threadId: rawThreadId,
      projectId: rawProjectId,
      parentThreadId: null,
      title,
      status: running ? "running" : needsYou ? "waiting" : "idle",
      running,
      needsYou,
      archived,
      updatedAtMs,
      cardSeq: i + 1,
    };
    cards.push(record);

    const uiThreadId = (
      isRemote ? encodeRemoteMachineThreadId(nodeId, rawThreadId) : rawThreadId
    ) as ThreadId;
    const uiProjectId = (
      isRemote ? encodeRemoteMachineThreadId(nodeId, rawProjectId) : rawProjectId
    ) as ProjectId;
    const iso = new Date(updatedAtMs).toISOString();
    const shell = {
      environmentId: envId,
      id: uiThreadId,
      projectId: uiProjectId,
      title,
      createdAt: iso,
      updatedAt: iso,
      archivedAt: archived ? iso : null,
      pinnedAt: null,
      settledOverride: null,
      snoozedUntil: null,
      activeOrderKey: null,
      hasPendingApprovals: needsYou,
      hasPendingUserInput: false,
      pendingApprovals: [],
      pendingUserInputs: [],
      pendingBackgroundTasks: [],
      pendingSubagentRequest: null,
      latestRun: running ? { status: "running" } : null,
      latestUserMessageAt: iso,
      latestUserAuthoredMessageAt: iso,
      lastVisitedAt: iso,
      notificationCompletedAt: null,
      markedUnreadCompletionAt: null,
      lineage: { relationshipToParent: null },
      source: isRemote ? { remoteMachine: { nodeId, name: `Node ${machineIdx}` } } : {},
      runtime: {},
    } as unknown as EnvironmentThreadShell;

    shells.push(shell);
  }
  return { cards, shells, threadByKey: buildThreadByKeyMap(shells) };
}

function createFakeQueryStore(
  initialCards: ReadonlyArray<RustShellCardRecord>,
  options?: { readonly legacyV2?: boolean },
) {
  const cardMap = new Map<string, RustShellCardRecord>(
    initialCards.map((c) => [`${c.machineId}\0${c.threadId}`, c]),
  );
  const kvMap = new Map<string, RustShellKvEntry>();
  const stats = { queryCalls: 0, summaryCalls: 0, getCardsCalls: 0, upsertCalls: 0, deleteCalls: 0 };
  const native: RustShellStoreNative = {
    start: async () => ({ phase: "active" }),
    getKv: async (key: string) => kvMap.get(key) ?? null,
    getKvBatch: async (keys: ReadonlyArray<string>) =>
      keys.flatMap((k) => {
        const entry = kvMap.get(k);
        return entry !== undefined ? [entry] : [];
      }),
    listKvPrefix: async (prefix: string) =>
      [...kvMap.values()].filter((e) => e.key.startsWith(prefix)),
    putKv: async (
      key: string,
      value: string,
      version: number,
      updatedAtMs: number,
      expiresAtMs: number | null,
    ) => {
      kvMap.set(key, { key, value, version, updatedAtMs, expiresAtMs });
      return { status: "saved" as const };
    },
    deleteKv: async (key: string) => {
      kvMap.delete(key);
      return { status: "saved" as const };
    },
    pruneExpiredKv: async () => ({ status: "saved" as const }),
    clearKvPrefix: async (prefix: string) => {
      for (const k of [...kvMap.keys()]) if (k.startsWith(prefix)) kvMap.delete(k);
      return { status: "saved" as const };
    },
    clearAllKv: async () => {
      kvMap.clear();
      return { status: "saved" as const };
    },
    upsertShellCards: async (incoming: ReadonlyArray<RustShellCardRecord>) => {
      stats.upsertCalls += 1;
      for (const c of incoming) cardMap.set(`${c.machineId}\0${c.threadId}`, c);
      return { status: "saved" as const };
    },
    deleteShellCards: async (keys: ReadonlyArray<RustShellCardKey>) => {
      stats.deleteCalls += 1;
      for (const k of keys) cardMap.delete(`${k.machineId}\0${k.threadId}`);
      return { status: "saved" as const };
    },
    syncShellDelta: async (
      upserts: ReadonlyArray<RustShellCardRecord>,
      deletes: ReadonlyArray<RustShellCardKey>,
      kvPuts: ReadonlyArray<RustShellKvEntry>,
      kvDeletes: ReadonlyArray<string>,
    ) => {
      if (upserts.length > 0) stats.upsertCalls += 1;
      if (deletes.length > 0) stats.deleteCalls += 1;
      for (const c of upserts) cardMap.set(`${c.machineId}\0${c.threadId}`, c);
      for (const k of deletes) cardMap.delete(`${k.machineId}\0${k.threadId}`);
      for (const e of kvPuts) kvMap.set(e.key, e);
      for (const k of kvDeletes) kvMap.delete(k);
      return { status: "saved" as const };
    },
    clearShellMachine: async (machineId: string) => {
      for (const [k, c] of [...cardMap.entries()]) if (c.machineId === machineId) cardMap.delete(k);
      return { status: "saved" as const };
    },
    clearAllShellCards: async () => {
      cardMap.clear();
      return { status: "saved" as const };
    },
    queryShellCards: async (
      filter: Parameters<RustShellStoreNative["queryShellCards"]>[0],
      cursor: RustCardQueryCursor | null,
      limit: number,
    ) => {
      stats.queryCalls += 1;
      if (options?.legacyV2) {
        // Legacy v2 native binary ignores v3 filter fields (`rootOnly`, `priorityOnly`, `launcherKey`).
        const { rootOnly: _r, priorityOnly: _p, launcherKey: _l, ...legacyFilter } = filter;
        return queryCardsInMemoryFallback([...cardMap.values()], legacyFilter, cursor, limit);
      }
      return queryCardsInMemoryFallback([...cardMap.values()], filter, cursor, limit);
    },
    ...(options?.legacyV2
      ? {}
      : {
          getShellCards: async (keys: ReadonlyArray<RustShellCardKey>) => {
            stats.getCardsCalls += 1;
            const found: Array<RustShellCardRecord> = [];
            for (const key of keys) {
              const rec = cardMap.get(`${key.machineId}\0${key.threadId}`);
              if (rec !== undefined) found.push(rec);
            }
            return found;
          },
        }),
    shellSummary: async () => {
      stats.summaryCalls += 1;
      const full = summarizeCardsInMemoryFallback([...cardMap.values()]);
      if (options?.legacyV2) {
        return {
          totalCards: full.totalCards,
          archivedCards: full.archivedCards,
          totalRunning: full.totalRunning,
          totalNeedsYou: full.totalNeedsYou,
          machines: full.machines.map(({ rootCards: _rc, ...m }) => m),
        };
      }
      return full;
    },
    trimMemory: async () => ({
      ran: true,
      closedReaders: 1,
      vacuumedPages: 0,
      walBytesBefore: 0,
      walBytesAfter: 0,
    }),
  };
  return { store: createActiveRustShellStore(native), stats, cardMap };
}

describe("rustShellQueries & threadListV2 Rust CardIndexes integration", () => {
  afterEach(() => {
    setActiveRustShellStore(null);
  });

  it("executes 10,000-card search, machine/project filter, >256 cursor paging, multi-project continuation, content-only hits, priority holds, and O(machines) summary with 0 iterations over full JS thread arrays", async () => {
    const { cards, shells, threadByKey } = makeFixtureCardsAndShells(10_000, 100);
    const { store, stats } = createFakeQueryStore(cards);
    setActiveRustShellStore(store);

    // 1. O(page) machine-filtered paged query (remote machine #1 via hub).
    const remoteMachineUiId = remoteMachineKey("env-hub" as EnvironmentId, "node-001");
    const page1 = await queryRustShellThreadPage(store, {
      environmentId: remoteMachineUiId,
      searchQuery: "",
      limit: 25,
      threadByKey,
    });
    // 25 recency rows + supplemental active (`needsYou` / `running`) rows for this machine (strictly O(page + active)).
    expect(page1.pageThreads.length).toBeGreaterThanOrEqual(25);
    expect(page1.pageThreads.length).toBeLessThan(100);
    expect(page1.hasMore).toBe(true);
    expect(page1.nextCursor).not.toBeNull();

    // 2. P1 #15: Limits > 256 chain cursors cleanly without silently truncating at 256!
    const largePage = await queryRustShellThreadPage(store, {
      environmentId: null,
      searchQuery: "",
      limit: 400,
      threadByKey,
    });
    expect(largePage.pageThreads.length).toBeGreaterThanOrEqual(400);
    expect(largePage.hasMore).toBe(true);
    expect(largePage.nextCursor).not.toBeNull();

    // 3. P1 #15: Multi-project queries return a deterministic nextCursor with non-overlapping page 2!
    const multiRefs = [
      { environmentId: "env-000" as EnvironmentId, projectId: "proj-00" as ProjectId },
      { environmentId: "env-002" as EnvironmentId, projectId: "proj-02" as ProjectId },
    ];
    const multi1 = await queryRustShellThreadPage(store, {
      environmentId: null,
      projectRefs: multiRefs,
      searchQuery: "Routine",
      limit: 5,
      threadByKey,
    });
    expect(multi1.pageThreads.length).toBe(5);
    expect(multi1.hasMore).toBe(true);
    expect(multi1.nextCursor).not.toBeNull();
    const multi2 = await queryRustShellThreadPage(store, {
      environmentId: null,
      projectRefs: multiRefs,
      searchQuery: "Routine",
      cursor: multi1.nextCursor,
      limit: 5,
      threadByKey,
    });
    expect(multi2.pageThreads.length).toBe(5);
    const multi1Keys = new Set(multi1.pageThreads.map((t) => `${t.environmentId}:${t.id}`));
    expect(multi2.pageThreads.every((t) => !multi1Keys.has(`${t.environmentId}:${t.id}`))).toBe(true);

    // 4. P1 #17: Disjoint machine + single-project filter returns 0 rows (never mixes machine A + project B).
    const disjoint = await queryRustShellThreadPage(store, {
      environmentId: "env-000" as EnvironmentId,
      projectRefs: [{ environmentId: "env-002" as EnvironmentId, projectId: "proj-02" as ProjectId }],
      searchQuery: "Routine",
      limit: 25,
      threadByKey,
    });
    expect(disjoint.pageThreads.length).toBe(0);

    // 5. P1 #16 + P1 #18 + 0 full-array touches: trapped Proxy throws on any O(N) array access!
    const searchPage = await queryRustShellThreadPage(store, {
      environmentId: null,
      searchQuery: "Deploy hotfix",
      limit: 50,
      threadByKey,
    });
    expect(searchPage.pageThreads.length).toBe(50);

    let fullArrayTouches = 0;
    const trappedThreads = new Proxy([] as ReadonlyArray<EnvironmentThreadShell>, {
      get(_target, prop) {
        fullArrayTouches += 1;
        throw new Error(`Unexpected O(N) full-array access on prop "${String(prop)}"`);
      },
    });

    // Content-only message hit (not in title matches) MUST appear via canonical threadSearchMatchKey!
    const contentOnlyShell = shells[1]!; // "Routine task #1"
    const contentOnlyKey = threadSearchMatchKey({
      environmentId: contentOnlyShell.environmentId,
      threadId: contentOnlyShell.id,
    });
    const searchLayout = buildThreadListV2Items({
      threads: trappedThreads,
      rustCardQuery: searchPage,
      threadByKey,
      environmentId: null,
      searchQuery: "Deploy hotfix",
      matchedThreadKeys: new Set([contentOnlyKey]),
      now: "2026-12-18T12:00:00.000Z",
    });
    expect(fullArrayTouches).toBe(0);
    expect(searchLayout.items.length).toBe(51);
    expect(searchLayout.contentOnlyThreadKeys.has(contentOnlyKey)).toBe(true);

    // P1 #18: Priority hold outside the chronological page is preserved without scanning full array!
    const oldHeld = shells[1]!;
    const oldHeldColonKey = `${oldHeld.environmentId}:${oldHeld.id}`;
    const browseLayout = buildThreadListV2Items({
      threads: trappedThreads,
      rustCardQuery: page1,
      threadByKey,
      environmentId: remoteMachineUiId,
      searchQuery: "",
      priorityHolds: new Map([[oldHeldColonKey, oldHeld.settledOverride]]),
      now: "2026-12-18T12:00:00.000Z",
    });
    expect(fullArrayTouches).toBe(0);
    expect(browseLayout.priorityThreads?.some((t) => `${t.environmentId}:${t.id}` === oldHeldColonKey)).toBe(true);

    // 6. P1 #21: Authoritative Rust 0 count is NEVER overwritten by stale nonzero hot-shell snapshot!
    const summaryCallsBefore = stats.summaryCalls;
    const summary = await summarizeRustShellMachines(store);
    expect(stats.summaryCalls - summaryCallsBefore).toBe(1);
    expect(summary.byMachine.size).toBe(100);
    const zeroMachineSummary = {
      ...summary,
      byMachine: new Map([
        ...summary.byMachine,
        [
          "env-zero",
          {
            machineId: "env-zero",
            totalCards: 3,
            archivedCards: 0,
            runningCards: 0,
            needsYouCards: 0,
            latestUpdatedAtMs: 1_700_000_000_000,
          },
        ],
      ]),
    };
    const withRust = applyRustShellMachineCountsToSummaries(
      [
        {
          environmentId: "env-zero" as EnvironmentId,
          label: "Zero",
          status: "offline" as const,
          waitingCount: 0,
          runningCount: 0,
          hostCounted: false,
        },
      ],
      { liveMachineIds: new Set(), rustMachineCounts: zeroMachineSummary },
    );
    expect(withRust[0]?.waitingCount).toBe(0);
    expect(withRust[0]?.runningCount).toBe(0);
    expect(zeroMachineSummary.byMachine.has("env-zero")).toBe(true);
  });

  it("re-syncs live threads after explicit machine clear and preserves cross-scope launched children in Rust paged mode", async () => {
    const { shells } = makeFixtureCardsAndShells(12, 4);
    const { store, stats } = createFakeQueryStore([]);
    setActiveRustShellStore(store);

    expect(await syncLiveShellThreadsToRustIndex(store, shells)).toBe(true);
    const upsertsInitial = stats.upsertCalls;
    expect(upsertsInitial).toBeGreaterThanOrEqual(1);
    // Explicit clear increments clearRevision so live threads re-sync instead of thinking they're cached.
    await store.cardSync.clearMachine("env-000");
    expect(await syncLiveShellThreadsToRustIndex(store, shells)).toBe(true);
    expect(stats.upsertCalls).toBeGreaterThan(upsertsInitial);

    // Cross-scope launched child on another machine stays folded under coordinator in single-machine Rust page.
    const coordinator = shells[0]!;
    const remoteChild: EnvironmentThreadShell = {
      ...shells[2]!,
      environmentId: "env-002" as EnvironmentId,
      id: "thr-remote-child" as ThreadId,
      title: "Remote launched child",
      hasPendingApprovals: true,
      source: {
        ...shells[2]!.source,
        launchedBy: {
          kind: "launch",
          environmentId: coordinator.environmentId,
          threadId: coordinator.id,
          environmentLabel: null,
          threadTitle: null,
          via: "thread_launch",
        },
      },
    };
    const allShells = [coordinator, remoteChild];
    const layout = buildThreadListV2Items({
      threads: allShells,
      threadByKey: buildThreadByKeyMap(allShells),
      rustCardQuery: {
        pageThreads: [coordinator],
        cards: [],
        nextCursor: null,
        hasMore: false,
        scopeFiltered: true,
        searchFiltered: false,
        ordered: true,
      },
      environmentId: coordinator.environmentId,
      searchQuery: "",
      now: "2026-12-18T12:00:00.000Z",
    });
    // Coordinator must stay listed and receive the remote launched child's approval lift!
    expect(layout.items.some((item) => item.thread.id === coordinator.id && item.lift === "approval")).toBe(true);
  });

  it("syncs live UI threads incrementally into Rust independently of baseline throttling and keeps JS fallback when native store is absent", async () => {
    const { shells } = makeFixtureCardsAndShells(20, 4);
    const { store, stats } = createFakeQueryStore([]);
    setActiveRustShellStore(store);

    const revBefore = store.getRevision();
    expect(await syncLiveShellThreadsToRustIndex(store, shells)).toBe(true);
    expect(stats.upsertCalls).toBeGreaterThanOrEqual(1);
    expect(store.getRevision()).toBeGreaterThan(revBefore);
    const upsertsAfterFirst = stats.upsertCalls;
    // Unchanged shells cost 0 Rust writes!
    expect(await syncLiveShellThreadsToRustIndex(store, shells)).toBe(false);
    expect(stats.upsertCalls).toBe(upsertsAfterFirst);
    // Removing one shell deletes only that 1 card!
    expect(await syncLiveShellThreadsToRustIndex(store, shells.slice(1))).toBe(true);
    expect(stats.deleteCalls).toBe(1);
    expect(resolveRustCardShellKey({ machineId: JSON.stringify(["env-000", "env-000"]), threadId: "t1" })).toBe(
      JSON.stringify(["env-000", "t1"]),
    );

    // Native absent (unit-test fallback).
    setActiveRustShellStore(null);
    const layout = buildThreadListV2Items({
      threads: shells,
      rustCardQuery: null,
      environmentId: null,
      searchQuery: "Deploy hotfix",
      now: "2026-12-18T12:00:00.000Z",
    });
    expect(layout.items.length).toBe(1);
    expect(layout.items[0]?.thread.title).toBe("Deploy hotfix #0");
  });

  it("removes live-only local & remote cards on clearActiveRustShellEnvironment, promotes older exact matches, keeps older priority rows, and leaks zero active cards on disjoint scopes", async () => {
    const { shells } = makeFixtureCardsAndShells(80, 4);
    const { store, cardMap } = createFakeQueryStore([]);
    setActiveRustShellStore(store);

    // 1. Live-only remote (`env-hub` hosting `node-001`/`node-003`) & local (`env-000`) cards must ALL clear.
    await syncLiveShellThreadsToRustIndex(store, shells);
    expect([...cardMap.values()].some((c) => c.machineId.includes("env-hub"))).toBe(true);
    await clearActiveRustShellEnvironment("env-hub");
    expect([...cardMap.values()].some((c) => c.machineId.includes("env-hub"))).toBe(false);

    // Second live insert + second clear on `env-000` leaves zero surviving local cards.
    const localOnly = shells.filter((s) => String(s.environmentId) === "env-000");
    await clearActiveRustShellEnvironment("env-000");
    expect([...cardMap.values()].some((c) => c.machineId.includes("env-000"))).toBe(false);
    await syncLiveShellThreadsToRustIndex(store, localOnly);
    expect([...cardMap.values()].some((c) => c.machineId.includes("env-000"))).toBe(true);
    await clearActiveRustShellEnvironment("env-000");
    expect([...cardMap.values()].some((c) => c.machineId.includes("env-000"))).toBe(false);

    // 2. Older exact search match + older priority row + disjoint machine/project active leakage check.
    const olderExact: EnvironmentThreadShell = {
      ...shells[0]!,
      environmentId: "env-000" as EnvironmentId,
      id: "thr-exact-old" as ThreadId,
      projectId: "proj-00" as ProjectId,
      title: "Release blocker",
      updatedAt: "2025-01-01T00:00:00.000Z",
      latestUserMessageAt: "2025-01-01T00:00:00.000Z",
      createdAt: "2025-01-01T00:00:00.000Z",
      hasPendingApprovals: true,
    };
    const newerMatches: Array<EnvironmentThreadShell> = Array.from({ length: 65 }, (_, idx) => ({
      ...shells[0]!,
      environmentId: "env-000" as EnvironmentId,
      id: `thr-newer-${String(idx).padStart(3, "0")}` as ThreadId,
      projectId: "proj-00" as ProjectId,
      title: `Release blocker followup #${idx}`,
      updatedAt: new Date(1_750_000_000_000 + idx * 1_000).toISOString(),
      latestUserMessageAt: new Date(1_750_000_000_000 + idx * 1_000).toISOString(),
      createdAt: new Date(1_750_000_000_000 + idx * 1_000).toISOString(),
      hasPendingApprovals: false,
      hasPendingUserInput: false,
      latestRun: null,
    }));
    const searchSet = [olderExact, ...newerMatches];
    const searchByKey = buildThreadByKeyMap(searchSet);
    await syncLiveShellThreadsToRustIndex(store, searchSet);

    // Search page of 60 must include older exact match first!
    const searchPage = await queryRustShellThreadPage(store, {
      environmentId: "env-000" as EnvironmentId,
      searchQuery: "release blocker",
      limit: 60,
      threadByKey: searchByKey,
    });
    expect(searchPage.pageThreads.length).toBe(60);
    expect(searchPage.pageThreads[0]?.id).toBe("thr-exact-old");
    expect(searchPage.hasMore).toBe(true);

    // Non-search browse page of 60 must still include older `needsYou` priority row via partial index!
    const browsePage = await queryRustShellThreadPage(store, {
      environmentId: "env-000" as EnvironmentId,
      searchQuery: "",
      limit: 60,
      threadByKey: searchByKey,
    });
    expect(browsePage.pageThreads.some((t) => t.id === "thr-exact-old")).toBe(true);

    // Disjoint machine (`env-000`) + project (`env-002:proj-02`) must return strictly 0 cards (no active leakage!).
    const disjointPage = await queryRustShellThreadPage(store, {
      environmentId: "env-000" as EnvironmentId,
      projectRefs: [{ environmentId: "env-002" as EnvironmentId, projectId: "proj-02" as ProjectId }],
      searchQuery: "",
      limit: 60,
      threadByKey: searchByKey,
    });
    expect(disjointPage.pageThreads.length).toBe(0);
    expect(disjointPage.cards.length).toBe(0);

    // 3. P1 #8 + P2 #1: Multi-project search preserves older exact match on page 1 AND limit=1 / 257-card chunking stays duplicate-free!
    const projAExact: EnvironmentThreadShell = {
      ...shells[0]!,
      environmentId: "env-000" as EnvironmentId,
      id: "thr-mp-exact" as ThreadId,
      projectId: "proj-A" as ProjectId,
      title: "Incident alpha",
      updatedAt: "2024-01-01T00:00:00.000Z",
      latestUserMessageAt: "2024-01-01T00:00:00.000Z",
      createdAt: "2024-01-01T00:00:00.000Z",
    };
    const mpSubstrings: Array<EnvironmentThreadShell> = Array.from({ length: 60 }, (_, idx) => ({
      ...shells[0]!,
      environmentId: (idx % 2 === 0 ? "env-000" : "env-002") as EnvironmentId,
      id: `thr-mp-sub-${String(idx).padStart(3, "0")}` as ThreadId,
      projectId: (idx % 2 === 0 ? "proj-A" : "proj-B") as ProjectId,
      title: `Incident alpha followup #${idx}`,
      updatedAt: new Date(1_760_000_000_000 + idx * 1_000).toISOString(),
      latestUserMessageAt: new Date(1_760_000_000_000 + idx * 1_000).toISOString(),
      createdAt: new Date(1_760_000_000_000 + idx * 1_000).toISOString(),
    }));
    const mpAll = [projAExact, ...mpSubstrings];
    const mpByKey = buildThreadByKeyMap(mpAll);
    const { store: mpStore } = createFakeQueryStore([]);
    setActiveRustShellStore(mpStore);
    await syncLiveShellThreadsToRustIndex(mpStore, mpAll);

    const mpRefs = [
      { environmentId: "env-000" as EnvironmentId, projectId: "proj-A" as ProjectId },
      { environmentId: "env-002" as EnvironmentId, projectId: "proj-B" as ProjectId },
    ];
    const mpPage1 = await queryRustShellThreadPage(mpStore, {
      environmentId: null,
      projectRefs: mpRefs,
      searchQuery: "incident alpha",
      limit: 60,
      threadByKey: mpByKey,
    });
    expect(mpPage1.pageThreads.length).toBe(60);
    expect(mpPage1.pageThreads[0]?.id).toBe("thr-mp-exact");
    expect(mpPage1.hasMore).toBe(true);
    expect(mpPage1.nextCursor).not.toBeNull();
    const mpPage2 = await queryRustShellThreadPage(mpStore, {
      environmentId: null,
      projectRefs: mpRefs,
      searchQuery: "incident alpha",
      cursor: mpPage1.nextCursor,
      limit: 60,
      threadByKey: mpByKey,
    });
    expect(mpPage2.pageThreads.length).toBe(1);
    expect(mpPage2.hasMore).toBe(false);
    const mpUniqueIds = new Set([...mpPage1.pageThreads, ...mpPage2.pageThreads].map((t) => String(t.id)));
    expect(mpUniqueIds.size).toBe(61);

    // 4. P1 #7: Delayed multi-env live sync must NOT resurrect cards cleared on env-2 while env-1 was in flight!
    let releaseEnv1!: () => void;
    let markEnv1Started!: () => void;
    const env1Started = new Promise<void>((r) => { markEnv1Started = r; });
    let delayedOnce = true;
    const { store: raceStore, cardMap: raceCards } = createFakeQueryStore([]);
    const origSync = raceStore.native.syncShellDelta;
    const wrappedNative: RustShellStoreNative = {
      ...raceStore.native,
      syncShellDelta: async (up, del, kp, kd, ess) => {
        if (delayedOnce && up.some((c) => c.machineId.includes("env-000"))) {
          delayedOnce = false;
          markEnv1Started();
          await new Promise<void>((r) => { releaseEnv1 = r; });
        }
        return origSync(up, del, kp, kd, ess);
      },
    };
    const raceActive = createActiveRustShellStore(wrappedNative);
    setActiveRustShellStore(raceActive);
    const env1Shell = shells.find((s) => String(s.environmentId) === "env-000")!;
    const env2Shell = shells.find((s) => String(s.environmentId) === "env-002")!;
    const inFlightSync = syncLiveShellThreadsToRustIndex(raceActive, [env1Shell, env2Shell]);
    await env1Started;
    await clearActiveRustShellEnvironment("env-002");
    releaseEnv1();
    expect(await inFlightSync).toBe(false);
    expect([...raceCards.values()].some((c) => c.machineId.includes("env-002"))).toBe(false);

    // 5. P1 #4: Queued live sync submitted before clear AND live upsert queued behind in-flight clear
    //    must BOTH abort without reinserting cleared cards!
    let releaseFirstSync!: () => void;
    let markFirstStarted!: () => void;
    const firstStarted = new Promise<void>((r) => { markFirstStarted = r; });
    let holdFirst = true;
    const { store: qStore, cardMap: qCards } = createFakeQueryStore([]);
    const origQSync = qStore.native.syncShellDelta;
    const qWrapped: RustShellStoreNative = {
      ...qStore.native,
      syncShellDelta: async (up, del, kp, kd, ess) => {
        if (holdFirst && up.length > 0) {
          holdFirst = false;
          markFirstStarted();
          await new Promise<void>((r) => { releaseFirstSync = r; });
        }
        return origQSync(up, del, kp, kd, ess);
      },
    };
    const qActive = createActiveRustShellStore(qWrapped);
    setActiveRustShellStore(qActive);
    const sync1 = syncLiveShellThreadsToRustIndex(qActive, [env1Shell]);
    const sync2QueuedBeforeClear = syncLiveShellThreadsToRustIndex(qActive, [env1Shell, env2Shell]);
    await firstStarted;
    const clearP = clearActiveRustShellEnvironment("env-000");
    // Submit a third sync while `clearP` is in flight on `env-000`: must also abort!
    const sync3DuringClear = syncLiveShellThreadsToRustIndex(qActive, [env1Shell]);
    releaseFirstSync();
    await Promise.all([sync1, sync2QueuedBeforeClear, clearP, sync3DuringClear]);
    expect([...qCards.values()].some((c) => c.machineId.includes("env-000"))).toBe(false);

    // 6. P2 #2: Multi-page browse does not duplicate page-1 supplemental priority rows on page 2.
    const browse61 = [olderExact, ...newerMatches.slice(0, 60)];
    const browse61ByKey = buildThreadByKeyMap(browse61);
    const { store: bStore } = createFakeQueryStore([]);
    setActiveRustShellStore(bStore);
    await syncLiveShellThreadsToRustIndex(bStore, browse61);
    const bp1 = await queryRustShellThreadPage(bStore, {
      environmentId: "env-000" as EnvironmentId,
      searchQuery: "",
      limit: 60,
      threadByKey: browse61ByKey,
    });
    expect(bp1.pageThreads.length).toBe(61);
    expect(bp1.hasMore).toBe(true);
    const bp2 = await queryRustShellThreadPage(bStore, {
      environmentId: "env-000" as EnvironmentId,
      searchQuery: "",
      cursor: bp1.nextCursor,
      limit: 60,
      threadByKey: browse61ByKey,
    });
    expect(bp2.pageThreads.length).toBe(0);
    expect(bp1.pageThreads.length + bp2.pageThreads.length).toBe(61);

    // 7. P1 #3: Global clear barrier blocks concurrent remote live sync between `clearAllShellCards` and `clearKvPrefix` (zero orphaned remote cards!).
    let releaseClearPrefix!: () => void;
    let markClearCardsDone!: () => void;
    const clearCardsDone = new Promise<void>((r) => { markClearCardsDone = r; });
    const { store: gStore, cardMap: gCards } = createFakeQueryStore([]);
    const origClearPrefix = gStore.native.clearKvPrefix;
    const gNative: RustShellStoreNative = {
      ...gStore.native,
      clearKvPrefix: async (prefix, ess) => {
        markClearCardsDone();
        await new Promise<void>((r) => { releaseClearPrefix = r; });
        return origClearPrefix(prefix, ess);
      },
    };
    const gActive = createActiveRustShellStore(gNative);
    setActiveRustShellStore(gActive);
    const remoteShell = shells.find((s) => String(s.environmentId) === "env-hub")!;
    const clearAllP = gActive.cardSync.clearAll(true);
    await clearCardsDone;
    const midClearSync = syncLiveShellThreadsToRustIndex(gActive, [remoteShell]);
    releaseClearPrefix();
    await Promise.all([clearAllP, midClearSync]);
    expect(gCards.size).toBe(0);

    // 8. P2 #3: Clearing env-A preserves live tracking for env-B so submitting `[]` removes env-B's card!
    const { store: isoStore, cardMap: isoCards } = createFakeQueryStore([]);
    setActiveRustShellStore(isoStore);
    await syncLiveShellThreadsToRustIndex(isoStore, [env1Shell, env2Shell]);
    expect(isoCards.size).toBe(2);
    await clearActiveRustShellEnvironment("env-000");
    expect(isoCards.size).toBe(1);
    expect(await syncLiveShellThreadsToRustIndex(isoStore, [])).toBe(true);
    expect(isoCards.size).toBe(0);

    // 9. P2 #1: Browse pagination with > 512 priority rows returns all 513 unique priority rows (0 dropped!).
    const priority513: Array<EnvironmentThreadShell> = Array.from({ length: 513 }, (_, idx) => ({
      ...shells[0]!,
      environmentId: "env-000" as EnvironmentId,
      id: `thr-pri-${String(idx).padStart(4, "0")}` as ThreadId,
      projectId: "proj-00" as ProjectId,
      title: `Priority #${idx}`,
      updatedAt: new Date(1_700_000_000_000 + idx * 1_000).toISOString(),
      latestUserMessageAt: new Date(1_700_000_000_000 + idx * 1_000).toISOString(),
      createdAt: new Date(1_700_000_000_000 + idx * 1_000).toISOString(),
      hasPendingApprovals: true,
    }));
    const priByKey = buildThreadByKeyMap(priority513);
    const { store: priStore } = createFakeQueryStore([]);
    setActiveRustShellStore(priStore);
    await syncLiveShellThreadsToRustIndex(priStore, priority513);
    const seenPri = new Set<string>();
    let cur: RustCardQueryCursor | null = null;
    for (let guard = 0; guard < 15; guard += 1) {
      const pg = await queryRustShellThreadPage(priStore, {
        environmentId: "env-000" as EnvironmentId,
        searchQuery: "",
        cursor: cur,
        limit: 60,
        threadByKey: priByKey,
      });
      for (const t of pg.pageThreads) seenPri.add(String(t.id));
      if (!pg.hasMore || pg.nextCursor === null) break;
      cur = pg.nextCursor;
    }
    expect(seenPri.size).toBe(513);

    // 10. P1 #3: Store lazily activated MID-`clearConversationCache({ type: "all" })` inherits module global-clear barrier (0 orphaned remote cards!).
    setLaunchConversationCache(null);
    setActiveRustShellStore(null);
    let releaseColdPrefix!: () => void;
    let markColdCardsDone!: () => void;
    const coldCardsDone = new Promise<void>((r) => { markColdCardsDone = r; });
    const { store: coldTemplate, cardMap: coldCards } = createFakeQueryStore([]);
    const origColdPrefix = coldTemplate.native.clearKvPrefix;
    const coldUnified: ConversationCacheNative & RustShellStoreNative = {
      ...coldTemplate.native,
      loadBaseline: async () => null,
      saveBaseline: async () => ({ status: "saved" as const }),
      removeScopes: async () => undefined,
      listScopes: async () => [],
      clear: async () => undefined,
      clearKvPrefix: async (prefix, ess) => {
        if (prefix === "goat2:shell-") {
          markColdCardsDone();
          await new Promise<void>((r) => { releaseColdPrefix = r; });
        }
        return origColdPrefix(prefix, ess);
      },
    };
    const clearColdP = clearConversationCache({ type: "all" }, async () => coldUnified);
    await coldCardsDone;
    // Lazily activate brand-new store mid-global-clear and attempt remote live card insert:
    const midActivatedStore = createActiveRustShellStore(coldUnified);
    setActiveRustShellStore(midActivatedStore);
    const midRemoteSync = syncLiveShellThreadsToRustIndex(midActivatedStore, [remoteShell]);
    releaseColdPrefix();
    await Promise.all([clearColdP, midRemoteSync]);
    expect(coldCards.size).toBe(0);

    // 11. Round 7 P2 #1: Interrupted unrelated-environment sync keeps committed env-B card tracked!
    let releaseEnvB!: () => void;
    let markEnvBStarted!: () => void;
    const envBStarted = new Promise<void>((r) => { markEnvBStarted = r; });
    let holdEnvBOnce = true;
    const { store: intrStore, cardMap: intrCards } = createFakeQueryStore([]);
    const origIntrSync = intrStore.native.syncShellDelta;
    const intrNative: RustShellStoreNative = {
      ...intrStore.native,
      syncShellDelta: async (up, del, kp, kd, ess) => {
        if (holdEnvBOnce && up.some((c) => c.machineId.includes("env-002"))) {
          holdEnvBOnce = false;
          markEnvBStarted();
          await new Promise<void>((r) => { releaseEnvB = r; });
        }
        return origIntrSync(up, del, kp, kd, ess);
      },
    };
    const intrActive = createActiveRustShellStore(intrNative);
    setActiveRustShellStore(intrActive);
    const intrSyncP = syncLiveShellThreadsToRustIndex(intrActive, [env2Shell, env1Shell]);
    await envBStarted;
    // Clear unrelated env-000 while env-002's first insertion is committing!
    await clearActiveRustShellEnvironment("env-000");
    releaseEnvB();
    await intrSyncP;
    expect([...intrCards.values()].some((c) => c.machineId.includes("env-002"))).toBe(true);
    // Submitting `[]` must still see env-002 tracked and delete its card!
    expect(await syncLiveShellThreadsToRustIndex(intrActive, [])).toBe(true);
    expect(intrCards.size).toBe(0);
  });

  it("scale regression (18 machines, GOAT2GOAT with 1,000 local+cross-machine children): isolates Page 1 roots, zero priority/ancestor omissions, exact launcher counts without double-counting, lazy 25-row active-first expansion, exact remaining root counts, and v2 fallback", async () => {
    const NOW = "2026-12-18T12:00:00.000Z";
    const NOW_MS = Date.parse(NOW);
    const makeScaleShell = (overrides: {
      readonly envId: string;
      readonly nodeId?: string;
      readonly id: string;
      readonly projectId?: string;
      readonly title: string;
      readonly updatedAtMs: number;
      readonly hasPendingApprovals?: boolean;
      readonly runtimeStatus?: string;
      readonly latestRun?: Record<string, unknown> | null;
      readonly pinnedAt?: string | null;
      readonly settledOverride?: "active" | "settled" | null;
      readonly snoozedUntil?: string | null;
      readonly wokeAt?: string | null;
      readonly lastVisitedAt?: string | null;
      readonly markedUnreadCompletionAt?: string | null;
      readonly providerWait?: Record<string, unknown> | null;
      readonly launchedBy?: {
        readonly environmentId: string | null;
        readonly threadId: string;
        readonly via?: "thread_launch" | "delegate_task";
      };
    }): EnvironmentThreadShell => {
      const iso = new Date(overrides.updatedAtMs).toISOString();
      const uiId = overrides.nodeId
        ? encodeRemoteMachineThreadId(overrides.nodeId, overrides.id)
        : overrides.id;
      const rawProj = overrides.projectId ?? "proj-main";
      const uiProj = overrides.nodeId
        ? encodeRemoteMachineThreadId(overrides.nodeId, rawProj)
        : rawProj;
      return {
        environmentId: overrides.envId as EnvironmentId,
        id: uiId as ThreadId,
        projectId: uiProj as ProjectId,
        title: overrides.title,
        createdAt: iso,
        updatedAt: iso,
        archivedAt: null,
        pinnedAt: overrides.pinnedAt ?? null,
        settledOverride: overrides.settledOverride ?? null,
        snoozedUntil: overrides.snoozedUntil ?? null,
        snoozedAt: null,
        wokeAt: overrides.wokeAt ?? null,
        activeOrderKey: null,
        hasPendingApprovals: overrides.hasPendingApprovals ?? false,
        hasPendingUserInput: false,
        pendingApprovals: [],
        pendingUserInputs: [],
        pendingBackgroundTasks: [],
        pendingSubagentRequest: null,
        latestRun:
          overrides.latestRun !== undefined
            ? overrides.latestRun
            : overrides.runtimeStatus
              ? { status: overrides.runtimeStatus, requestedAt: iso, startedAt: iso, completedAt: null }
              : { status: "completed", requestedAt: iso, startedAt: iso, completedAt: iso },
        latestUserMessageAt: iso,
        latestUserAuthoredMessageAt: iso,
        lastVisitedAt: overrides.lastVisitedAt ?? iso,
        notificationCompletedAt: null,
        markedUnreadCompletionAt: overrides.markedUnreadCompletionAt ?? null,
        lineage: { relationshipToParent: null, parentThreadId: null, rootThreadId: uiId },
        source: {
          ...(overrides.nodeId
            ? { remoteMachine: { nodeId: overrides.nodeId, name: `Machine ${overrides.nodeId}` } }
            : {}),
          ...(overrides.providerWait ? { providerWait: overrides.providerWait } : {}),
          ...(overrides.launchedBy
            ? {
                launchedBy: {
                  kind: "launch" as const,
                  environmentId: overrides.launchedBy.environmentId as EnvironmentId | null,
                  threadId: overrides.launchedBy.threadId as ThreadId,
                  environmentLabel: null,
                  threadTitle: null,
                  via: overrides.launchedBy.via ?? "thread_launch",
                },
              }
            : {}),
        },
        runtime: overrides.runtimeStatus ? { status: overrides.runtimeStatus } : null,
      } as unknown as EnvironmentThreadShell;
    };

    const allShells: Array<EnvironmentThreadShell> = [];

    // 1. GOAT2GOAT launcher root on machine 0 (env-00)
    const goat2goat = makeScaleShell({
      envId: "env-00",
      id: "goat2goat",
      title: "GOAT2GOAT",
      updatedAtMs: NOW_MS - 1_000,
    });
    allShells.push(goat2goat);

    // 2. 1,000 folded children under GOAT2GOAT (131 local on env-00 + 869 cross-machine across 17 other machines),
    //    all newer than most top-level roots so a naive recency query would fill Page 1 with children!
    for (let i = 0; i < 1_000; i += 1) {
      const isLocal = i < 131;
      const machineIdx = isLocal ? 0 : 1 + (i % 17);
      const isRemoteRelayed = machineIdx >= 10;
      const envId = isRemoteRelayed ? "env-hub" : `env-${String(machineIdx).padStart(2, "0")}`;
      const nodeId = isRemoteRelayed ? `node-${String(machineIdx).padStart(2, "0")}` : undefined;
      const updatedAtMs = NOW_MS - 10_000 - i * 10;
      const isNeedsYou = i === 900;
      const isRunning = i === 901 || i === 902 || i === 903;
      const isRemoteDelegatedRunning = i === 904;
      const isUnread = i >= 905 && i < 910;
      allShells.push(
        makeScaleShell({
          envId,
          ...(nodeId ? { nodeId } : {}),
          id: `g2g-child-${String(i).padStart(4, "0")}`,
          title: `GOAT2GOAT child #${i}`,
          updatedAtMs,
          hasPendingApprovals: isNeedsYou,
          ...(isRunning || isRemoteDelegatedRunning ? { runtimeStatus: "running" } : {}),
          ...(isUnread
            ? {
                lastVisitedAt: new Date(updatedAtMs - 5_000).toISOString(),
                markedUnreadCompletionAt: new Date(updatedAtMs).toISOString(),
              }
            : {}),
          launchedBy: {
            environmentId: "env-00",
            threadId: "goat2goat",
            via: isRemoteDelegatedRunning ? "delegate_task" : "thread_launch",
          },
        }),
      );
    }

    // 3. 120 ordinary idle top-level roots spread across all 18 machines
    for (let i = 0; i < 120; i += 1) {
      const machineIdx = i % 18;
      const isRemoteRelayed = machineIdx >= 10;
      const envId = isRemoteRelayed ? "env-hub" : `env-${String(machineIdx).padStart(2, "0")}`;
      const nodeId = isRemoteRelayed ? `node-${String(machineIdx).padStart(2, "0")}` : undefined;
      allShells.push(
        makeScaleShell({
          envId,
          ...(nodeId ? { nodeId } : {}),
          id: `idle-root-${String(i).padStart(3, "0")}`,
          projectId: `proj-${i % 3}`,
          title: `Idle root #${i}`,
          updatedAtMs: NOW_MS - 100_000 - i * 1_000,
        }),
      );
    }

    // 4. Old priority roots (older than all 120 idle roots!) across multiple machines — ZERO may be omitted!
    const VERY_OLD = NOW_MS - 10_000_000;
    const priorityRoots = [
      makeScaleShell({
        envId: "env-01",
        id: "pri-unread",
        title: "Old Unread Root",
        updatedAtMs: VERY_OLD - 1_000,
        lastVisitedAt: new Date(VERY_OLD - 5_000).toISOString(),
        markedUnreadCompletionAt: new Date(VERY_OLD - 1_000).toISOString(),
      }),
      makeScaleShell({
        envId: "env-02",
        id: "pri-pinned",
        title: "Old Pinned Root",
        updatedAtMs: VERY_OLD - 2_000,
        pinnedAt: new Date(VERY_OLD - 2_000).toISOString(),
      }),
      makeScaleShell({
        envId: "env-03",
        id: "pri-queued",
        title: "Old Queued Root",
        updatedAtMs: VERY_OLD - 3_000,
        runtimeStatus: "queued",
      }),
      makeScaleShell({
        envId: "env-04",
        id: "pri-starting",
        title: "Old Starting Root",
        updatedAtMs: VERY_OLD - 4_000,
        runtimeStatus: "starting",
      }),
      makeScaleShell({
        envId: "env-05",
        id: "pri-provider-wait",
        title: "Old Retrying ProviderWait Root",
        updatedAtMs: VERY_OLD - 5_000,
        providerWait: { reason: "rate_limit" },
      }),
      makeScaleShell({
        envId: "env-06",
        id: "pri-woke",
        title: "Old Woke Root",
        updatedAtMs: VERY_OLD - 6_000,
        wokeAt: new Date(VERY_OLD - 5_500).toISOString(),
        lastVisitedAt: new Date(VERY_OLD - 6_000).toISOString(),
      }),
      makeScaleShell({
        envId: "env-07",
        id: "pri-active-override",
        title: "Old Active Override Root",
        updatedAtMs: VERY_OLD - 7_000,
        settledOverride: "active",
      }),
    ];
    allShells.push(...priorityRoots);

    // 5. Quiet old parent launcher (NO own priority flags!) with a running remote child
    const quietParent = makeScaleShell({
      envId: "env-08",
      id: "quiet-parent",
      title: "Quiet Parent Launcher",
      updatedAtMs: VERY_OLD - 8_000,
    });
    const quietParentActiveRemoteChild = makeScaleShell({
      envId: "env-hub",
      nodeId: "node-15",
      id: "remote-active-child",
      title: "Active Remote Child",
      updatedAtMs: NOW_MS - 500,
      runtimeStatus: "running",
      launchedBy: { environmentId: "env-08", threadId: "quiet-parent" },
    });
    allShells.push(quietParent, quietParentActiveRemoteChild);

    // 6. Quiet old 2-level nested grandparent -> quiet mid-launcher -> running remote grandchild
    const quietGrandparent = makeScaleShell({
      envId: "env-09",
      id: "quiet-grandparent",
      title: "Quiet Grandparent",
      updatedAtMs: VERY_OLD - 9_000,
    });
    const quietMidParent = makeScaleShell({
      envId: "env-09",
      id: "quiet-mid",
      title: "Quiet Mid Launcher",
      updatedAtMs: VERY_OLD - 8_500,
      launchedBy: { environmentId: "env-09", threadId: "quiet-grandparent" },
    });
    const activeGrandchild = makeScaleShell({
      envId: "env-hub",
      nodeId: "node-16",
      id: "active-grandchild",
      title: "Active Grandchild",
      updatedAtMs: NOW_MS - 400,
      runtimeStatus: "running",
      launchedBy: { environmentId: "env-09", threadId: "quiet-mid" },
    });
    allShells.push(quietGrandparent, quietMidParent, activeGrandchild);

    // 7. Snoozed launcher with 1 running child + 10 quiet children (ONLY running child unfolds!)
    const snoozedLauncher = makeScaleShell({
      envId: "env-01",
      id: "snoozed-launcher",
      title: "Snoozed Launcher",
      updatedAtMs: NOW_MS - 2_000,
      snoozedUntil: new Date(NOW_MS + 3_600_000).toISOString(),
    });
    const snoozedActiveChild = makeScaleShell({
      envId: "env-01",
      id: "snoozed-active-child",
      title: "Snoozed Active Child",
      updatedAtMs: NOW_MS - 1_500,
      runtimeStatus: "running",
      launchedBy: { environmentId: "env-01", threadId: "snoozed-launcher" },
    });
    allShells.push(snoozedLauncher, snoozedActiveChild);
    for (let i = 0; i < 10; i += 1) {
      allShells.push(
        makeScaleShell({
          envId: "env-01",
          id: `snoozed-quiet-child-${i}`,
          title: `Snoozed Quiet Child #${i}`,
          updatedAtMs: NOW_MS - 1_600 - i * 10,
          launchedBy: { environmentId: "env-01", threadId: "snoozed-launcher" },
        }),
      );
    }

    const threadByKey = buildThreadByKeyMap(allShells);
    const { store } = createFakeQueryStore([]);
    setActiveRustShellStore(store);
    await syncLiveShellThreadsToRustIndex(store, allShells, { nowMs: NOW_MS });

    // Query Page 1 (limit = 60) across All Machines!
    const page1 = await queryRustShellThreadPage(store, {
      environmentId: null,
      searchQuery: "",
      limit: 60,
      threadByKey,
    });

    // Fix 1: Page 1 has ZERO of GOAT2GOAT's 1,000 folded children and ZERO of snoozedLauncher's 10 quiet children!
    const page1Ids = new Set(page1.pageThreads.map((t) => String(t.id)));
    expect(page1.pageThreads.some((t) => String(t.id).includes("g2g-child-"))).toBe(false);
    expect(page1.pageThreads.some((t) => String(t.id).includes("snoozed-quiet-child-"))).toBe(false);
    expect(page1.hasMore).toBe(true);
    // Page 1 contains at least 60 top-level roots spread across all 18 machines!
    const totalRootsInSummary = computeRustScopeTotalRoots(page1.summary, {
      environmentId: null,
      projectRefs: null,
    });
    // 1 (goat2goat) + 120 (idle) + 7 (priority) + 1 (quiet-parent) + 1 (quiet-grandparent) + 1 (snoozed-launcher) = 131 roots
    expect(totalRootsInSummary).toBe(131);
    const loadedRootsCount = countLoadedRustRootsInScope(page1.cards, {
      environmentId: null,
      projectRefs: null,
    });
    expect(loadedRootsCount).toBeGreaterThanOrEqual(60);
    expect(totalRootsInSummary! - loadedRootsCount).toBeGreaterThan(50);

    // Fix 2: ZERO priority or ancestor omissions!
    for (const expectedId of [
      "goat2goat",
      "pri-unread",
      "pri-pinned",
      "pri-queued",
      "pri-starting",
      "pri-provider-wait",
      "pri-woke",
      "pri-active-override",
      "quiet-parent",
      "quiet-grandparent",
      "snoozed-launcher",
      "snoozed-active-child",
    ]) {
      expect(page1Ids.has(expectedId)).toBe(true);
    }

    // Fix 3: Collapsed GOAT2GOAT renders exact 1,000 count + running/needsYou + approval lift with 0 child rows in layout!
    const layout = buildThreadListV2Items({
      threads: page1.pageThreads,
      rustCardQuery: page1,
      threadByKey,
      environmentId: null,
      searchQuery: "",
      now: NOW,
    });
    expect(layout.items.some((item) => String(item.thread.id).includes("g2g-child-"))).toBe(false);
    const g2gItem = layout.items.find((item) => String(item.thread.id) === "goat2goat");
    expect(g2gItem?.lift).toBe("approval");
    const g2gMarker = layout.launchMarkers?.find(
      (m) => m.entry.kind === "launch-group" && m.entry.parentKey === "env-00:goat2goat",
    );
    expect(g2gMarker?.entry).toMatchObject({
      kind: "launch-group",
      expanded: false,
      loaded: 0,
      label: "1000 threads · 4 running · 1 needs you",
    });
    // Quiet parent & quiet grandparent both receive "working" Priority lift from their remote active descendants!
    expect(layout.items.find((item) => String(item.thread.id) === "quiet-parent")?.lift).toBe("working");
    expect(layout.items.find((item) => String(item.thread.id) === "quiet-grandparent")?.lift).toBe("working");
    // Snoozed launcher unfolded its running child cleanly as a top-level item!
    expect(layout.items.some((item) => String(item.thread.id) === "snoozed-active-child")).toBe(true);

    // Lazy 25-row active-first expansion of GOAT2GOAT via SQLite `launcherKey` index
    const exp1 = await queryRustLauncherChildrenPage(store, {
      launcherKey: "env-00:goat2goat",
      limit: 25,
      threadByKey,
    });
    expect(exp1.threads).toHaveLength(25);
    expect(exp1.hasMore).toBe(true);
    expect(exp1.nextCursor?.sortRank).toBe(3);
    // NeedsYou (#900) first, then the 4 running (#901..#904), then the 5 unread (#905..#909), then 15 quiet!
    expect(String(exp1.threads[0]?.id)).toContain("g2g-child-0900");
    const top5Ids = exp1.threads.slice(0, 5).map((t) => String(t.id));
    expect(top5Ids.every((id) => /g2g-child-090[0-4]$/.test(id))).toBe(true);
    const next5Ids = exp1.threads.slice(5, 10).map((t) => String(t.id));
    expect(next5Ids.every((id) => /g2g-child-090[5-9]$/.test(id))).toBe(true);

    // Page 2 of GOAT2GOAT children continues deterministically with 0 duplicates!
    const exp2 = await queryRustLauncherChildrenPage(store, {
      launcherKey: "env-00:goat2goat",
      cursor: exp1.nextCursor,
      limit: 25,
      threadByKey,
    });
    expect(exp2.threads).toHaveLength(25);
    const exp1Keys = new Set(exp1.threads.map((t) => `${t.environmentId}:${t.id}`));
    expect(exp2.threads.every((t) => !exp1Keys.has(`${t.environmentId}:${t.id}`))).toBe(true);

    // Exact host/SQLite count deduplication formula (all 5 P1-1 cases: launch_pages/1, launch_pages/2, reconnect, stale SQLite, unfolded)
    expect(
      resolveLauncherChildCounts({
        loadedCount: 0,
        sqliteTotal: 879,
        unsent: 121,
        hostTotal: 131,
        hostCrossMachine: false,
      }),
    ).toEqual({ localTotal: 879, hostUnsent: 121, totalCount: 1000 });
    expect(
      resolveLauncherChildCounts({
        loadedCount: 5,
        sqliteTotal: 25,
        unsent: 95,
        hostTotal: 100,
        hostCrossMachine: false,
        sameMachineLoadedCount: 5,
      }),
    ).toEqual({ localTotal: 25, hostUnsent: 95, totalCount: 120 });
    expect(
      resolveLauncherChildCounts({
        loadedCount: 0,
        sqliteTotal: 105,
        unsent: 95,
        hostTotal: 100,
        hostCrossMachine: true,
      }),
    ).toEqual({ localTotal: 105, hostUnsent: 0, totalCount: 105 });
    expect(
      resolveLauncherChildCounts({
        loadedCount: 0,
        sqliteTotal: 200,
        unsent: 990,
        hostTotal: 1000,
        hostCrossMachine: true,
      }),
    ).toEqual({ localTotal: 200, hostUnsent: 800, totalCount: 1000 });
    expect(
      resolveLauncherChildCounts({
        loadedCount: 7,
        sqliteTotal: 7,
        unsent: 90,
        hostTotal: 100,
        hostCrossMachine: true,
        unfoldedCount: 3,
      }),
    ).toEqual({ localTotal: 7, hostUnsent: 90, totalCount: 97 });
    expect(
      resolveLauncherChildCounts({ loadedCount: 0, sqliteTotal: 1000, unsent: 0 }),
    ).toEqual({ localTotal: 1000, hostUnsent: 0, totalCount: 1000 });

    // Legacy v2 native binary backward-compatibility check (no getShellCards, no totalRoots/launchers)
    const { store: legacyStore } = createFakeQueryStore([], { legacyV2: true });
    await syncLiveShellThreadsToRustIndex(legacyStore, [goat2goat, ...priorityRoots], { nowMs: NOW_MS });
    const legacyPage = await queryRustShellThreadPage(legacyStore, {
      environmentId: null,
      searchQuery: "",
      limit: 60,
      threadByKey,
    });
    expect(legacyPage.pageThreads.length).toBe(8);
    expect(legacyPage.launcherRollup).toBeNull();
    expect(computeRustScopeTotalRoots(legacyPage.summary, { environmentId: null })).toBeNull();
  });

  it("P1-3, P1-4, P2-5: filters mismatched launcherKey defensively, separates subtree lift from direct-child counts, merges higher urgency into already-visited ancestors, rescues hidden subagent roots, and unfolds activeOverride/providerWait children", async () => {
    const NOW = "2026-12-18T12:00:00.000Z";
    const NOW_MS = Date.parse(NOW);
    const ENV = "env-00" as EnvironmentId;
    const PROJ = "proj-00" as ProjectId;

    const makeShell = (
      id: string,
      opts?: {
        updatedOffsetMs?: number;
        needsYou?: boolean;
        running?: boolean;
        unread?: boolean;
        snoozed?: boolean;
        settledOverride?: "active" | "settled" | null;
        providerWait?: boolean;
        launchedBy?: { threadId: string; environmentId?: string; via?: "thread_launch" | "delegate_task" };
        subagentParentId?: string;
      },
    ): EnvironmentThreadShell => {
      const updatedIso = new Date(NOW_MS - (opts?.updatedOffsetMs ?? 0)).toISOString();
      const visitIso = opts?.unread
        ? new Date(NOW_MS - (opts?.updatedOffsetMs ?? 0) - 60_000).toISOString()
        : updatedIso;
      return {
        environmentId: ENV,
        id: id as ThreadId,
        projectId: PROJ,
        title: `Thread ${id}`,
        createdAt: updatedIso,
        updatedAt: updatedIso,
        latestUserMessageAt: updatedIso,
        lastVisitedAt: visitIso,
        archivedAt: null,
        pinnedAt: null,
        snoozedUntil: opts?.snoozed ? "2026-12-19T12:00:00.000Z" : null,
        settledOverride: opts?.settledOverride ?? null,
        hasPendingApprovals: opts?.needsYou === true,
        hasPendingUserInput: false,
        pendingSubagentRequest: null,
        pendingBackgroundTasks: [],
        runtime: opts?.running ? { status: "running" } : null,
        latestRun: opts?.unread
          ? { status: "completed", completedAt: updatedIso }
          : opts?.running
            ? { status: "running" }
            : null,
        lineage: {
          parentThreadId: opts?.subagentParentId ? (opts.subagentParentId as ThreadId) : null,
          relationshipToParent: opts?.subagentParentId ? "subagent" : null,
          rootThreadId: (opts?.subagentParentId ?? id) as ThreadId,
        },
        source: {
          ...(opts?.providerWait ? { providerWait: { reason: "rate_limit" } } : {}),
          ...(opts?.launchedBy
            ? {
                launchedBy: {
                  kind: "launch",
                  threadId: opts.launchedBy.threadId as ThreadId,
                  environmentId: (opts.launchedBy.environmentId ?? ENV) as EnvironmentId,
                  via: opts.launchedBy.via ?? "thread_launch",
                },
              }
            : {}),
        },
      } as unknown as EnvironmentThreadShell;
    };

    // 1. 1-child launcher `one-child-root` -> 1 quiet child `mid-1` -> 5 grandchildren needing attention!
    // Must lift `one-child-root` to Priority ("approval") WITHOUT polluting its badge to "1 thread · 5 need you"!
    const oneChildRoot = makeShell("one-child-root", { updatedOffsetMs: 9_000_000 });
    const mid1 = makeShell("mid-1", {
      updatedOffsetMs: 8_900_000,
      launchedBy: { threadId: "one-child-root" },
    });
    const fiveGrandchildren = Array.from({ length: 5 }, (_, i) =>
      makeShell(`gc-${i}`, {
        updatedOffsetMs: 1000 + i,
        needsYou: true,
        launchedBy: { threadId: "mid-1" },
      }),
    );

    // 2. Diamond / asymmetric-depth urgency merge:
    // `grand-root` -> `branch-root` -> `shallow-unread-parent` -> `unread-leaf` (depth 1 -> visits `branch-root` with UNSEEN first!)
    // `grand-root` -> `branch-root` -> `deep-parent` -> `deep-mid` -> `needs-leaf` (depth 2 -> arrives at ALREADY-VISITED `branch-root` with ATTENTION!)
    const grandRoot = makeShell("grand-root", { updatedOffsetMs: 9_100_000 });
    const branchRoot = makeShell("branch-root", {
      updatedOffsetMs: 9_050_000,
      launchedBy: { threadId: "grand-root" },
    });
    const shallowParent = makeShell("shallow-unread-parent", {
      updatedOffsetMs: 9_040_000,
      launchedBy: { threadId: "branch-root" },
    });
    const unreadLeaf = makeShell("unread-leaf", {
      updatedOffsetMs: 5_000,
      unread: true,
      launchedBy: { threadId: "shallow-unread-parent" },
    });
    const deepParent = makeShell("deep-parent", {
      updatedOffsetMs: 9_030_000,
      launchedBy: { threadId: "branch-root" },
    });
    const deepMid = makeShell("deep-mid", {
      updatedOffsetMs: 9_020_000,
      launchedBy: { threadId: "deep-parent" },
    });
    const needsLeaf = makeShell("needs-leaf", {
      updatedOffsetMs: 4_000,
      needsYou: true,
      launchedBy: { threadId: "deep-mid" },
    });

    // 3. Hidden subagent owner: `subagent-owner-root` -> hidden subagent `hidden-sub` -> launched thread `sub-launched-needs`
    const subagentOwnerRoot = makeShell("subagent-owner-root", { updatedOffsetMs: 9_200_000 });
    const hiddenSub = makeShell("hidden-sub", {
      updatedOffsetMs: 9_190_000,
      subagentParentId: "subagent-owner-root",
    });
    const subLaunchedNeeds = makeShell("sub-launched-needs", {
      updatedOffsetMs: 3_000,
      needsYou: true,
      launchedBy: { threadId: "hidden-sub" },
    });

    // 4. Snoozed launcher with children having `settledOverride: "active"` and `providerWait` (P2-5)
    const snoozedRoot = makeShell("snoozed-root", { updatedOffsetMs: 2_000, snoozed: true });
    const childActiveOverride = makeShell("child-active-override", {
      updatedOffsetMs: 1_500,
      settledOverride: "active",
      launchedBy: { threadId: "snoozed-root" },
    });
    const childProviderWait = makeShell("child-provider-wait", {
      updatedOffsetMs: 1_400,
      providerWait: true,
      launchedBy: { threadId: "snoozed-root" },
    });

    // 60 newer ordinary filler roots so the quiet rescued roots fall well outside Page 1's top-20 window
    const fillers = Array.from({ length: 60 }, (_, i) =>
      makeShell(`filler-${String(i).padStart(2, "0")}`, { updatedOffsetMs: 10_000 + i * 1_000 }),
    );

    const allShells = [
      oneChildRoot,
      mid1,
      ...fiveGrandchildren,
      grandRoot,
      branchRoot,
      shallowParent,
      unreadLeaf,
      deepParent,
      deepMid,
      needsLeaf,
      subagentOwnerRoot,
      hiddenSub,
      subLaunchedNeeds,
      snoozedRoot,
      childActiveOverride,
      childProviderWait,
      ...fillers,
    ];
    const threadByKey = buildThreadByKeyMap(allShells);
    const { store } = createFakeQueryStore([]);
    await syncLiveShellThreadsToRustIndex(store, allShells, { nowMs: NOW_MS });

    const page = await queryRustShellThreadPage(store, {
      environmentId: null,
      searchQuery: "",
      limit: 20,
      threadByKey,
    });

    // All three quiet ancestor roots (1-child, diamond grand-root, hidden subagent owner) are rescued onto Page 1!
    const pageIds = new Set(page.pageThreads.map((t) => String(t.id)));
    expect(pageIds.has("one-child-root")).toBe(true);
    expect(pageIds.has("grand-root")).toBe(true);
    expect(pageIds.has("subagent-owner-root")).toBe(true);
    // P2-5: snoozed launcher unfolds both ACTIVE_OVERRIDE and PROVIDER_WAIT children onto Page 1!
    expect(pageIds.has("child-active-override")).toBe(true);
    expect(pageIds.has("child-provider-wait")).toBe(true);

    // P1-4: Direct-child counts are NEVER polluted by grandchildren counts; subtree lift flags are separate!
    const oneChildRollup = page.launcherRollup?.get(`${ENV}:one-child-root`);
    expect(oneChildRollup).toMatchObject({
      totalCards: 1,
      needsYouCards: 0,
      runningCards: 0,
      liftedAttention: true,
    });
    // Diamond merge: both `branch-root` and `grand-root` receive `liftedAttention: true` despite `branch-root` being visited first with UNSEEN!
    expect(page.launcherRollup?.get(`${ENV}:branch-root`)?.liftedAttention).toBe(true);
    expect(page.launcherRollup?.get(`${ENV}:grand-root`)?.liftedAttention).toBe(true);
    // Hidden subagent owner receives `liftedAttention: true`!
    expect(page.launcherRollup?.get(`${ENV}:subagent-owner-root`)?.liftedAttention).toBe(true);

    const layout = buildThreadListV2Items({
      threads: page.pageThreads,
      rustCardQuery: page,
      threadByKey,
      environmentId: null,
      searchQuery: "",
      now: NOW,
      settlementEnvironmentIds: new Set([ENV]),
      snoozeEnvironmentIds: new Set([ENV]),
      launcherRollup: page.launcherRollup,
      expandedLauncherChildren: [],
    });
    // `one-child-root` lifts to Priority with "approval", while its launch badge says "1 thread" (NOT "1 thread · 5 need you")!
    expect(layout.items.find((item) => String(item.thread.id) === "one-child-root")?.lift).toBe("approval");
    const oneChildMarker = layout.launchMarkers?.find(
      (m) => m.entry.kind === "launch-group" && m.entry.parentKey === `${ENV}:one-child-root`,
    );
    expect(oneChildMarker?.entry).toMatchObject({
      kind: "launch-group",
      label: "1 thread",
    });
    // `grand-root` and `subagent-owner-root` both lift to Priority with "approval"!
    expect(layout.items.find((item) => String(item.thread.id) === "grand-root")?.lift).toBe("approval");
    expect(layout.items.find((item) => String(item.thread.id) === "subagent-owner-root")?.lift).toBe("approval");

    // P1-3: queryRustLauncherChildrenPage defensively filters out mismatched launcherKey rows (e.g. buggy/legacy native query)
    const m = rustShellScopedMachineId(ENV, ENV);
    const leakyStore = {
      query: {
        queryCards: async () => ({
          cards: [
            {
              machineId: m,
              threadId: "mid-1",
              projectId: PROJ,
              parentThreadId: null,
              launcherKey: `${ENV}:one-child-root`,
              isRoot: false,
              priorityFlags: 0,
              title: "Matched Child",
              status: "idle",
              running: false,
              needsYou: false,
              archived: false,
              updatedAtMs: NOW_MS,
              cardSeq: 1,
            },
            {
              machineId: m,
              threadId: "filler-00",
              projectId: PROJ,
              parentThreadId: null,
              launcherKey: null,
              isRoot: true,
              priorityFlags: 0,
              title: "Leaked Root",
              status: "idle",
              running: false,
              needsYou: false,
              archived: false,
              updatedAtMs: NOW_MS,
              cardSeq: 2,
            },
            {
              machineId: m,
              threadId: "gc-0",
              projectId: PROJ,
              parentThreadId: null,
              launcherKey: `${ENV}:mid-1`,
              isRoot: false,
              priorityFlags: 0,
              title: "Leaked Other Launcher Child",
              status: "idle",
              running: false,
              needsYou: false,
              archived: false,
              updatedAtMs: NOW_MS,
              cardSeq: 3,
            },
          ],
          nextCursor: null,
          hasMore: false,
        }),
      },
    } as unknown as Parameters<typeof queryRustLauncherChildrenPage>[0];

    const filteredPage = await queryRustLauncherChildrenPage(leakyStore, {
      launcherKey: `${ENV}:one-child-root`,
      limit: 25,
      threadByKey,
    });
    expect(filteredPage.cards.map((c) => c.threadId)).toEqual(["mid-1"]);
    expect(filteredPage.threads.map((t) => String(t.id))).toEqual(["mid-1"]);
  });
});
