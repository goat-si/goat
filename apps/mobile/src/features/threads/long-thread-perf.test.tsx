// @vitest-environment jsdom
// Long-thread mobile performance benchmark & regression harness (goat2_mobile_perf_long_threads).
// Drives the real GOAT 2 wire, shell cards, thread subscription, baseline persistence, client-runtime
// projection & atoms, feed derivation, and mobile markdown preprocessing on a synthetic 28,000-line
// coordinator-scale fixture (zero private content).
import { describe, expect, it, vi } from "vite-plus/test";
import { Effect, Fiber, Option, Queue, Stream } from "effect";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";

vi.mock("expo-haptics", () => ({}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({ AppText: () => null }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../native/SelectableMarkdownText", () => ({ SelectableMarkdownText: () => null }));
vi.mock("./thread-work-log", () => ({ ThreadDisclosureChevron: () => null }));

vi.mock("@goat/mobile-pen-native", () => ({
  openSocket: vi.fn(async () => "sock"),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}),
  onSocketMessage: vi.fn(() => ({ remove() {} })),
  onSocketClose: vi.fn(() => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
}));
vi.mock("expo-crypto", () => ({
  randomUUID: () => "uuid-1",
  getRandomBytes: (size: number) => new Uint8Array(size),
  digest: async () => new ArrayBuffer(32),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: { version: "1.0.0" } } }));
vi.mock("expo-device", () => ({
  DeviceType: { PHONE: 1, TABLET: 2 },
  deviceType: 1,
  modelName: "iPhone",
  osVersion: "18.0",
}));
vi.mock("expo-network", () => ({
  getNetworkStateAsync: vi.fn(async () => ({ isConnected: true, type: "WIFI" })),
  addNetworkStateListener: vi.fn(() => ({ remove: () => {} })),
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: vi.fn(async () => "noise-key"),
  setItemAsync: vi.fn(async () => {}),
  deleteItemAsync: vi.fn(async () => {}),
}));
vi.mock("expo-sqlite", () => ({
  openDatabaseSync: vi.fn(() => ({
    execSync: vi.fn(),
    getFirstSync: vi.fn(() => null),
    getAllSync: vi.fn(() => []),
    runSync: vi.fn(),
  })),
}));
vi.mock("react-native", () => ({
  AppState: { currentState: "active", addEventListener: vi.fn(() => ({ remove: () => {} })) },
  Platform: { OS: "ios", Version: "18.0" },
}));
vi.mock("../../lib/runtime", async () => {
  const L = await import("effect/Layer");
  return { layer: L.empty };
});

import {
  EnvironmentId,
  ThreadId,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadStreamItem,
} from "@goat2/contracts";
import { makeGoat2Wire } from "../../../../../packages/client-runtime/src/goat2/wire.ts";
import {
  createGoat2ShellCursorStore,
  subscribeGoat2Shell,
} from "../../../../../packages/client-runtime/src/goat2/shellMethod.ts";
import {
  createGoat2ThreadCursorStore,
  loadEarlierGoat2ThreadHistory,
  subscribeGoat2Thread,
} from "../../../../../packages/client-runtime/src/goat2/threadMethod.ts";
import {
  buildLiveStreamingScript,
  makeLongThreadHostDouble,
} from "../../../../../packages/client-runtime/src/goat2/testing/longThreadFixture.ts";
import { getGoat2ChildCards } from "../../../../../packages/client-runtime/src/goat2/threadRegistry.ts";
import { applyOrchestrationV2ProjectionEvent } from "../../../../../packages/client-runtime/src/state/orchestrationV2Projection.ts";
import { createEnvironmentThreadDetailAtoms } from "../../../../../packages/client-runtime/src/state/threadDetail.ts";
import {
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
} from "../../../../../packages/client-runtime/src/state/threadState.ts";
import { createMemoryKvBackend } from "../../persistence/hot-shell-store";
import { createMobileGoat2CursorPersistence } from "../../connection/runtime";
import {
  buildThreadFeed,
  createThreadFeedCache,
  deriveThreadFeedPresentation,
  failedFeedRunIds,
  threadFeedCompactionLabels,
} from "../../lib/threadActivity";
import { createTurnThreadTargetsCache } from "./turnThreadCards.logic";
import { splitMarkdownDetails } from "../../lib/markdownDetails";
import { markdownWithAssistantInsights } from "../../lib/markdownAssistantInsights";
import {
  clearMarkdownCachesForTesting,
  markdownDocumentImageSources,
  markdownForNativeRenderingWithFileEmbeds,
  markdownReferenceDefinitions,
} from "../../lib/markdownDocument";
import { hasWideMarkdownBlock } from "../../lib/wideMarkdownBlocks";
import { ENRICHED_INLINE_FILE_LINK_REGEX } from "../../lib/enrichedLinkPresentation";
import { splitCodexArtifactTemplateMarkdown } from "@goat2/shared/codexMarkdownDirectives";
import { splitLiveVisualBlocks } from "./AssistantMarkdownBlocks";

const ENV = EnvironmentId.make("env-long-perf");
type ThreadCard = ReturnType<typeof makeLongThreadHostDouble>["log"]["childCards"][number];
/** Child lanes under the coordinator: a 47-lane fan-out, every one ticking in the same host push window. */
const CHILD_LANES = 47;

interface LongThreadPerfMetrics {
  readonly logLinesTotal: number;
  readonly loadedLinesAfterPages: number;
  readonly loadedTurnItems: number;
  readonly coldOpenMs: number;
  readonly pageBackMs: number;
  readonly liveStreamMs: number;
  readonly snapshotsDuringLive: number;
  readonly directEventsDuringLive: number;
  readonly saveBaselineCalls: number;
  readonly saveBaselineMs: number;
  readonly loudThreadAtomUpdates: number;
  readonly quietThreadAtomUpdates: number;
  readonly visibleItemsAtomUpdates: number;
  readonly timelineVisibleItemsAtomUpdates: number;
  readonly pendingHandoffsAtomUpdates: number;
  readonly checkpointSummariesAtomUpdates: number;
  readonly runStopAtomUpdates: number;
  readonly sequenceAtomUpdates: number;
  readonly feedDerivationMs: number;
  readonly turnThreadTargetsMapChanges: number;
  readonly markdown100ChunksMs: number;
  readonly markdownMaxChunkMs: number;
  readonly childLanes: number;
  readonly childStatusRoundSnapshots: ReadonlyArray<number>;
  readonly childExcerptRoundSnapshots: number;
  readonly unrelatedChildRoundSnapshots: number;
  readonly coordinatorChildListReused: boolean;
  readonly childTickTargetsMapChanges: number;
  readonly bottomItemBeforeChildTicks: string | null;
  readonly bottomItemAfterChildTicks: string | null;
  readonly visibleItemsBeforeChildTicks: number;
  readonly visibleItemsAfterChildTicks: number;
}

function median(values: ReadonlyArray<number>): number {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid]! : (sorted[mid - 1]! + sorted[mid]!) / 2;
}

const flushMicrotasks = async (rounds = 6) => {
  for (let i = 0; i < rounds; i++) {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
};

function applyStreamItem(
  current: EnvironmentThreadState,
  item: OrchestrationV2ThreadStreamItem,
): EnvironmentThreadState {
  if (item.kind === "snapshot") {
    return {
      ...current,
      status: "live",
      data: Option.some(item.projection),
      sequence: item.snapshotSequence,
      history: {
        ...current.history,
        hasMoreHistory: item.hasMoreHistory ?? current.history.hasMoreHistory,
        historyCursor: item.historyCursor ?? current.history.historyCursor,
      },
    };
  }
  if (item.kind === "event") {
    if (Option.isNone(current.data)) return current;
    const next = applyOrchestrationV2ProjectionEvent(current.data.value, item.event);
    return {
      ...current,
      data: next === null ? Option.none() : Option.some(next),
      sequence: item.sequence,
    };
  }
  return current;
}

async function runSingleLongThreadMeasure(options: {
  readonly totalTurns: number;
  readonly pagesToLoad: number;
  readonly toolCount: number;
  readonly textChunkCount: number;
  readonly childCardUpdates: number;
}): Promise<LongThreadPerfMetrics> {
  const fixture = makeLongThreadHostDouble({
    totalTurns: options.totalTurns,
    childCount: CHILD_LANES,
    toolsPerTurn: 3,
    honorCompactWindow: true,
  });
  const threadId = ThreadId.make(fixture.log.threadId);
  const coordinatorThreadId = fixture.log.threadId;
  const kv = createMemoryKvBackend();
  const persistence = createMobileGoat2CursorPersistence(kv);

  let saveBaselineCalls = 0;
  let saveBaselineMs = 0;
  const timedThreadPersistence = {
    loadCursor: persistence.thread.loadCursor,
    saveCursor: persistence.thread.saveCursor,
    loadBaseline: persistence.thread.loadBaseline,
    saveBaseline: (envId: string, tid: string, baseline: Parameters<typeof persistence.thread.saveBaseline>[2]) => {
      const t0 = performance.now();
      try {
        return persistence.thread.saveBaseline(envId, tid, baseline);
      } finally {
        saveBaselineMs += performance.now() - t0;
        saveBaselineCalls += 1;
      }
    },
  };

  const registry = AtomRegistry.make();
  const threadStateAtom = Atom.make<AsyncResult.AsyncResult<EnvironmentThreadState, never>>(
    AsyncResult.success(EMPTY_ENVIRONMENT_THREAD_STATE),
  );
  const detailAtoms = createEnvironmentThreadDetailAtoms(() => threadStateAtom);
  const ref = { environmentId: ENV, threadId };

  let loudThreadAtomUpdates = 0;
  let quietThreadAtomUpdates = 0;
  let visibleItemsAtomUpdates = 0;
  let timelineVisibleItemsAtomUpdates = 0;
  let pendingHandoffsAtomUpdates = 0;
  let checkpointSummariesAtomUpdates = 0;
  let runStopAtomUpdates = 0;
  let sequenceAtomUpdates = 0;
  let countingAtoms = false;

  const unsubs = [
    registry.subscribe(detailAtoms.threadAtom(ref), () => {
      if (countingAtoms) loudThreadAtomUpdates += 1;
    }),
    registry.subscribe(detailAtoms.quietThreadAtom(ref), () => {
      if (countingAtoms) quietThreadAtomUpdates += 1;
    }),
    registry.subscribe(detailAtoms.visibleTurnItemsAtom(ref), () => {
      if (countingAtoms) visibleItemsAtomUpdates += 1;
    }),
    registry.subscribe(detailAtoms.timelineVisibleTurnItemsAtom(ref), () => {
      if (countingAtoms) timelineVisibleItemsAtomUpdates += 1;
    }),
    registry.subscribe(detailAtoms.pendingHandoffsAtom(ref), () => {
      if (countingAtoms) pendingHandoffsAtomUpdates += 1;
    }),
    registry.subscribe(detailAtoms.checkpointSummariesAtom(ref), () => {
      if (countingAtoms) checkpointSummariesAtomUpdates += 1;
    }),
    registry.subscribe(detailAtoms.runStopAtom(ref), () => {
      if (countingAtoms) runStopAtomUpdates += 1;
    }),
    registry.subscribe(detailAtoms.sequenceAtom(ref), () => {
      if (countingAtoms) sequenceAtomUpdates += 1;
    }),
  ];

  // Feed derivation tracking on loud threadAtom (matches current mobile ThreadRouteScreen wiring)
  const feedCache = createThreadFeedCache();
  const resolveTurnThreadTargets = createTurnThreadTargetsCache();
  let feedDerivationMs = 0;
  let lastTargets: ReadonlyMap<unknown, unknown> | null = null;
  let turnThreadTargetsMapChanges = 0;
  const runFeedDerivation = (projection: OrchestrationV2ThreadProjection) => {
    const t0 = performance.now();
    const feed = buildThreadFeed(projection.visibleTurnItems, {
      attempts: projection.attempts,
      nodes: projection.nodes,
      cache: feedCache,
    });
    const latestRunEntry = projection.runs[projection.runs.length - 1];
    const latestRun = latestRunEntry
      ? {
          runId: latestRunEntry.id,
          status: latestRunEntry.status,
          startedAt: latestRunEntry.startedAt ? String(latestRunEntry.startedAt) : null,
          completedAt: latestRunEntry.completedAt ? String(latestRunEntry.completedAt) : null,
        }
      : null;
    threadFeedCompactionLabels(feed);
    deriveThreadFeedPresentation(
      feed,
      latestRun,
      new Set(),
      new Set(),
      null,
      false,
      feedCache,
    );
    failedFeedRunIds(feed, latestRun);
    const targets = resolveTurnThreadTargets(feed);
    if (lastTargets !== null && targets !== lastTargets) {
      turnThreadTargetsMapChanges += 1;
    }
    lastTargets = targets;
    feedDerivationMs += performance.now() - t0;
  };

  let snapshotsDuringLive = 0;
  let directEventsDuringLive = 0;
  let coldOpenMs = 0;
  let pageBackMs = 0;
  let liveStreamMs = 0;
  let loadedLinesAfterPages = 0;
  let loadedTurnItems = 0;
  const childStatusRoundSnapshots: Array<number> = [];
  let childExcerptRoundSnapshots = 0;
  let unrelatedChildRoundSnapshots = 0;
  let coordinatorChildListReused = false;
  let childTickTargetsMapChanges = 0;
  let bottomItemBeforeChildTicks: string | null = null;
  let bottomItemAfterChildTicks: string | null = null;
  let visibleItemsBeforeChildTicks = 0;
  let visibleItemsAfterChildTicks = 0;

  const program = Effect.scoped(
    Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(fixture.host.socket);
      // Subscribe to cards (populates threadRegistry own + child cards just like the real phone app)
      const shellFiber = yield* subscribeGoat2Shell(
        wire,
        {},
        { cursorStore: createGoat2ShellCursorStore() },
      ).pipe(Stream.runDrain, Effect.forkScoped);

      const cursorStore = createGoat2ThreadCursorStore();
      const itemQueue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      const tOpen0 = performance.now();
      const threadFiber = yield* subscribeGoat2Thread(
        wire,
        { threadId, acceptBoundedSnapshot: true },
        {
          cursorStore,
          textAppendBatchMs: 0, // deterministic flush on each text batch tick
          ...timedThreadPersistence,
        },
      ).pipe(
        Stream.runForEach((item) => Queue.offer(itemQueue, item)),
        Effect.forkScoped,
      );

      // Wait until initial synchronized arrives (and drain any queued card snapshots)
      let state: EnvironmentThreadState = EMPTY_ENVIRONMENT_THREAD_STATE;
      while (true) {
        const item = yield* Queue.take(itemQueue);
        state = applyStreamItem(state, item);
        registry.set(threadStateAtom, AsyncResult.success(state));
        if (item.kind === "synchronized") break;
      }
      coldOpenMs = performance.now() - tOpen0;

      const drainQueue = Effect.gen(function* () {
        while (true) {
          const maybe = yield* Queue.poll(itemQueue);
          if (maybe._tag === "None") break;
          state = applyStreamItem(state, maybe.value);
          registry.set(threadStateAtom, AsyncResult.success(state));
        }
      });
      yield* Effect.promise(() => flushMicrotasks(4));
      yield* drainQueue;

      // Page back history to build a genuinely long open thread (~1,530 lines / ~900 items)
      const tPage0 = performance.now();
      for (let p = 0; p < options.pagesToLoad; p++) {
        const res = yield* loadEarlierGoat2ThreadHistory(wire, { threadId, limit: 100 });
        if (res._tag !== "loaded") break;
        yield* Effect.promise(() => flushMicrotasks(2));
        yield* drainQueue;
      }
      pageBackMs = performance.now() - tPage0;

      const loadedProjection = Option.getOrNull(state.data);
      loadedTurnItems = loadedProjection?.turnItems.length ?? 0;
      loadedLinesAfterPages =
        cursorStore.get("env-long-perf", fixture.log.threadId)?.state.lines.length ?? 0;

      // Ensure both subscribe_cards and subscribe_thread are registered before starting live replay
      for (let w = 0; w < 20 && fixture.getSubIds().cardsSubId === null; w++) {
        yield* Effect.promise(() => flushMicrotasks(2));
      }
      expect(fixture.getSubIds().cardsSubId).not.toBeNull();
      expect(fixture.getSubIds().threadSubId).not.toBeNull();

      // Seed feed derivation cache before live burst
      if (loadedProjection) runFeedDerivation(loadedProjection);

      // Reset counters before measuring live streaming burst
      saveBaselineCalls = 0;
      saveBaselineMs = 0;
      feedDerivationMs = 0;
      turnThreadTargetsMapChanges = 0;
      countingAtoms = true;

      const script = buildLiveStreamingScript(fixture.log, {
        toolCount: options.toolCount,
        textChunkCount: options.textChunkCount,
        childCardUpdates: options.childCardUpdates,
        usageFrames: 4,
      });

      const drainAvailable = Effect.gen(function* () {
        while (true) {
          const maybe = yield* Queue.poll(itemQueue);
          if (maybe._tag === "None") break;
          const item = maybe.value;
          if (item.kind === "snapshot") snapshotsDuringLive += 1;
          else if (item.kind === "event") directEventsDuringLive += 1;
          state = applyStreamItem(state, item);
          registry.set(threadStateAtom, AsyncResult.success(state));
          if (Option.isSome(state.data)) {
            runFeedDerivation(state.data.value);
          }
        }
      });

      const tLive0 = performance.now();
      for (const step of script) {
        fixture.pushStep(step);
        // Yield so wire -> stream -> queue processes each burst realistically (batched per text chunk)
        yield* Effect.promise(() => flushMicrotasks(2));
        yield* drainAvailable;
      }
      // Final settle for any deferred timers
      yield* Effect.promise(() => new Promise<void>((resolve) => setTimeout(resolve, 20)));
      yield* drainAvailable;
      liveStreamMs = performance.now() - tLive0;

      countingAtoms = false;

      // Every child lane ticks in one push/1 cards_changed window, after the live burst. Counts only: each round
      // settles past the 150 ms child snapshot window before it is counted, and nothing here asserts a duration.
      const bottomItem = () => {
        const items = Option.getOrNull(state.data)?.visibleTurnItems ?? [];
        return { id: items.length > 0 ? String(items[items.length - 1]!.sourceItemId) : null, count: items.length };
      };
      const settleRound = Effect.gen(function* () {
        // Past the 150 ms child snapshot window, so a round's snapshot (if any) is emitted when its cards arrive.
        yield* Effect.promise(() => new Promise<void>((resolve) => setTimeout(resolve, 200))); // discipline-allow: test-fixed-sleep waits out the 150 ms child snapshot coalescing window; no deadline and no duration is asserted
        yield* Effect.promise(() => flushMicrotasks(4));
        yield* drainAvailable;
      });
      const pushChildRound = (cards: ReadonlyArray<ThreadCard>, expectSnapshot: boolean) =>
        Effect.gen(function* () {
          const before = snapshotsDuringLive;
          expect(fixture.pushStep({ atMs: 0, kind: "child_card_changed", target: "cards", frame: { type: "cards_changed", cards } })).toBe(true);
          // A round that changes the coordinator's children waits (bounded) for its snapshot before it is counted.
          for (let poll = 0; expectSnapshot && poll < 200 && snapshotsDuringLive === before; poll++) {
            yield* Effect.promise(() => flushMicrotasks(2));
            yield* drainAvailable;
          }
          yield* settleRound;
          return snapshotsDuringLive - before;
        });
      const lanes = fixture.log.childCards;
      expect(lanes.length).toBe(CHILD_LANES);
      let laneSeq = 10_000;
      const laneRound = (patch: (card: ThreadCard, index: number) => Partial<ThreadCard>) => {
        laneSeq += 1;
        const at = new Date(Date.UTC(2026, 11, 6) + laneSeq * 1_000).toISOString();
        return lanes.map(
          (card, index) =>
            ({ ...card, appliedSeq: laneSeq, cardSeq: laneSeq, updatedAt: at, ...patch(card, index) }) as ThreadCard,
        );
      };
      yield* settleRound;
      const liveSnapshots = snapshotsDuringLive;
      const targetsBefore = turnThreadTargetsMapChanges;
      const bottomBefore = bottomItem();
      bottomItemBeforeChildTicks = bottomBefore.id;
      visibleItemsBeforeChildTicks = bottomBefore.count;
      // Round 1: every lane starts a run.
      childStatusRoundSnapshots.push(
        yield* pushChildRound(
          laneRound((_, index) => ({ status: "running", activeRunId: `run_tick_${index + 1}`, latestRunOutcome: null })),
          true,
        ),
      );
      // Rounds 2-6: running lanes only stream excerpts; the coordinator's projection does not change.
      for (let round = 0; round < 5; round++) {
        childExcerptRoundSnapshots += yield* pushChildRound(
          laneRound((_, index) => ({
            status: "running",
            activeRunId: `run_tick_${index + 1}`,
            latestRunOutcome: null,
            latestAnswerExcerpt: `Lane ${index + 1} streaming excerpt ${round + 1}`,
          })),
          false,
        );
      }
      expect(getGoat2ChildCards(wire, coordinatorThreadId)[0]?.latestAnswerExcerpt).toBe("Lane 1 streaming excerpt 5");
      // Another coordinator's 47 lanes tick: this coordinator's child list stays the same array.
      const coordinatorLanes = getGoat2ChildCards(wire, coordinatorThreadId);
      unrelatedChildRoundSnapshots = yield* pushChildRound(
        lanes.map(
          (card, index) =>
            ({
              ...card,
              id: `thr_other_lane_${index + 1}`,
              parent: { ...card.parent!, threadId: "thr_other_coordinator" },
              appliedSeq: laneSeq,
              cardSeq: laneSeq,
            }) as ThreadCard,
        ),
        false,
      );
      coordinatorChildListReused = getGoat2ChildCards(wire, coordinatorThreadId) === coordinatorLanes;
      // Last round: every lane completes.
      childStatusRoundSnapshots.push(
        yield* pushChildRound(
          laneRound(() => ({ status: "idle", activeRunId: undefined, latestRunOutcome: "completed" })),
          true,
        ),
      );
      childTickTargetsMapChanges = turnThreadTargetsMapChanges - targetsBefore;
      const bottomAfter = bottomItem();
      bottomItemAfterChildTicks = bottomAfter.id;
      visibleItemsAfterChildTicks = bottomAfter.count;
      snapshotsDuringLive = liveSnapshots;

      yield* Fiber.interrupt(threadFiber);
      yield* Fiber.interrupt(shellFiber);
    }),
  );

  await Effect.runPromise(program);
  for (const unsub of unsubs) unsub();

  // Markdown preprocessing benchmark across the exact 100 streaming chunks
  const scriptForMd = buildLiveStreamingScript(fixture.log, {
    toolCount: 0,
    textChunkCount: options.textChunkCount,
    childCardUpdates: 0,
    usageFrames: 0,
  });
  const textDeltas = scriptForMd.filter(
    (s) => s.kind === "text_append" && s.frame.streamKind === "assistant_text",
  );
  let accumulated = "";
  let markdown100ChunksMs = 0;
  let markdownMaxChunkMs = 0;
  const dummyEmbedLabel = (href: string) => (href.endsWith(".pdf") ? "Document.pdf" : null);

  clearMarkdownCachesForTesting();
  for (const delta of textDeltas) {
    accumulated += String(delta.frame.text);
    const t0 = performance.now();
    // Exact per-chunk sequence executed by LiveAssistantMarkdownContent -> AssistantMarkdownBlocks -> MobileEnrichedMarkdownText:
    hasWideMarkdownBlock(accumulated); // LiveAssistantMarkdownContent
    const blocks = splitMarkdownDetails(accumulated);
    for (const block of blocks) {
      if (block.kind === "details") continue;
      for (const tplSeg of splitCodexArtifactTemplateMarkdown(block.markdown)) {
        if (tplSeg.kind === "artifact-template") continue;
        for (const piece of splitLiveVisualBlocks(tplSeg.markdown, true)) {
          if (piece.kind !== "markdown") continue;
          const withInsights = markdownWithAssistantInsights(piece.markdown);
          markdownForNativeRenderingWithFileEmbeds(
            withInsights,
            ENRICHED_INLINE_FILE_LINK_REGEX,
            dummyEmbedLabel,
          );
          markdownDocumentImageSources(withInsights); // EnrichedMarkdownText imageRouteKey
        }
      }
    }
    if (blocks.length > 1) {
      markdownReferenceDefinitions(accumulated);
    }
    const elapsed = performance.now() - t0;
    markdown100ChunksMs += elapsed;
    if (elapsed > markdownMaxChunkMs) markdownMaxChunkMs = elapsed;
  }

  return {
    logLinesTotal: fixture.log.lines.length,
    loadedLinesAfterPages,
    loadedTurnItems,
    coldOpenMs,
    pageBackMs,
    liveStreamMs,
    snapshotsDuringLive,
    directEventsDuringLive,
    saveBaselineCalls,
    saveBaselineMs,
    loudThreadAtomUpdates,
    quietThreadAtomUpdates,
    visibleItemsAtomUpdates,
    timelineVisibleItemsAtomUpdates,
    pendingHandoffsAtomUpdates,
    checkpointSummariesAtomUpdates,
    runStopAtomUpdates,
    sequenceAtomUpdates,
    feedDerivationMs,
    turnThreadTargetsMapChanges,
    markdown100ChunksMs,
    markdownMaxChunkMs,
    childLanes: CHILD_LANES,
    childStatusRoundSnapshots,
    childExcerptRoundSnapshots,
    unrelatedChildRoundSnapshots,
    coordinatorChildListReused,
    childTickTargetsMapChanges,
    bottomItemBeforeChildTicks,
    bottomItemAfterChildTicks,
    visibleItemsBeforeChildTicks,
    visibleItemsAfterChildTicks,
  };
}

describe("mobile long-thread performance baseline & regressions", () => {
  it("measures 28,000-line coordinator-scale thread open, page-back, live streaming + tool loop, and markdown preprocessing", async () => {
    const measureRuns = process.env.GOAT2_LONG_THREAD_PERF === "1" ? 3 : 1;
    const runs: LongThreadPerfMetrics[] = [];
    for (let i = 0; i < measureRuns; i++) {
      runs.push(
        await runSingleLongThreadMeasure({
          totalTurns: 2_800,
          pagesToLoad: 15,
          toolCount: 15,
          textChunkCount: 100,
          childCardUpdates: 20,
        }),
      );
    }

    const summary = {
      runs: runs.length,
      logLinesTotal: runs[0]!.logLinesTotal,
      loadedLinesAfterPages: runs[0]!.loadedLinesAfterPages,
      loadedTurnItems: runs[0]!.loadedTurnItems,
      coldOpenMs: Number(median(runs.map((r) => r.coldOpenMs)).toFixed(2)),
      pageBackMs: Number(median(runs.map((r) => r.pageBackMs)).toFixed(2)),
      liveStreamMs: Number(median(runs.map((r) => r.liveStreamMs)).toFixed(2)),
      snapshotsDuringLive: median(runs.map((r) => r.snapshotsDuringLive)),
      directEventsDuringLive: median(runs.map((r) => r.directEventsDuringLive)),
      saveBaselineCalls: median(runs.map((r) => r.saveBaselineCalls)),
      saveBaselineMs: Number(median(runs.map((r) => r.saveBaselineMs)).toFixed(2)),
      loudThreadAtomUpdates: median(runs.map((r) => r.loudThreadAtomUpdates)),
      quietThreadAtomUpdates: median(runs.map((r) => r.quietThreadAtomUpdates)),
      visibleItemsAtomUpdates: median(runs.map((r) => r.visibleItemsAtomUpdates)),
      timelineVisibleItemsAtomUpdates: median(runs.map((r) => r.timelineVisibleItemsAtomUpdates)),
      pendingHandoffsAtomUpdates: median(runs.map((r) => r.pendingHandoffsAtomUpdates)),
      checkpointSummariesAtomUpdates: median(runs.map((r) => r.checkpointSummariesAtomUpdates)),
      runStopAtomUpdates: median(runs.map((r) => r.runStopAtomUpdates)),
      sequenceAtomUpdates: median(runs.map((r) => r.sequenceAtomUpdates)),
      feedDerivationMs: Number(median(runs.map((r) => r.feedDerivationMs)).toFixed(2)),
      turnThreadTargetsMapChanges: median(runs.map((r) => r.turnThreadTargetsMapChanges)),
      markdown100ChunksMs: Number(median(runs.map((r) => r.markdown100ChunksMs)).toFixed(2)),
      markdownMaxChunkMs: Number(median(runs.map((r) => r.markdownMaxChunkMs)).toFixed(2)),
      childLanes: runs[0]!.childLanes,
      childStatusRoundSnapshots: runs[0]!.childStatusRoundSnapshots,
      childExcerptRoundSnapshots: median(runs.map((r) => r.childExcerptRoundSnapshots)),
      unrelatedChildRoundSnapshots: median(runs.map((r) => r.unrelatedChildRoundSnapshots)),
      childTickTargetsMapChanges: median(runs.map((r) => r.childTickTargetsMapChanges)),
    };

    if (process.env.GOAT2_LONG_THREAD_PERF === "1") {
      console.log("LONG_THREAD_PERF_MEDIAN=" + JSON.stringify(summary));
    }

    expect(summary.logLinesTotal).toBeGreaterThanOrEqual(18_000);
    expect(summary.loadedLinesAfterPages).toBeGreaterThanOrEqual(1_500);
    // 47 child lanes ticking together: one coordinator snapshot per status round, none for excerpt-only rounds of
    // running lanes or for another coordinator's lanes, the same child list array, and the bottom of the thread as it was.
    for (const run of runs) {
      expect(run.childLanes).toBe(47);
      expect(run.childStatusRoundSnapshots).toEqual([1, 1]);
      expect(run.childExcerptRoundSnapshots).toBe(0);
      expect(run.unrelatedChildRoundSnapshots).toBe(0);
      expect(run.coordinatorChildListReused).toBe(true);
      expect(run.childTickTargetsMapChanges).toBe(0);
      expect(run.bottomItemBeforeChildTicks).not.toBeNull();
      expect(run.bottomItemAfterChildTicks).toBe(run.bottomItemBeforeChildTicks);
      expect(run.visibleItemsAfterChildTicks).toBe(run.visibleItemsBeforeChildTicks);
    }
  }, 60_000);
});
