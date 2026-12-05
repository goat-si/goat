// Synthetic coordinator-scale long-thread fixture for mobile performance measurement and regression tests.
// Matches the structural scale of a long multi-day coordinator thread (~28,000 log lines, ~2,000 runs,
// ~8,000 turn items, active child threads, tool loops, rich markdown + code + inline file paths + tables + images)
// with zero private content.
import type { Fold, LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import type { HostFrame } from "../frames.ts";
import { makeHostDouble } from "./hostDouble.ts";

export interface LongThreadFixtureOptions {
  /** Number of historical runs to generate (default 2,000 -> ~28,000 log lines, ~8,000 turn items). */
  readonly totalTurns?: number;
  /** Active child threads reporting under this coordinator thread (default 20). */
  readonly childCount?: number;
  /** Number of tool calls per historical turn (default 3 -> 4 items/turn including user + assistant = 5 items). */
  readonly toolsPerTurn?: number;
  /** Whether subscribe_thread simulates compactWindow (3 turns / 128 KiB) when requested (default true). */
  readonly honorCompactWindow?: boolean;
  /** Base thread ID (default "thr_long_coord_fixture"). */
  readonly threadId?: string;
}

export interface LiveStreamingStep {
  readonly atMs: number;
  readonly kind:
    | "thread_event"
    | "item_started"
    | "text_append"
    | "own_card_changed"
    | "child_card_changed"
    | "thread_usage";
  readonly target: "thread" | "cards";
  readonly frame: Record<string, unknown>;
}

export const LONG_THREAD_EPOCH = "ep-long-coord-01";
export const LONG_THREAD_PROJECT_ID = "proj-long-coord-01";

const BASE_TIME_MS = Date.UTC(2026, 11, 5, 0, 0, 0);
const iso = (offsetMs: number) => new Date(BASE_TIME_MS + offsetMs).toISOString();

const SAMPLE_ASSISTANT_PARAGRAPHS = [
  "Checked `apps/mobile/src/features/threads/ThreadFeed.tsx` and `packages/v1/client-runtime/src/goat2/threadMethod.ts`. The `<KeyboardAwareLegendList>` container receives updated `data` references whenever `<ThreadDetailScreen>` re-renders.",
  "Updated the stream projection pipeline in `packages/v1/client-runtime/src/goat2/threadProjection.ts` so completed `<TurnItem>` rows retain structural identity across delta ticks.",
  "Verified unit coverage across `apps/mobile/src/connection/runtime.ts` and `apps/mobile/src/lib/markdownDocument.ts` with synthetic replay traces.",
  "Measured frame timings for `<AssistantMarkdownBlocks>` and `<ThreadWorkLog>` under sustained streaming bursts with active child lanes.",
] as const;

const SAMPLE_CODE_FENCE = [
  "```ts",
  "export function projectTailDelta(prev: ReadonlyArray<Row>, next: Row): ReadonlyArray<Row> {",
  "  if (prev.length === 0) return [next];",
  "  const last = prev[prev.length - 1];",
  "  if (last !== undefined && last.id === next.id) {",
  "    const copy = prev.slice();",
  "    copy[copy.length - 1] = next;",
  "    return copy;",
  "  }",
  "  return [...prev, next];",
  "}",
  "```",
].join("\n");

const SAMPLE_TABLE = [
  "| Metric | Baseline | Target | Notes |",
  "|---|---:|---:|---|",
  "| React commits / tick | 4 | 1 | Leaf-only subscription |",
  "| Remark AST passes / tick | 8 | 1 | Single-pass streaming cache |",
  "| Baseline stringify ms | 18.4 | 0.0 | Throttled and over-cap skipped |",
].join("\n");

function makeAssistantMarkdown(turnIndex: number): string {
  const p1 = SAMPLE_ASSISTANT_PARAGRAPHS[turnIndex % SAMPLE_ASSISTANT_PARAGRAPHS.length]!;
  const p2 = SAMPLE_ASSISTANT_PARAGRAPHS[(turnIndex + 1) % SAMPLE_ASSISTANT_PARAGRAPHS.length]!;
  const parts = [`### Turn ${turnIndex + 1} summary`, "", p1, "", p2];
  if (turnIndex % 3 === 0) {
    parts.push("", SAMPLE_CODE_FENCE);
  }
  if (turnIndex % 5 === 0) {
    parts.push("", SAMPLE_TABLE);
  }
  if (turnIndex % 10 === 0) {
    parts.push("", `![Synthetic capture ${turnIndex}](https://example.invalid/capture-${turnIndex}.png)`);
  }
  return parts.join("\n");
}

function makeStreamingAssistantDocument(): string {
  return [
    "## Live streaming analysis",
    "",
    "Investigating `apps/mobile/src/features/threads/ThreadFeed.tsx` and `apps/mobile/src/native/EnrichedMarkdownText.tsx` while `<KeyboardAwareLegendList>` streams a long coordinator turn.",
    "",
    "### Observed pipeline hotspots",
    "",
    "1. `packages/v1/client-runtime/src/goat2/threadMethod.ts`: `onGoat2ThreadCardChange` emits a full snapshot on every `card_changed` frame carrying an incremented `appliedSeq`.",
    "2. `apps/mobile/src/connection/runtime.ts`: `saveBaseline` runs synchronous `JSON.stringify` on the full `Goat2ThreadState` before checking `MAX_THREAD_BASELINE_BYTES`.",
    "3. `apps/mobile/src/lib/markdownDocument.ts`: `<EnrichedMarkdownText>` invokes multiple full `remark-parse` + `remark-gfm` AST parses on every 100 ms chunk.",
    "",
    SAMPLE_CODE_FENCE,
    "",
    "### Comparison matrix",
    "",
    SAMPLE_TABLE,
    "",
    "Inspecting `packages/v1/client-runtime/src/state/threadDetail.ts` shows `quietThreadAtom`, `timelineVisibleTurnItemsAtom`, and `assistantMessageTextAtom` are already implemented for `<LiveAssistantMarkdownContent>`.",
    "",
    "Checking `<ThreadMediaVisibility>` and `<ShimmeringWorkContent>` inside `apps/mobile/src/features/threads/thread-work-log.tsx` confirms offscreen rows still hold shimmer claims within `drawDistance={500}`.",
    "",
    "![Synthetic flamegraph](https://example.invalid/flamegraph-live.png)",
    "",
    "Next step: isolate each bottleneck into a measured slice with >=3-run before/after medians.",
  ].join("\n");
}

function makeBaseItem(
  threadId: string,
  runId: string,
  id: string,
  ordinal: number,
  at: string,
) {
  return {
    id,
    threadId,
    runId,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: "completed" as const,
    title: null,
    startedAt: at,
    completedAt: at,
    updatedAt: at,
  };
}

function makeCard(
  id: string,
  title: string,
  appliedSeq: number,
  cardSeq: number,
  at: string,
  opts: {
    readonly status?: "idle" | "running";
    readonly activeRunId?: string;
    readonly excerpt?: string;
    readonly parentThreadId?: string;
    readonly childrenRunning?: number;
    readonly childrenTotal?: number;
  } = {},
): ThreadCard {
  const running = opts.status === "running";
  return {
    id,
    kind: "human",
    title,
    projectId: LONG_THREAD_PROJECT_ID,
    botId: null,
    parent: opts.parentThreadId
      ? { threadId: opts.parentThreadId, relationship: "subagent" }
      : null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "claude-opus-5-5" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/workspace/goat2",
    },
    engineRef: null,
    status: running ? "running" : "idle",
    needsYou: null,
    ...(running && opts.activeRunId ? { activeRunId: opts.activeRunId, activeRunStartedAt: at } : {}),
    createdAt: iso(0),
    latestAnswerExcerpt: opts.excerpt ?? `Completed step ${appliedSeq}`,
    children: {
      total: opts.childrenTotal ?? 0,
      running: opts.childrenRunning ?? 0,
      needsYou: 0,
    },
    followUpMode: "steer",
    archivedAt: null,
    lastActivityAt: at,
    updatedAt: at,
    epoch: LONG_THREAD_EPOCH,
    appliedSeq,
    cardSeq,
  } as ThreadCard;
}

function makeFold(inputs: number, runs: number, items: number): Fold {
  return {
    activeRunId: null,
    activeRunInputIds: [],
    activeRunReachedEngine: false,
    queuedInputs: [],
    heldInputs: [],
    openRequests: [],
    runningChildIds: [],
    lastRunOutcome: "completed",
    counters: { inputs, runs, items },
    nativeAgentsFrom: 1,
  } as unknown as Fold;
}

export function buildLongThreadLog(options: LongThreadFixtureOptions = {}) {
  const threadId = options.threadId ?? "thr_long_coord_fixture";
  const totalTurns = options.totalTurns ?? 2_000;
  const toolsPerTurn = options.toolsPerTurn ?? 3;
  const childCount = options.childCount ?? 20;

  const lines: LogLine[] = [];
  let seq = 0;
  let cardSeq = 1;
  let itemCount = 0;

  const pushLine = (body: Omit<LogLine, "v" | "seq" | "at">, at: string, v = 1): LogLine => {
    seq += 1;
    const entry = { ...body, v, seq, at } as LogLine;
    lines.push(entry);
    return entry;
  };

  pushLine(
    {
      type: "thread.created",
      kind: "human",
      title: "Synthetic Long Coordinator Thread",
      projectId: LONG_THREAD_PROJECT_ID,
      botId: null,
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "claude-opus-5-5" },
        runtimeMode: "full-access",
        cwd: "/Users/dev/workspace/goat2",
      },
      followUpMode: "steer",
    } as Omit<LogLine, "v" | "seq" | "at">,
    iso(0),
  );

  for (let t = 0; t < totalTurns; t++) {
    const turnOffsetMs = (t + 1) * 30_000;
    const atStart = iso(turnOffsetMs);
    const atEnd = iso(turnOffsetMs + 15_000);
    const runId = `run_${String(t + 1).padStart(5, "0")}`;
    const inputId = `in_${String(t + 1).padStart(5, "0")}`;
    let ordinal = 0;

    pushLine(
      {
        type: "input.accepted",
        inputId,
        from: { kind: "human" },
        mode: "steer",
        text: `Coordinate slice ${t + 1}: check status of active lanes and verify regression tests.`,
        clientRequestId: `req_${t + 1}`,
        startsRun: true,
      } as Omit<LogLine, "v" | "seq" | "at">,
      atStart,
    );

    pushLine(
      {
        type: "run.started",
        runId,
        inputIds: [inputId],
        generation: 1,
        engineRef: null,
      } as Omit<LogLine, "v" | "seq" | "at">,
      atStart,
    );

    pushLine(
      {
        type: "input.delivered",
        inputId,
        runId,
        as: "turn",
        outcome: "accepted",
      } as Omit<LogLine, "v" | "seq" | "at">,
      atStart,
    );

    itemCount += 1;
    pushLine(
      {
        type: "item.completed",
        runId,
        item: {
          ...makeBaseItem(threadId, runId, `${runId}:user`, ordinal++, atStart),
          type: "user_message",
          createdBy: "user",
          creationSource: "web",
          inputIntent: "message",
          messageId: `msg_u_${t + 1}`,
          text: `Coordinate slice ${t + 1}: check status of active lanes and verify regression tests.`,
          attachments: [],
        } as TurnItem,
      } as Omit<LogLine, "v" | "seq" | "at">,
      atStart,
    );

    // Reasoning item
    itemCount += 1;
    pushLine(
      {
        type: "item.completed",
        runId,
        item: {
          ...makeBaseItem(threadId, runId, `${runId}:reason`, ordinal++, iso(turnOffsetMs + 2_000)),
          type: "reasoning",
          text: `Checking status of slice ${t + 1} across ${childCount} lanes before summarizing results.`,
        } as TurnItem,
      } as Omit<LogLine, "v" | "seq" | "at">,
      iso(turnOffsetMs + 2_000),
    );

    // Tool items
    for (let k = 0; k < toolsPerTurn; k++) {
      const toolAt = iso(turnOffsetMs + 3_000 + k * 2_000);
      itemCount += 1;
      const toolKind = (t + k) % 3;
      const toolItem: TurnItem =
        toolKind === 0
          ? ({
              ...makeBaseItem(threadId, runId, `${runId}:cmd_${k}`, ordinal++, toolAt),
              type: "command_execution",
              title: `Run check ${k + 1}`,
              input: `pnpm --filter @goat/mobile test -- slice_${t}_${k}`,
              output: `PASS slice_${t}_${k}.test.ts (12 tests, 42ms)`,
              exitCode: 0,
            } as TurnItem)
          : toolKind === 1
            ? ({
                ...makeBaseItem(threadId, runId, `${runId}:tool_${k}`, ordinal++, toolAt),
                type: "dynamic_tool",
                title: `Inspect thread status ${k + 1}`,
                toolName: "goat.thread_status",
                input: { threadId: `thr_child_${(t + k) % childCount}` },
                outputOmitted: false,
              } as TurnItem)
            : ({
                ...makeBaseItem(threadId, runId, `${runId}:fc_${k}`, ordinal++, toolAt),
                type: "file_change",
                title: `Edit module ${k + 1}`,
                fileName: `apps/mobile/src/features/threads/module_${k}.ts`,
                diffStr: `@@ -10,2 +10,3 @@\n-const prev = 1;\n+const next = ${t};\n`,
              } as TurnItem);

      pushLine(
        {
          type: "item.completed",
          runId,
          item: toolItem,
        } as Omit<LogLine, "v" | "seq" | "at">,
        toolAt,
      );
    }

    const answerText = makeAssistantMarkdown(t);
    itemCount += 1;
    pushLine(
      {
        type: "item.completed",
        runId,
        item: {
          ...makeBaseItem(threadId, runId, `${runId}:asst`, ordinal++, atEnd),
          type: "assistant_message",
          messageId: `msg_a_${t + 1}`,
          text: answerText,
          attachments: [],
          streaming: false,
        } as TurnItem,
      } as Omit<LogLine, "v" | "seq" | "at">,
      atEnd,
    );

    pushLine(
      {
        type: "run.finished",
        runId,
        outcome: "completed",
      } as Omit<LogLine, "v" | "seq" | "at">,
      atEnd,
    );

    // Emit periodic checkpoint every 10 turns (matches goat2 host cadence).
    if ((t + 1) % 10 === 0) {
      cardSeq += 1;
      const cpCard = makeCard(threadId, "Synthetic Long Coordinator Thread", seq + 1, cardSeq, atEnd, {
        status: "idle",
        excerpt: answerText.slice(0, 140),
        childrenRunning: Math.min(childCount, 8),
        childrenTotal: childCount,
      });
      pushLine(
        {
          type: "checkpoint",
          card: cpCard,
          fold: makeFold(t + 1, t + 1, itemCount),
        } as Omit<LogLine, "v" | "seq" | "at">,
        atEnd,
        3,
      );
    }
  }

  const finalAt = iso((totalTurns + 1) * 30_000);
  cardSeq += 1;
  const mainCard = makeCard(threadId, "Synthetic Long Coordinator Thread", seq, cardSeq, finalAt, {
    status: "idle",
    excerpt: `Completed ${totalTurns} synthetic turns`,
    childrenRunning: Math.min(childCount, 8),
    childrenTotal: childCount,
  });

  const childCards: ThreadCard[] = Array.from({ length: childCount }, (_, index) =>
    makeCard(
      `thr_child_${String(index + 1).padStart(2, "0")}`,
      `Synthetic lane worker ${index + 1}`,
      100 + index,
      10 + index,
      finalAt,
      {
        status: index < 8 ? "running" : "idle",
        ...(index < 8 ? { activeRunId: `run_child_${index + 1}` } : {}),
        parentThreadId: threadId,
        excerpt: `Lane ${index + 1} running verification suite`,
      },
    ),
  );

  return {
    threadId,
    epoch: LONG_THREAD_EPOCH,
    lines,
    totalTurns,
    totalItems: itemCount,
    mainCard,
    childCards,
    lastSeq: seq,
    lastCardSeq: cardSeq,
  };
}

/**
 * Generates a realistic live streaming script on top of an already-open long thread:
 * - Starts a new active turn
 * - Runs `toolCount` tool cycles (`item_started`, streaming `command_output`, `item.completed`)
 * - Streams a rich coding markdown response in `textChunkCount` 25ms `text_append` chunks
 * - Emits uncoalesced own-thread `card_changed` on every persisted line (exact host PushPolicy behavior)
 * - Interleaves routine child-thread `card_changed` frames (`appliedSeq`/`updatedAt`/`latestAnswerExcerpt`)
 * - Emits periodic `thread_usage` frames
 */
export function buildLiveStreamingScript(
  log: ReturnType<typeof buildLongThreadLog>,
  options: {
    readonly toolCount?: number;
    readonly textChunkCount?: number;
    readonly childCardUpdates?: number;
    readonly usageFrames?: number;
    readonly textIntervalMs?: number;
  } = {},
): ReadonlyArray<LiveStreamingStep> {
  const toolCount = options.toolCount ?? 15;
  const textChunkCount = options.textChunkCount ?? 100;
  const childCardUpdates = options.childCardUpdates ?? 20;
  const usageFrames = options.usageFrames ?? 4;
  const textIntervalMs = options.textIntervalMs ?? 25;

  const steps: LiveStreamingStep[] = [];
  const runId = `run_live_${log.totalTurns + 1}`;
  const inputId = `in_live_${log.totalTurns + 1}`;
  let seq = log.lastSeq;
  let cardSeq = log.lastCardSeq;
  let nowMs = 0;
  let ordinal = 0;

  const pushThreadEventWithOwnCard = (
    body: Omit<LogLine, "v" | "seq" | "at">,
    excerpt: string,
    status: "running" | "idle" = "running",
  ) => {
    seq += 1;
    cardSeq += 1;
    const at = iso((log.totalTurns + 2) * 30_000 + nowMs);
    const line = { ...body, v: 1, seq, at } as LogLine;
    steps.push({
      atMs: nowMs,
      kind: "thread_event",
      target: "thread",
      frame: { type: "thread_event", threadId: log.threadId, line },
    });
    // Exact host behavior: PushPolicy::holds returns false for the focused subscribe_thread,
    // so every persisted log line immediately sends an uncoalesced card_changed frame.
    const nextCard = makeCard(log.threadId, log.mainCard.title, seq, cardSeq, at, {
      status,
      ...(status === "running" ? { activeRunId: runId } : {}),
      excerpt,
      childrenRunning: Math.min(log.childCards.length, 8),
      childrenTotal: log.childCards.length,
    });
    steps.push({
      atMs: nowMs + 1,
      kind: "own_card_changed",
      target: "cards",
      frame: { type: "card_changed", card: nextCard },
    });
  };

  pushThreadEventWithOwnCard(
    {
      type: "input.accepted",
      inputId,
      from: { kind: "human" },
      mode: "steer",
      text: "Profile the mobile long-thread streaming loop and report measured numbers.",
      clientRequestId: "req_live_01",
      startsRun: true,
    } as Omit<LogLine, "v" | "seq" | "at">,
    "Profile the mobile long-thread streaming loop",
  );
  nowMs += 10;

  pushThreadEventWithOwnCard(
    {
      type: "run.started",
      runId,
      inputIds: [inputId],
      generation: 1,
      engineRef: null,
    } as Omit<LogLine, "v" | "seq" | "at">,
    "Running live measurement",
  );
  nowMs += 10;

  pushThreadEventWithOwnCard(
    {
      type: "item.completed",
      runId,
      item: {
        ...makeBaseItem(log.threadId, runId, `${runId}:user`, ordinal++, iso((log.totalTurns + 2) * 30_000 + nowMs)),
        type: "user_message",
        createdBy: "user",
        creationSource: "web",
        inputIntent: "message",
        messageId: `msg_live_u_1`,
        text: "Profile the mobile long-thread streaming loop and report measured numbers.",
        attachments: [],
      } as TurnItem,
    } as Omit<LogLine, "v" | "seq" | "at">,
    "Profile the mobile long-thread streaming loop",
  );
  nowMs += 20;

  // Tool burst (15 tools with item_started, streaming tool output, item.completed + own card_changed)
  for (let i = 0; i < toolCount; i++) {
    const toolId = `${runId}:tool_${i}`;
    const toolAt = iso((log.totalTurns + 2) * 30_000 + nowMs);
    steps.push({
      atMs: nowMs,
      kind: "item_started",
      target: "thread",
      frame: {
        type: "item_started",
        threadId: log.threadId,
        runId,
        item: {
          ...makeBaseItem(log.threadId, runId, toolId, ordinal, toolAt),
          status: "running",
          completedAt: null,
          type: "command_execution",
          title: `Profile step ${i + 1}`,
          input: `node scripts/measure.mjs --step ${i + 1}`,
          output: "",
        },
      },
    });
    nowMs += 25;
    steps.push({
      atMs: nowMs,
      kind: "text_append",
      target: "thread",
      frame: {
        type: "text_append",
        threadId: log.threadId,
        itemId: toolId,
        streamKind: "command_output",
        offset: 0,
        text: `step ${i + 1}: collected 120 samples, median 16.4 ms\n`,
      },
    });
    nowMs += 30;
    pushThreadEventWithOwnCard(
      {
        type: "item.completed",
        runId,
        item: {
          ...makeBaseItem(log.threadId, runId, toolId, ordinal++, iso((log.totalTurns + 2) * 30_000 + nowMs)),
          type: "command_execution",
          title: `Profile step ${i + 1}`,
          input: `node scripts/measure.mjs --step ${i + 1}`,
          output: `step ${i + 1}: collected 120 samples, median 16.4 ms\n`,
          exitCode: 0,
        } as TurnItem,
      } as Omit<LogLine, "v" | "seq" | "at">,
      `Completed tool step ${i + 1}`,
    );
    nowMs += 25;
  }

  // Stream rich assistant markdown across textChunkCount 25ms chunks
  const fullMarkdown = makeStreamingAssistantDocument();
  const assistantItemId = `${runId}:asst`;
  const assistantStartAt = iso((log.totalTurns + 2) * 30_000 + nowMs);
  steps.push({
    atMs: nowMs,
    kind: "item_started",
    target: "thread",
    frame: {
      type: "item_started",
      threadId: log.threadId,
      runId,
      item: {
        ...makeBaseItem(log.threadId, runId, assistantItemId, ordinal, assistantStartAt),
        status: "running",
        completedAt: null,
        type: "assistant_message",
        messageId: `msg_live_a_1`,
        text: "",
        attachments: [],
      },
    },
  });
  nowMs += textIntervalMs;

  const chunkSize = Math.max(1, Math.ceil(fullMarkdown.length / textChunkCount));
  let offset = 0;
  let childUpdateIdx = 0;
  let usageIdx = 0;
  const childEveryChunks = Math.max(1, Math.floor(textChunkCount / Math.max(1, childCardUpdates)));
  const usageEveryChunks = Math.max(1, Math.floor(textChunkCount / Math.max(1, usageFrames)));

  for (let c = 0; c < textChunkCount && offset < fullMarkdown.length; c++) {
    const piece = fullMarkdown.slice(offset, offset + chunkSize);
    steps.push({
      atMs: nowMs,
      kind: "text_append",
      target: "thread",
      frame: {
        type: "text_append",
        threadId: log.threadId,
        itemId: assistantItemId,
        streamKind: "assistant_text",
        offset,
        text: piece,
      },
    });
    offset += piece.length;

    // Interleave routine child thread card updates (appliedSeq/updatedAt/excerpt) during streaming
    if (
      childUpdateIdx < childCardUpdates &&
      log.childCards.length > 0 &&
      (c + 1) % childEveryChunks === 0
    ) {
      const childIndex = childUpdateIdx % Math.min(log.childCards.length, 8);
      const baseChild = log.childCards[childIndex]!;
      childUpdateIdx += 1;
      const childAt = iso((log.totalTurns + 2) * 30_000 + nowMs + 5);
      const updatedChild = {
        ...baseChild,
        appliedSeq: baseChild.appliedSeq + childUpdateIdx,
        cardSeq: baseChild.cardSeq + childUpdateIdx,
        updatedAt: childAt,
        lastActivityAt: childAt,
        latestAnswerExcerpt: `Lane ${childIndex + 1} streaming output step ${childUpdateIdx}`,
      } as ThreadCard;
      steps.push({
        atMs: nowMs + 5,
        kind: "child_card_changed",
        target: "cards",
        frame: { type: "card_changed", card: updatedChild },
      });
    }

    // Interleave periodic thread_usage frames
    if (usageIdx < usageFrames && (c + 1) % usageEveryChunks === 0) {
      usageIdx += 1;
      steps.push({
        atMs: nowMs + 8,
        kind: "thread_usage",
        target: "thread",
        frame: {
          type: "thread_usage",
          threadId: log.threadId,
          usage: {
            usedTokens: 672_000 + usageIdx * 512,
            totalProcessedTokens: 3_050_000_000 + usageIdx * 512,
            maxTokens: 950_000,
            inputTokens: 670_000,
            cachedInputTokens: 660_000,
            outputTokens: 2_000 + usageIdx * 512,
          },
          updatedAt: iso((log.totalTurns + 2) * 30_000 + nowMs + 8),
        },
      });
    }

    nowMs += textIntervalMs;
  }

  // Finalize assistant message + run
  pushThreadEventWithOwnCard(
    {
      type: "item.completed",
      runId,
      item: {
        ...makeBaseItem(log.threadId, runId, assistantItemId, ordinal++, iso((log.totalTurns + 2) * 30_000 + nowMs)),
        type: "assistant_message",
        messageId: `msg_live_a_1`,
        text: fullMarkdown,
        attachments: [],
        streaming: false,
      } as TurnItem,
    } as Omit<LogLine, "v" | "seq" | "at">,
    fullMarkdown.slice(0, 140),
  );
  nowMs += 20;

  pushThreadEventWithOwnCard(
    {
      type: "run.finished",
      runId,
      outcome: "completed",
    } as Omit<LogLine, "v" | "seq" | "at">,
    fullMarkdown.slice(0, 140),
    "idle",
  );

  return steps;
}

/** Simulates goat2-host-ws scan_fresh_tail for compactWindow (3 turns / 128 KiB) vs default (10 turns / 1 MiB). */
export function sliceInitialReplayLines(
  lines: ReadonlyArray<LogLine>,
  compactWindow: boolean,
): ReadonlyArray<LogLine> {
  const maxTurns = compactWindow ? 3 : 10;
  const maxBytes = compactWindow ? 128 * 1024 : 1024 * 1024;
  let turnsSeen = 0;
  let bytes = 0;
  let start = lines.length;
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i]!;
    const size = JSON.stringify(line).length;
    if (start < lines.length && turnsSeen >= maxTurns) break;
    if (start < lines.length && turnsSeen >= 1 && bytes + size > maxBytes) break;
    bytes += size;
    start = i;
    if (line.type === "run.started") {
      turnsSeen += 1;
    }
  }
  return lines.slice(start);
}

/** Creates an in-memory HostDouble serving the long-thread fixture over the exact GOAT 2 wire protocol. */
export function makeLongThreadHostDouble(options: LongThreadFixtureOptions = {}) {
  const log = buildLongThreadLog(options);
  const honorCompactWindow = options.honorCompactWindow ?? true;
  let cardsSubId: string | null = null;
  let threadSubId: string | null = null;

  const host = makeHostDouble({
    hello: {
      type: "phone_hello",
      hello: {
        protocolVersion: 1,
        minProtocolVersion: 1,
        capabilities: ["push/1"],
        hostVersion: "2.0.0-perf-fixture",
      },
      environmentId: "env-long-perf",
      label: "Perf Host",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
    },
    subscriptions: {
      subscribe_projects: [{ type: "projects", projects: [] } as never],
      subscribe_inbox: [{ type: "inbox", items: [] } as never],
      subscribe_cards: (frame) => {
        cardsSubId = frame.subId;
        const frames: Array<Record<string, unknown>> = [
          { type: "card_changed", card: log.mainCard },
          ...log.childCards.map((card) => ({ type: "card_changed" as const, card })),
          {
            type: "cards_caught_up",
            cursor: { epoch: log.epoch, cardSeq: log.lastCardSeq },
          },
        ];
        return frames as never;
      },
      subscribe_thread: (frame) => {
        threadSubId = frame.subId;
        const compact = honorCompactWindow && frame.compactWindow === true;
        const replay = sliceInitialReplayLines(log.lines, compact);
        const batchSize = 128;
        const out: Array<Record<string, unknown>> = [];
        if (frame.acceptBatches === true) {
          for (let i = 0; i < replay.length; i += batchSize) {
            out.push({
              type: "thread_event_batch",
              threadId: log.threadId,
              lines: replay.slice(i, i + batchSize),
            });
          }
        } else {
          for (const line of replay) {
            out.push({ type: "thread_event", threadId: log.threadId, line });
          }
        }
        out.push({
          type: "thread_caught_up",
          threadId: log.threadId,
          cursor: { epoch: log.epoch, seq: log.lastSeq },
          card: log.mainCard,
        });
        return out as never;
      },
    },
    read: (frame) => {
      if (frame.type !== "read_page") return undefined;
      const before = frame.before;
      const limit = Math.max(1, Math.min(256, frame.limit));
      // Lines have 1-based contiguous seqs; index = seq - 1.
      const endIndex = Math.max(0, Math.min(log.lines.length, before - 1));
      const startIndex = Math.max(0, endIndex - limit);
      const pageLines = log.lines.slice(startIndex, endIndex);
      return {
        type: "page",
        reqId: frame.reqId,
        threadId: frame.threadId,
        lines: pageLines,
        hasMore: startIndex > 0,
      } as HostFrame;
    },
  });

  const pushStep = (step: LiveStreamingStep) => {
    const subId = step.target === "cards" ? cardsSubId : threadSubId;
    if (!subId) return false;
    host.push({ ...step.frame, subId });
    return true;
  };

  return {
    log,
    host,
    pushStep,
    getSubIds: () => ({ cardsSubId, threadSubId }),
  };
}
