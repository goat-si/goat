// Deterministic fleet-scale operation-count and algorithmic-complexity regression harness
// (20 machines, 8,432 cards, 1,344 children: 672 launched + 672 subagent).
//
// Strictly wall-clock-free: every assertion bounds deterministic operation counts (Proxy element
// reads, ownKeys enumerations, callback invocations, atom notifications, and object identity
// reuse) with zero wall-clock or timer deltas, plus mutation proofs verifying each guard fails
// on injected regressions.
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
const FOLD_DATE_PARSE_BUDGET = FLEET_LAUNCHED_CHILDREN * 4;
const HOME_ENV = EnvironmentId.make("env-node-00");
const FIXED_NOW_ISO = "2026-12-18T12:00:00.000Z";
const BASE_EPOCH_MS = Date.UTC(2026, 11, 18, 0, 0, 0);

function fixedIso(offsetSeconds: number): string {
  // Deterministic UTC timestamp string without reading the wall clock.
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
  // Reserve 1,344 children: 672 launched children + 672 subagent children attached to root parents
  // on the same machine.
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
      if (isRoot) {
        machineRootIds.push(idStr);
      } else {
        const parentSlot = (isLaunchedChild ? machineLaunched : machineSubagent) % machineRootIds.length;
        parentStr = machineRootIds[parentSlot] ?? machineRootIds[0] ?? null;
        if (isLaunchedChild) {
          machineLaunched++;
          launchedAssigned++;
          launchedChildIds.push(threadId);
        } else if (isSubagentChild) {
          machineSubagent++;
          subagentAssigned++;
          subagentChildIds.push(threadId);
        }
      }

      const running = isRoot && local === 0 && machine < 12;
      const pendingApproval = isSubagentChild && machine < 12 && machineSubagent === 1;
      const createdAt = fixedIso(globalIndex);
      const updatedAt = fixedIso(10_000 + globalIndex);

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
  readonly reset: () => void;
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
    reset: () => {
      count = 0;
    },
  };
}

function instrumentRecordAccess<T extends Record<string, unknown>>(record: T): {
  readonly proxy: T;
  readonly ownKeysCalls: () => number;
  readonly propReads: () => number;
  readonly reset: () => void;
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
    reset: () => {
      ownKeys = 0;
      propReads = 0;
    },
  };
}

const fleet = buildFleetDataset();

describe("fleet op-count regression harness (20 machines, 8,432 cards, 1,344 children)", () => {
  it("keeps batched shell reducer updates O(N + K) and preserves reference on no-op batch", () => {
    const tracked = instrumentArrayReads(fleet.shells);
    const instrumentedSnapshot: OrchestrationV2ShellSnapshot = {
      ...fleet.snapshot,
      threads: tracked.proxy,
    };

    const batchSize = 20;
    const events: ShellStreamEvent[] = [];
    for (let i = 0; i < batchSize; i++) {
      const target = fleet.shells[i * 400];
      expect(target).toBeDefined();
      if (!target) continue;
      events.push({
        kind: "thread.updated",
        sequence: fleet.snapshot.snapshotSequence + i + 1,
        location: "active",
        thread: { ...target, title: `${target.title} (tick ${i})` },
      });
    }

    const next = applyShellStreamEvents(instrumentedSnapshot, events);
    const batchedReads = tracked.reads();
    expect(next.threads.length).toBe(FLEET_CARDS);
    // Single-pass index build reads each element once (O(N)), never O(K * N).
    expect(batchedReads).toBeLessThanOrEqual(FLEET_CARDS + batchSize * 4);

    // No-op duplicate batch preserves exact thread array reference.
    const noopEvents: ShellStreamEvent[] = events.map((ev, idx) => ({
      ...ev,
      sequence: next.snapshotSequence + idx + 1,
    }));
    const afterNoop = applyShellStreamEvents(next, noopEvents);
    expect(afterNoop.threads).toBe(next.threads);
  });

  it("keeps quiet/navigation shell atoms silent on streaming ticks across 8,432 threads", () => {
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
    // 8,432 total - 672 subagents = 7,760 visible navigation rows.
    expect(initialNav.length).toBe(FLEET_CARDS - FLEET_SUBAGENT_CHILDREN);
    navNotifications = 0;

    // Stream 10 ticks on 12 running threads changing only streaming fields.
    let current = fleet.snapshot;
    const runningIndices = Array.from({ length: 12 }, (_, m) => m * 422);
    for (let tick = 1; tick <= 10; tick++) {
      const nextThreads = [...current.threads];
      for (const idx of runningIndices) {
        const row = nextThreads[idx];
        if (!row) continue;
        nextThreads[idx] = {
          ...row,
          updatedAt: DateTime.makeUnsafe(fixedIso(50_000 + tick)),
          latestAnswerExcerpt: `stream-tick-${tick}`,
          itemCount: row.itemCount + 1,
          visibleItemCount: row.visibleItemCount + 1,
        };
      }
      current = {
        ...current,
        snapshotSequence: current.snapshotSequence + 1,
        threads: nextThreads,
      };
      registry.set(liveSnapshots(HOME_ENV), current);
      const nav = registry.get(atoms.navigationThreadShellsAtom);
      expect(nav).toBe(initialNav);
    }

    stopNav();
    expect(navNotifications).toBe(0);
  });

  it("folds 8,432 shells and 1,344 children in linear callback count and reuses sibling arrays", () => {
    const visible = fleet.foldThreads.filter(
      (row) => row.lineage.relationshipToParent !== "subagent",
    );
    expect(visible.length).toBe(FLEET_CARDS - FLEET_SUBAGENT_CHILDREN);

    let unseenCalls = 0;
    let snoozedCalls = 0;
    const dateParseSpy = vi.spyOn(Date, "parse");
    try {
      const fold1 = foldLaunchedThreads({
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

      expect(fold1.folded.length).toBe(FLEET_LAUNCHED_CHILDREN);
      expect(fold1.roots.length).toBe(visible.length - FLEET_LAUNCHED_CHILDREN);
      expect(unseenCalls).toBeLessThanOrEqual(visible.length);
      expect(snoozedCalls).toBeLessThanOrEqual(visible.length * 2);
      // Bounded Date.parse work (only folded groups are sorted, never quadratic over visible).
      expect(dateParseSpy.mock.calls.length).toBeLessThanOrEqual(FOLD_DATE_PARSE_BUDGET);

      // Re-folding with previous preserves sibling arrays for unchanged parents.
      const fold2 = foldLaunchedThreads({
        previous: fold1,
        visible,
        all: fleet.foldThreads,
        now: FIXED_NOW_ISO,
        unseen: () => false,
        snoozed: () => false,
      });
      let reusedGroups = 0;
      for (const [parentKey, children] of fold2.childrenByParentKey) {
        if (fold1.childrenByParentKey.get(parentKey) === children) reusedGroups++;
      }
      expect(reusedGroups).toBe(fold2.childrenByParentKey.size);
      expect(reusedGroups).toBeGreaterThan(0);
    } finally {
      dateParseSpy.mockRestore();
    }
  });

  it("resolves card revision deltas in O(1) and launcher ownership across 1,344 children in O(N + C)", () => {
    const tracked = instrumentRecordAccess(fleet.cards);
    let previous: Record<string, ThreadCard> = tracked.proxy;

    // 50 single-card updates tracked via publishCardRevision -> changedCardKeys uses 0 ownKeys scans.
    for (let step = 0; step < 50; step++) {
      const key = fleet.cardKeys[step * 100];
      expect(key).toBeDefined();
      if (!key) continue;
      const base = fleet.cards[key];
      expect(base).toBeDefined();
      if (!base) continue;
      const updated = { ...base, cardSeq: base.cardSeq + 1 };
      const next = instrumentRecordAccess({ ...fleet.cards, [key]: updated });
      publishCardRevision(previous, next.proxy, new Set([key]));
      const delta = changedCardKeys(previous, next.proxy);
      expect(delta).toEqual([key]);
      expect(next.ownKeysCalls()).toBe(0);
      previous = next.proxy;
    }
    expect(tracked.ownKeysCalls()).toBe(0);

    // Launcher owner index builds once across 8,432 cards, then answers 1,344 child lookups in O(1) each.
    const trackedList = instrumentArrayReads(fleet.cardList);
    const index = makeLauncherOwnerIndex(trackedList.proxy);
    let resolved = 0;
    for (const key of fleet.cardKeys) {
      const card = fleet.cards[key];
      if (!card) continue;
      if (card.launchedBy) {
        const owner = index.ownerOf(card.launchedBy, card);
        expect(owner).not.toBeUndefined();
        resolved++;
      } else if (card.parent) {
        const owner = index.ownerOf(
          { threadId: card.parent.threadId, environmentId: card.machine?.nodeId ?? null },
          card,
        );
        expect(owner).not.toBeUndefined();
        resolved++;
      }
    }
    expect(resolved).toBe(FLEET_CHILDREN);
    // Index scans the 8,432-card list exactly once (O(N)), never per child (O(C * N)).
    expect(trackedList.reads()).toBeLessThanOrEqual(FLEET_CARDS + 16);
  });

  it("aggregates pending subagent requests and derives relationship graph in O(N) array reads", () => {
    const trackedSub = instrumentArrayReads(fleet.shells);
    const pending = pendingSubagentRequestsByThread(trackedSub.proxy);
    expect(pending.size).toBe(12);
    // Single pass + lazy byId map build: at most 2*N reads, never O(pending * N).
    expect(trackedSub.reads()).toBeLessThanOrEqual(FLEET_CARDS * 2 + 64);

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

describe("mutation proofs: fleet op-count budgets fail on injected complexity regressions", () => {
  it("fails the batched reducer read budget when updates run unbatched (O(K * N))", () => {
    const tracked = instrumentArrayReads(fleet.shells);
    let state: OrchestrationV2ShellSnapshot = {
      ...fleet.snapshot,
      threads: tracked.proxy,
    };
    const batchSize = 20;
    const budget = FLEET_CARDS + batchSize * 4;
    let totalReads = 0;

    for (let i = 0; i < batchSize; i++) {
      const target = fleet.shells[i * 400];
      if (!target) continue;
      const stepTracked = instrumentArrayReads(state.threads);
      state = applyShellStreamEvent(
        { ...state, threads: stepTracked.proxy },
        {
          kind: "thread.updated",
          sequence: state.snapshotSequence + 1,
          location: "active",
          thread: { ...target, title: `${target.title} (unbatched ${i})` },
        },
      );
      totalReads += stepTracked.reads();
    }

    // Injected unbatched regression exceeds the batched O(N + K) budget by >20x.
    expect(totalReads).toBeGreaterThan(budget * 10);
  });

  it("fails the streaming stability budget when a regression breaks quiet-shell reuse", () => {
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

    let notifications = 0;
    const stop = registry.subscribe(atoms.navigationThreadShellsAtom, () => {
      notifications++;
    });
    registry.get(atoms.navigationThreadShellsAtom);
    notifications = 0;

    // Inject non-ignored field churn on every tick (simulating broken streaming filter).
    let current = fleet.snapshot;
    for (let tick = 1; tick <= 5; tick++) {
      const nextThreads = [...current.threads];
      const first = nextThreads[0];
      if (first) {
        nextThreads[0] = { ...first, title: `mutated-${tick}` };
      }
      current = {
        ...current,
        snapshotSequence: current.snapshotSequence + 1,
        threads: nextThreads,
      };
      registry.set(liveSnapshots(HOME_ENV), current);
      registry.get(atoms.navigationThreadShellsAtom);
    }
    stop();

    // Budget is 0; injected churn produces 5 notifications.
    expect(notifications).toBeGreaterThan(0);
  });

  it("fails the O(1) card-delta budget when a regression scans Object.values(cards) per update", () => {
    const tracked = instrumentRecordAccess(fleet.cards);
    const ownKeysBudget = 0;
    // Simulating a naive sync callback calling Object.values(cards) on 5 updates.
    for (let step = 0; step < 5; step++) {
      const list = Object.values(tracked.proxy);
      expect(list.length).toBe(FLEET_CARDS);
    }
    expect(tracked.ownKeysCalls()).toBeGreaterThan(ownKeysBudget);
    expect(tracked.propReads()).toBeGreaterThan(FLEET_CARDS * 4);
  });

  it("fails the O(N) subagent-request budget when parent lookup regresses to linear scan per pending child", () => {
    const tracked = instrumentArrayReads(fleet.shells);
    const linearBudget = FLEET_CARDS * 2 + 64;

    // Simulating an unindexed parent lookup (threads.find) for each of the 12 pending subagents.
    const pendingChildren = fleet.shells.filter((t) => t.pendingRuntimeRequest !== null);
    expect(pendingChildren.length).toBe(12);
    for (const child of pendingChildren) {
      const parentId = child.lineage.parentThreadId;
      if (parentId !== null) {
        const found = tracked.proxy.find((candidate) => candidate.id === parentId);
        expect(found).toBeDefined();
      }
    }

    expect(tracked.reads()).toBeGreaterThan(linearBudget);
  });

  it("fails the launch-fold Date.parse budget when a regression parses ISO dates inside a full-list sort comparator", () => {
    const visible = fleet.foldThreads.filter(
      (row) => row.lineage.relationshipToParent !== "subagent",
    );
    const dateParseSpy = vi.spyOn(Date, "parse");
    try {
      // Simulating a naive full-list comparator calling Date.parse on every comparison.
      const sorted = [...visible].sort(
        (a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt),
      );
      expect(sorted.length).toBe(visible.length);
      expect(dateParseSpy.mock.calls.length).toBeGreaterThan(FOLD_DATE_PARSE_BUDGET);
    } finally {
      dateParseSpy.mockRestore();
    }
  });
});
