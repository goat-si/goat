// Deterministic fleet-scale operation-count and algorithmic-complexity regression harness
// (20 machines, 8,432 cards, 1,344 children: 672 launched + 672 subagent).
//
// Strictly wall-clock-free: every assertion bounds deterministic operation counts (row.id reads
// tracked through array copies, Proxy element/record accesses, callback invocations, Date.parse
// calls, atom notifications, and reference reuse) with zero wall-clock or timer deltas, plus
// mutation proofs that run the exact same budget assertion helpers against injected regressions.
import { describe, expect, it, vi } from "vite-plus/test";
import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import {
  changedCardKeys,
  makeLauncherOwnerIndex,
  publishCardRevision,
} from "@goat2/client";
import { Atom, AtomRegistry } from "effect/reactivity";
import * as DateTime from "effect/DateTime";

import type { EnvironmentCatalogState } from "../state/connections.ts";
import { foldLaunchedThreads, type LaunchFoldThread } from "../state/launchFold.ts";
import { applyShellStreamEvent, applyShellStreamEvents, type ShellStreamEvent } from "../state/shellReducer.ts";
import { deriveThreadRelationshipGraph } from "../state/threadRelationships.ts";
import { createEnvironmentThreadShellAtoms, pendingSubagentRequestsByThread } from "../state/threadShell.ts";

const FLEET_MACHINES = 20;
const FLEET_CARDS = 8_432;
const FLEET_LAUNCHED_CHILDREN = 672;
const FLEET_SUBAGENT_CHILDREN = 672;
const FLEET_CHILDREN = FLEET_LAUNCHED_CHILDREN + FLEET_SUBAGENT_CHILDREN;
// Multiple siblings per parent (4 parents per machine => 8-9 launched siblings each) so
// launchFold.ts's sibling comparator (`sortByRankThenPrompt`) runs non-trivial multi-item sorts.
const LAUNCHED_PARENTS_PER_MACHINE = 4;
const HOME_ENV = EnvironmentId.make("env-node-00");
const FIXED_NOW_ISO = "2026-12-18T12:00:00.000Z";
const BASE_EPOCH_MS = Date.UTC(2026, 11, 18, 0, 0, 0);

function fixedIso(offsetSeconds: number): string {
  const totalSeconds = Math.floor(BASE_EPOCH_MS / 1000) + offsetSeconds;
  const sec = ((totalSeconds % 60) + 60) % 60;
  const totalMinutes = Math.floor(totalSeconds / 60);
  const min = ((totalMinutes % 60) + 60) % 60;
  const totalHours = Math.floor(totalMinutes / 60);
  const hour = ((totalHours % 24) + 24) % 24;
  const pad2 = (n: number) => String(n).padStart(2, "0");
  return `2026-12-18T${pad2(hour)}:${pad2(min)}:${pad2(sec)}.000Z`;
}

function nodeIdOf(machineIndex: number): string {
  return `node-${String(machineIndex).padStart(2, "0")}`;
}

interface FleetDataset {
  readonly cards: Record<string, ThreadCard>;
  readonly cardList: readonly ThreadCard[];
  readonly cardKeys: readonly string[];
  readonly shells: readonly OrchestrationV2ThreadShell[];
  readonly foldThreads: readonly LaunchFoldThread[];
  readonly launchedChildIds: readonly ThreadId[];
  readonly subagentChildIds: readonly ThreadId[];
  readonly snapshot: OrchestrationV2ShellSnapshot;
}

function buildFleetDataset(): FleetDataset {
  const cards: Record<string, ThreadCard> = {};
  const cardList: ThreadCard[] = [];
  const cardKeys: string[] = [];
  const shells: OrchestrationV2ThreadShell[] = [];
  const foldThreads: LaunchFoldThread[] = [];
  const launchedChildIds: ThreadId[] = [];
  const subagentChildIds: ThreadId[] = [];

  // Distribute 8,432 cards evenly across 20 machines:
  // first 12 machines get 422 cards, remaining 8 machines get 421 cards (12*422 + 8*421 = 8,432).
  // Reserve 1,344 children: 672 launched children (grouped 8-9 per parent with shuffled timestamps
  // so launchFold's sibling sort executes on every group) + 672 subagent children.
  let globalIndex = 0;
  let launchedAssigned = 0;
  let subagentAssigned = 0;

  for (let machine = 0; machine < FLEET_MACHINES; machine++) {
    const countOnMachine = machine < 12 ? 422 : 421;
    const nodeId = nodeIdOf(machine);
    const projectId = ProjectId.make(`proj-${nodeId}`);
    const machineRootIds: string[] = [];
    const launchedQuota = machine < 12 ? 34 : 33; // 12*34 + 8*33 = 672
    const subagentQuota = machine < 12 ? 34 : 33; // 12*34 + 8*33 = 672
    let machineLaunched = 0;
    let machineSubagent = 0;

    for (let local = 0; local < countOnMachine; local++) {
      const idStr = `thr-${nodeId}-${String(local).padStart(3, "0")}`;
      const threadId = ThreadId.make(idStr);
      const key = machine === 0 ? idStr : `${nodeId}:${idStr}`;
      const isRoot = local < countOnMachine - launchedQuota - subagentQuota;
      const isLaunchedChild = !isRoot && machineLaunched < launchedQuota;
      const isSubagentChild = !isRoot && !isLaunchedChild && machineSubagent < subagentQuota;

      let parentStr: string | null = null;
      let timestampOffset = globalIndex;
      if (isRoot) {
        machineRootIds.push(idStr);
      } else if (isLaunchedChild) {
        // Assign 8-9 launched children per parent (4 parents/machine) with deterministic shuffled
        // timestamps so launchFold's sibling sort performs real multi-element comparisons.
        const parentSlot = machineLaunched % LAUNCHED_PARENTS_PER_MACHINE;
        parentStr = machineRootIds[parentSlot] ?? machineRootIds[0] ?? null;
        const siblingRank = Math.floor(machineLaunched / LAUNCHED_PARENTS_PER_MACHINE);
        timestampOffset = 20_000 + ((siblingRank * 7 + machine * 3) % 29) * 60 + machineLaunched;
        machineLaunched++;
        launchedAssigned++;
        launchedChildIds.push(threadId);
      } else if (isSubagentChild) {
        const parentSlot = machineSubagent % machineRootIds.length;
        parentStr = machineRootIds[parentSlot] ?? machineRootIds[0] ?? null;
        machineSubagent++;
        subagentAssigned++;
        subagentChildIds.push(threadId);
      }

      const running = isRoot && local === 0 && machine < 12;
      const pendingApproval = isSubagentChild && machine < 12 && machineSubagent === 1;
      const createdAt = fixedIso(timestampOffset);
      const updatedAt = fixedIso(10_000 + timestampOffset);

      const card = {
        ...(machine === 0 ? {} : { machine: { nodeId, name: `Machine ${machine}` } }),
        id: idStr,
        kind: "human",
        title: `Task ${machine}-${local}`,
        projectId,
        botId: null,
        parent: isSubagentChild && parentStr !== null ? { threadId: parentStr } : null,
        ...(isLaunchedChild && parentStr !== null
          ? {
              launchedBy: {
                kind: "launch",
                threadId: parentStr,
                environmentId: nodeId,
                via: "thread_launch",
              },
            }
          : {}),
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: `/workspace/${nodeId}`,
        },
        engineRef: null,
        status: running ? "running" : "idle",
        needsYou: null,
        ...(running ? { activeRunId: `run-${idStr}`, activeRunStartedAt: createdAt } : {}),
        createdAt,
        latestAnswerExcerpt: `excerpt-${globalIndex}`,
        children: { total: 0, running: 0, needsYou: 0 },
        followUpMode: "steer",
        archivedAt: null,
        lastActivityAt: updatedAt,
        updatedAt,
        epoch: `ep-${nodeId}`,
        appliedSeq: globalIndex + 1,
        cardSeq: globalIndex + 1,
      } as unknown as ThreadCard;

      cards[key] = card;
      cardList.push(card);
      cardKeys.push(key);

      const createdAtUtc = DateTime.makeUnsafe(createdAt);
      const updatedAtUtc = DateTime.makeUnsafe(updatedAt);

      const shell = {
        id: threadId,
        projectId,
        title: `Task ${machine}-${local}`,
        providerInstanceId: ProviderInstanceId.make("codex"),
        modelSelection: null,
        runtimeMode: "full-access",
        interactionMode: "default",
        branch: null,
        worktreePath: null,
        activeProviderThreadId: null,
        createdAt: createdAtUtc,
        updatedAt: updatedAtUtc,
        archivedAt: null,
        deletedAt: null,
        settledAt: null,
        unsettledAt: null,
        pinnedAt: null,
        pinOrderKey: null,
        activeOrderKey: null,
        settledOverride: null,
        snoozedUntil: null,
        snoozedAt: null,
        wokeAt: null,
        lastVisitedAt: createdAtUtc,
        latestUserMessageAt: createdAtUtc,
        latestUserAuthoredMessageAt: createdAtUtc,
        latestAnswerExcerpt: `excerpt-${globalIndex}`,
        itemCount: 2,
        visibleItemCount: 2,
        latestVisibleMessage: null,
        markedUnreadCompletionAt: null,
        hasActionableProposedPlan: false,
        status: running ? "running" : "idle",
        activityRunStatus: running ? "running" : pendingApproval ? "waiting" : null,
        latestRunId: running ? `run-${idStr}` : null,
        latestRunRequestedAt: running ? createdAtUtc : null,
        latestRunStartedAt: running ? createdAtUtc : null,
        latestRunCompletedAt: null,
        pendingRuntimeRequest: pendingApproval
          ? {
              id: `req-${idStr}`,
              kind: "approval",
              userOnly: true,
              createdAt: updatedAtUtc,
            }
          : null,
        pendingBackgroundTasks: [],
        pullRequests: [],
        forkedFrom: null,
        lineage: {
          rootThreadId: parentStr !== null ? ThreadId.make(parentStr) : threadId,
          parentThreadId: isSubagentChild && parentStr !== null ? ThreadId.make(parentStr) : null,
          relationshipToParent: isSubagentChild ? "subagent" : null,
        },
        ...(isLaunchedChild && parentStr !== null
          ? {
              launchedBy: {
                kind: "launch",
                threadId: ThreadId.make(parentStr),
                environmentId: HOME_ENV,
                environmentLabel: null,
                threadTitle: null,
                via: "thread_launch",
              },
            }
          : {}),
      } as unknown as OrchestrationV2ThreadShell;

      shells.push(shell);

      const foldRow: LaunchFoldThread = {
        environmentId: HOME_ENV,
        id: threadId,
        lineage: {
          rootThreadId: parentStr !== null ? ThreadId.make(parentStr) : threadId,
          parentThreadId: isSubagentChild && parentStr !== null ? ThreadId.make(parentStr) : null,
          relationshipToParent: isSubagentChild ? "subagent" : null,
        },
        createdAt,
        latestUserMessageAt: createdAt,
        latestUserAuthoredMessageAt: createdAt,
        pinnedAt: null,
        settledOverride: null,
        snoozedUntil: null,
        snoozedAt: null,
        hasPendingApprovals: pendingApproval,
        hasPendingUserInput: false,
        pendingBackgroundTasks: [],
        runtime: {
          status: running ? "running" : "completed",
          activeRunId: null,
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: null,
          lastError: null,
          updatedAt,
        },
        source: {
          pendingRuntimeRequest: null,
          ...(isLaunchedChild && parentStr !== null
            ? {
                launchedBy: {
                  kind: "launch",
                  threadId: ThreadId.make(parentStr),
                  environmentId: HOME_ENV,
                  environmentLabel: null,
                  threadTitle: null,
                  via: "thread_launch",
                },
              }
            : {}),
        },
      };
      foldThreads.push(foldRow);
      globalIndex++;
    }
  }

  expect(cardKeys.length).toBe(FLEET_CARDS);
  expect(launchedAssigned + subagentAssigned).toBe(FLEET_CHILDREN);

  const snapshot = {
    snapshotSequence: 10_000,
    projects: [],
    threads: shells,
    archivedThreads: [],
  } as unknown as OrchestrationV2ShellSnapshot;

  return {
    cards,
    cardList,
    cardKeys,
    shells,
    foldThreads,
    launchedChildIds,
    subagentChildIds,
    snapshot,
  };
}

function instrumentArrayReads<T>(items: readonly T[]): {
  readonly proxy: readonly T[];
  readonly reads: () => number;
} {
  let count = 0;
  const proxy = new Proxy(items, {
    get(target, prop, receiver) {
      if (typeof prop === "string" && /^\d+$/u.test(prop)) {
        count++;
      }
      return Reflect.get(target, prop, receiver);
    },
  });
  return {
    proxy,
    reads: () => count,
  };
}

/**
 * Wrap each row object in a Proxy that counts `.id` reads. Because the proxies live on the row
 * objects themselves, array copies (`.map()`, `.filter()`, spread) keep counting every `.id` scan
 * across multi-step unbatched reductions.
 */
function instrumentShellRowIdReads(rows: readonly OrchestrationV2ThreadShell[]): {
  readonly rows: readonly OrchestrationV2ThreadShell[];
  readonly idReads: () => number;
} {
  let count = 0;
  const wrapped = rows.map(
    (row) =>
      new Proxy(row, {
        get(target, prop, receiver) {
          if (prop === "id") count++;
          return Reflect.get(target, prop, receiver);
        },
      }),
  );
  return {
    rows: wrapped,
    idReads: () => count,
  };
}

function instrumentRecordAccess<T extends Record<string, unknown>>(record: T): {
  readonly proxy: T;
  readonly ownKeysCalls: () => number;
  readonly propReads: () => number;
} {
  let ownKeys = 0;
  let propReads = 0;
  const proxy = new Proxy(record, {
    ownKeys(target) {
      ownKeys++;
      return Reflect.ownKeys(target);
    },
    get(target, prop, receiver) {
      if (typeof prop === "string") propReads++;
      return Reflect.get(target, prop, receiver);
    },
  });
  return {
    proxy,
    ownKeysCalls: () => ownKeys,
    propReads: () => propReads,
  };
}

// ---------------------------------------------------------------------------
// Shared budget assertion helpers (reused identically by green tests & red mutation proofs)
// ---------------------------------------------------------------------------

const REDUCER_BATCH_SIZE = 20;
const REDUCER_BATCH_ID_READ_BUDGET = FLEET_CARDS + REDUCER_BATCH_SIZE * 8;
// O(C) pre-parse ceiling: at most 2 Date.parse calls per launched sibling (createdAt + latestUserMessageAt),
// never O(C log C) per-comparison parsing inside the comparator.
const LAUNCH_FOLD_DATE_PARSE_BUDGET = FLEET_LAUNCHED_CHILDREN * 2;
const CARD_DELTA_OWN_KEYS_BUDGET = 0;
const SUBAGENT_SCAN_READ_BUDGET = FLEET_CARDS * 2 + 64;

function buildBatchEvents(baseSnapshot: OrchestrationV2ShellSnapshot): ShellStreamEvent[] {
  const events: ShellStreamEvent[] = [];
  for (let i = 0; i < REDUCER_BATCH_SIZE; i++) {
    const target = fleet.shells[i * 400];
    if (!target) continue;
    events.push({
      kind: "thread.updated",
      sequence: baseSnapshot.snapshotSequence + i + 1,
      location: "active",
      thread: { ...target, title: `${target.title} (tick ${i})` },
    });
  }
  return events;
}

function assertReducerBatchComplexity(
  applyBatch: (
    snapshot: OrchestrationV2ShellSnapshot,
    events: readonly ShellStreamEvent[],
  ) => OrchestrationV2ShellSnapshot,
): void {
  const tracked = instrumentShellRowIdReads(fleet.shells);
  const initial: OrchestrationV2ShellSnapshot = {
    ...fleet.snapshot,
    threads: tracked.rows,
  };
  const events = buildBatchEvents(initial);
  const next = applyBatch(initial, events);
  expect(next.threads.length).toBe(FLEET_CARDS);
  // Single-pass Map index reads each existing row's `.id` once (O(N + K)), never O(K * N).
  expect(tracked.idReads()).toBeLessThanOrEqual(REDUCER_BATCH_ID_READ_BUDGET);
}

function assertSiblingSortDateParseBudget(runSort: () => void): void {
  const spy = vi.spyOn(Date, "parse");
  try {
    runSort();
    // Pre-parsed sibling ordering calls Date.parse at most O(C) (<= 2 per launched child),
    // never O(C log C) inside the sort comparator.
    expect(spy.mock.calls.length).toBeLessThanOrEqual(LAUNCH_FOLD_DATE_PARSE_BUDGET);
  } finally {
    spy.mockRestore();
  }
}

function assertStreamingNavStability(mutateTick: (row: OrchestrationV2ThreadShell, tick: number) => OrchestrationV2ThreadShell): void {
  const catalog = Atom.make<EnvironmentCatalogState>({
    isReady: true,
    entries: new Map([[HOME_ENV, { enabled: true }]]),
  } as unknown as EnvironmentCatalogState);
  const liveSnapshots = Atom.family((_env: EnvironmentId) =>
    Atom.make<OrchestrationV2ShellSnapshot | null>(fleet.snapshot),
  );
  const atoms = createEnvironmentThreadShellAtoms({
    catalogValueAtom: catalog,
    snapshotAtom: liveSnapshots,
  });
  const registry = AtomRegistry.make();

  let navNotifications = 0;
  const stopNav = registry.subscribe(atoms.navigationThreadShellsAtom, () => {
    navNotifications++;
  });
  const initialNav = registry.get(atoms.navigationThreadShellsAtom);
  expect(initialNav.length).toBe(FLEET_CARDS - FLEET_SUBAGENT_CHILDREN);
  navNotifications = 0;

  let current = fleet.snapshot;
  const runningIndices = Array.from({ length: 12 }, (_, m) => m * 422);
  for (let tick = 1; tick <= 5; tick++) {
    const nextThreads = [...current.threads];
    for (const idx of runningIndices) {
      const row = nextThreads[idx];
      if (!row) continue;
      nextThreads[idx] = mutateTick(row, tick);
    }
    current = {
      ...current,
      snapshotSequence: current.snapshotSequence + 1,
      threads: nextThreads,
    };
    registry.set(liveSnapshots(HOME_ENV), current);
    expect(registry.get(atoms.navigationThreadShellsAtom)).toBe(initialNav);
  }

  stopNav();
  expect(navNotifications).toBe(0);
}

function assertCardDeltaOwnKeysBudget(
  computeDelta: (previous: Record<string, ThreadCard>, next: Record<string, ThreadCard>, key: string) => readonly string[] | null,
): void {
  let currentRaw: Record<string, ThreadCard> = { ...fleet.cards };
  const tracked = instrumentRecordAccess(currentRaw);
  let previous: Record<string, ThreadCard> = tracked.proxy;
  for (let step = 0; step < 25; step++) {
    const key = fleet.cardKeys[step * 200];
    if (!key) continue;
    const base = currentRaw[key];
    if (!base) continue;
    const updated = { ...base, cardSeq: base.cardSeq + 1 };
    // Accumulate updates onto currentRaw so prior updates persist and each step truly changes one key.
    currentRaw = { ...currentRaw, [key]: updated };
    const next = instrumentRecordAccess(currentRaw);
    publishCardRevision(previous, next.proxy, new Set([key]));
    const delta = computeDelta(previous, next.proxy, key);
    expect(delta).toEqual([key]);
    expect(next.ownKeysCalls()).toBeLessThanOrEqual(CARD_DELTA_OWN_KEYS_BUDGET);
    previous = next.proxy;
  }
  expect(tracked.ownKeysCalls()).toBeLessThanOrEqual(CARD_DELTA_OWN_KEYS_BUDGET);
}

function assertSubagentLookupBudget(
  resolveParents: (rows: readonly OrchestrationV2ThreadShell[]) => number,
): void {
  const tracked = instrumentArrayReads(fleet.shells);
  const resolved = resolveParents(tracked.proxy);
  expect(resolved).toBe(12);
  expect(tracked.reads()).toBeLessThanOrEqual(SUBAGENT_SCAN_READ_BUDGET);
}

const fleet = buildFleetDataset();

describe("fleet op-count regression harness (20 machines, 8,432 cards, 1,344 children)", () => {
  it("keeps batched shell reducer updates O(N + K) row.id reads and preserves reference on no-op batch", () => {
    assertReducerBatchComplexity((snapshot, events) => applyShellStreamEvents(snapshot, events));

    // No-op duplicate batch preserves exact thread array reference.
    const events = buildBatchEvents(fleet.snapshot);
    const next = applyShellStreamEvents(fleet.snapshot, events);
    const noopEvents: ShellStreamEvent[] = events.map((ev, idx) => ({
      ...ev,
      sequence: next.snapshotSequence + idx + 1,
    }));
    const afterNoop = applyShellStreamEvents(next, noopEvents);
    expect(afterNoop.threads).toBe(next.threads);
  });

  it("keeps quiet/navigation shell atoms silent on streaming ticks across 8,432 threads", () => {
    assertStreamingNavStability((row, tick) => ({
      ...row,
      updatedAt: DateTime.makeUnsafe(fixedIso(50_000 + tick)),
      latestAnswerExcerpt: `stream-tick-${tick}`,
      itemCount: row.itemCount + 1,
      visibleItemCount: row.visibleItemCount + 1,
    }));
  });

  it("folds 8,432 shells and 672 shuffled multi-sibling launched children with O(C) Date.parse calls and array reuse", () => {
    const visible = fleet.foldThreads.filter(
      (row) => row.lineage.relationshipToParent !== "subagent",
    );
    expect(visible.length).toBe(FLEET_CARDS - FLEET_SUBAGENT_CHILDREN);

    let unseenCalls = 0;
    let snoozedCalls = 0;
    let fold1!: ReturnType<typeof foldLaunchedThreads<LaunchFoldThread>>;

    assertSiblingSortDateParseBudget(() => {
      fold1 = foldLaunchedThreads({
        visible,
        all: fleet.foldThreads,
        now: FIXED_NOW_ISO,
        unseen: () => {
          unseenCalls++;
          return false;
        },
        snoozed: () => {
          snoozedCalls++;
          return false;
        },
      });
    });

    // Confirm multi-sibling groups actually existed and were sorted (80 groups of 8-9 children = 672).
    expect(fold1.folded.length).toBe(FLEET_LAUNCHED_CHILDREN);
    expect(fold1.childrenByParentKey.size).toBe(FLEET_MACHINES * LAUNCHED_PARENTS_PER_MACHINE);
    for (const children of fold1.childrenByParentKey.values()) {
      expect(children.length).toBeGreaterThanOrEqual(8);
    }
    expect(unseenCalls).toBeLessThanOrEqual(visible.length);
    expect(snoozedCalls).toBeLessThanOrEqual(visible.length * 2);

    // Re-folding with previous preserves sibling array references for every unchanged parent.
    const fold2 = foldLaunchedThreads({
      previous: fold1,
      visible,
      all: fleet.foldThreads,
      now: FIXED_NOW_ISO,
      unseen: () => false,
      snoozed: () => false,
    });
    for (const [parentKey, children] of fold2.childrenByParentKey) {
      expect(fold1.childrenByParentKey.get(parentKey)).toBe(children);
    }
  });

  it("resolves card revision deltas in O(1) ownKeys and launcher ownership across 1,344 children in O(N + C)", () => {
    assertCardDeltaOwnKeysBudget((previous, next) => changedCardKeys(previous, next));

    const trackedList = instrumentArrayReads(fleet.cardList);
    const index = makeLauncherOwnerIndex(trackedList.proxy);
    let resolved = 0;
    for (const key of fleet.cardKeys) {
      const card = fleet.cards[key];
      if (!card) continue;
      if (card.launchedBy) {
        expect(index.ownerOf(card.launchedBy, card)).not.toBeUndefined();
        resolved++;
      } else if (card.parent) {
        expect(
          index.ownerOf(
            { threadId: card.parent.threadId, environmentId: card.machine?.nodeId ?? null },
            card,
          ),
        ).not.toBeUndefined();
        resolved++;
      }
    }
    expect(resolved).toBe(FLEET_CHILDREN);
    expect(trackedList.reads()).toBeLessThanOrEqual(FLEET_CARDS + 16);
  });

  it("aggregates pending subagent requests and derives relationship graph in O(N) array reads", () => {
    assertSubagentLookupBudget((rows) => pendingSubagentRequestsByThread(rows).size);

    const trackedGraph = instrumentArrayReads(fleet.shells);
    const graph = deriveThreadRelationshipGraph({
      threads: trackedGraph.proxy,
      projection: null,
    });
    expect(graph.nodes.size).toBe(FLEET_CARDS);
    expect(graph.edges.length).toBe(FLEET_SUBAGENT_CHILDREN);
    expect(trackedGraph.reads()).toBeLessThanOrEqual(FLEET_CARDS * 2 + 64);
  });
});

describe("mutation proofs: exact shared budget helpers fail on injected complexity regressions", () => {
  it("real events.reduce(applyShellStreamEvent, snapshot) fails assertReducerBatchComplexity", () => {
    expect(() =>
      assertReducerBatchComplexity((snapshot, events) =>
        events.reduce((acc, ev) => applyShellStreamEvent(acc, ev), snapshot),
      ),
    ).toThrow();
  });

  it("breaking quiet-shell streaming reuse fails assertStreamingNavStability", () => {
    expect(() =>
      assertStreamingNavStability((row, tick) => ({
        ...row,
        title: `mutated-${tick}`,
      })),
    ).toThrow();
  });

  it("sorting the shuffled multi-sibling launched child groups with raw Date.parse fails assertSiblingSortDateParseBudget", () => {
    // Group the exact shuffled input siblings (pre-sort) by launcher parent, matching what
    // foldLaunchedThreads sorts in launchFold.ts.
    const unsortedByParent = new Map<string, LaunchFoldThread[]>();
    for (const row of fleet.foldThreads) {
      const parentId = row.source.launchedBy?.threadId;
      if (parentId === undefined) continue;
      const list = unsortedByParent.get(parentId);
      if (list) list.push(row);
      else unsortedByParent.set(parentId, [row]);
    }
    expect(unsortedByParent.size).toBe(FLEET_MACHINES * LAUNCHED_PARENTS_PER_MACHINE);
    // Mutating the sibling sort to parse ISO timestamps inside the comparator trips the O(C) budget.
    expect(() =>
      assertSiblingSortDateParseBudget(() => {
        for (const siblings of unsortedByParent.values()) {
          [...siblings].sort(
            (a, b) =>
              Date.parse(b.latestUserMessageAt ?? b.createdAt) -
              Date.parse(a.latestUserMessageAt ?? a.createdAt),
          );
        }
      }),
    ).toThrow();
  });

  it("scanning Object.values(cards) inside card-delta lookup fails assertCardDeltaOwnKeysBudget", () => {
    expect(() =>
      assertCardDeltaOwnKeysBudget((_previous, next, key) => {
        const found = Object.values(next).find((c) => c.id === key || `${c.machine?.nodeId}:${c.id}` === key);
        return found ? [key] : null;
      }),
    ).toThrow();
  });

  it("linearly scanning threads.find per pending subagent fails assertSubagentLookupBudget", () => {
    expect(() =>
      assertSubagentLookupBudget((rows) => {
        let count = 0;
        for (const child of rows) {
          if (child.pendingRuntimeRequest !== null && child.lineage.parentThreadId !== null) {
            if (rows.find((c) => c.id === child.lineage.parentThreadId) !== undefined) count++;
          }
        }
        return count;
      }),
    ).toThrow();
  });
});
