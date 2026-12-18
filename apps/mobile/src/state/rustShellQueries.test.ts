import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId, ProjectId, ThreadId } from "@goat2/contracts";
import { encodeRemoteMachineThreadId } from "@goat2/client";
import { afterEach, describe, expect, it } from "vite-plus/test";

import { remoteMachineKey } from "../lib/fleetMachineKey";
import {
  createActiveRustShellStore,
  queryCardsInMemoryFallback,
  setActiveRustShellStore,
  summarizeCardsInMemoryFallback,
  type RustCardQueryCursor,
  type RustShellCardRecord,
  type RustShellStoreNative,
} from "../persistence/rustShellStore";
import { rustShellScopedMachineId } from "../persistence/shell-cold-index";
import {
  applyRustShellMachineCountsToSummaries,
  queryRustShellThreadPage,
  resolveRustCardShellKey,
  summarizeRustShellMachines,
} from "./rustShellQueries";
import { buildThreadListV2Items } from "../features/threads/threadListV2";

function makeFixtureCardsAndShells(total = 10_000, machineCount = 100): {
  readonly cards: Array<RustShellCardRecord>;
  readonly threadByKey: Map<string, EnvironmentThreadShell>;
} {
  const cards: Array<RustShellCardRecord> = [];
  const threadByKey = new Map<string, EnvironmentThreadShell>();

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

    const key = resolveRustCardShellKey(record);
    threadByKey.set(key, shell);
  }
  return { cards, threadByKey };
}

function createFakeQueryStore(cards: ReadonlyArray<RustShellCardRecord>) {
  const stats = { queryCalls: 0, summaryCalls: 0 };
  const native = {
    start: async () => ({ phase: "active" }),
    getKv: async () => null,
    getKvBatch: async () => [],
    listKvPrefix: async () => [],
    putKv: async () => ({ status: "saved" as const }),
    deleteKv: async () => ({ status: "saved" as const }),
    pruneExpiredKv: async () => ({ status: "saved" as const }),
    clearKvPrefix: async () => ({ status: "saved" as const }),
    clearAllKv: async () => ({ status: "saved" as const }),
    upsertShellCards: async () => ({ status: "saved" as const }),
    deleteShellCards: async () => ({ status: "saved" as const }),
    syncShellDelta: async () => ({ status: "saved" as const }),
    clearShellMachine: async () => ({ status: "saved" as const }),
    clearAllShellCards: async () => ({ status: "saved" as const }),
    queryShellCards: async (
      filter: Parameters<RustShellStoreNative["queryShellCards"]>[0],
      cursor: RustCardQueryCursor | null,
      limit: number,
    ) => {
      stats.queryCalls += 1;
      return queryCardsInMemoryFallback(cards, filter, cursor, limit);
    },
    shellSummary: async () => {
      stats.summaryCalls += 1;
      return summarizeCardsInMemoryFallback(cards);
    },
    trimMemory: async () => ({
      ran: true,
      closedReaders: 1,
      vacuumedPages: 0,
      walBytesBefore: 0,
      walBytesAfter: 0,
    }),
  } satisfies RustShellStoreNative;
  return { store: createActiveRustShellStore(native), stats };
}

describe("rustShellQueries & threadListV2 Rust CardIndexes integration", () => {
  afterEach(() => {
    setActiveRustShellStore(null);
  });

  it("executes 10,000-card search, machine/project filter, and O(machines) summary via Rust CardIndexes with 0 iterations over full JS thread arrays", async () => {
    const { cards, threadByKey } = makeFixtureCardsAndShells(10_000, 100);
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
    expect(page1.pageThreads.length).toBe(25);
    expect(page1.hasMore).toBe(true);
    expect(page1.scopeFiltered).toBe(true);
    expect(page1.searchFiltered).toBe(false);
    expect(page1.ordered).toBe(true);

    // 2. O(page) FTS5 search across 10,000 cards.
    const searchPage = await queryRustShellThreadPage(store, {
      environmentId: null,
      searchQuery: "Deploy hotfix",
      limit: 50,
      threadByKey,
    });
    expect(searchPage.pageThreads.length).toBe(50);
    expect(searchPage.hasMore).toBe(true);
    expect(searchPage.searchFiltered).toBe(true);
    expect(searchPage.pageThreads.every((t) => t.title.includes("Deploy hotfix"))).toBe(true);

    // 3. Prove buildThreadListV2Items touches ZERO elements of the 10,000-thread JS array when
    //    `rustCardQuery` is provided (both browse and search modes)!
    let fullArrayTouches = 0;
    const trappedThreads = new Proxy([] as ReadonlyArray<EnvironmentThreadShell>, {
      get(_target, prop) {
        fullArrayTouches += 1;
        throw new Error(`Unexpected O(N) full-array access on prop "${String(prop)}"`);
      },
    });

    const browseLayout = buildThreadListV2Items({
      threads: trappedThreads,
      rustCardQuery: page1,
      threadByKey,
      environmentId: remoteMachineUiId,
      searchQuery: "",
      now: "2026-12-18T12:00:00.000Z",
    });
    expect(fullArrayTouches).toBe(0);
    expect(browseLayout.items.length).toBe(25);

    const searchLayout = buildThreadListV2Items({
      threads: trappedThreads,
      rustCardQuery: searchPage,
      threadByKey,
      environmentId: null,
      searchQuery: "Deploy hotfix",
      now: "2026-12-18T12:00:00.000Z",
    });
    expect(fullArrayTouches).toBe(0);
    expect(searchLayout.items.length).toBe(50);
    expect(searchLayout.items[0]?.thread.title).toBe(searchPage.pageThreads[0]?.title);

    // 4. O(machines) summary maps all 100 machines cleanly and merges into non-live fleet rows.
    const summary = await summarizeRustShellMachines(store);
    expect(stats.summaryCalls).toBe(1);
    expect(summary.byMachine.size).toBe(100);
    expect(summary.totalCards + summary.archivedCards).toBe(10_000);
    expect(summary.byMachine.has(String(remoteMachineUiId))).toBe(true);
    expect(summary.byMachine.has("env-000")).toBe(true);

    const remoteCounts = summary.byMachine.get(String(remoteMachineUiId))!;
    const merged = applyRustShellMachineCountsToSummaries(
      [
        { environmentId: remoteMachineUiId, waitingCount: 0, runningCount: 0, status: "offline" },
        { environmentId: "env-000" as EnvironmentId, waitingCount: 1, runningCount: 2, status: "online" },
        { environmentId: "env-002" as EnvironmentId, waitingCount: 0, runningCount: 0, status: "switched_off" },
      ],
      {
        liveMachineIds: new Set(["env-000"]),
        rustMachineCounts: summary,
      },
    );
    expect(merged[0]?.waitingCount).toBe(remoteCounts.needsYouCards);
    expect(merged[0]?.runningCount).toBe(remoteCounts.runningCards);
    // Live machine and switched_off machine stay untouched.
    expect(merged[1]?.waitingCount).toBe(1);
    expect(merged[1]?.runningCount).toBe(2);
    expect(merged[2]?.waitingCount).toBe(0);
    expect(merged[2]?.runningCount).toBe(0);
  });

  it("keeps safe JS fallback when native Rust store is absent (unit-test environments)", () => {
    const { threadByKey } = makeFixtureCardsAndShells(40, 4);
    const allShells = [...threadByKey.values()];
    const layout = buildThreadListV2Items({
      threads: allShells,
      rustCardQuery: null,
      environmentId: null,
      searchQuery: "Deploy hotfix",
      now: "2026-12-18T12:00:00.000Z",
    });
    expect(layout.items.length).toBe(1);
    expect(layout.items[0]?.thread.title).toBe("Deploy hotfix #0");
  });
});
