import { describe, expect, it } from "@effect/vitest";
import {
  CheckpointId,
  CheckpointRef,
  CheckpointScopeId,
  ContextHandoffId,
  ContextTransferId,
  EventId,
  MessageId,
  NodeId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  RunId,
  TurnItemId,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2TurnItem,
} from "@goat/contracts";

import {
  buildBoundedThreadProjection,
  COMPACT_OLDER_THREAD_USER_TURN_LIMIT,
  COMPACT_THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT,
  COMPACT_THREAD_HISTORY_PAGE_POLICY,
  deferWorkHistoryRows,
  isThreadHistoryUserTurn,
  olderThreadHistoryBasePolicy,
  selectHistoryPageFromCursor,
  THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT,
  threadHistoryInlineWorkItemLimit,
  threadHistoryPagePolicy,
} from "./threadHistoryPaging.ts";
import { makeRow, makeTurnStart, NOW, THREAD } from "./threadHistoryPaging.testkit.ts";
import {
  projectDomainEventForWire,
  projectSubagentForWire,
  projectThreadProjectionForWire,
  projectTurnItemForDetail,
  projectTurnItemForWire,
} from "./WireProjection.ts";

const PROVIDER = ProviderInstanceId.make("codex");
const DRIVER = ProviderDriverKind.make("codex");
const PROVIDER_THREAD = ProviderThreadId.make("provider-thread-compact");

function makeProjection(
  visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
): OrchestrationV2ThreadProjection {
  return {
    thread: {
      id: THREAD,
      projectId: "project-1",
      title: "Compact mobile pagination thread",
      createdAt: NOW,
      updatedAt: NOW,
      archivedAt: null,
      deletedAt: null,
      worktreePath: null,
      branch: null,
      providerInstanceId: PROVIDER,
      modelSelection: { instanceId: PROVIDER, model: "gpt-5.4" },
      runtimeMode: "full-access",
      interactionMode: "default",
      createdBy: "user",
      creationSource: "mobile",
      parentThreadId: null,
      forkedFrom: null,
      origin: null,
      lastVisitedAt: null,
      snoozedUntil: null,
      settledOverride: null,
      pinnedAt: null,
      goal: null,
      pullRequests: [],
    },
    runs: [],
    attempts: [],
    nodes: [],
    messages: [],
    turnItems: visibleTurnItems.map((row) => row.item),
    visibleTurnItems: [...visibleTurnItems],
    plans: [],
    checkpointScopes: [],
    checkpoints: [],
    contextHandoffs: [],
    contextTransfers: [],
    runtimeRequests: [],
    providerThreads: [],
    providerSessions: [],
    providerTurns: [],
    subagents: [],
    updatedAt: NOW,
  } as unknown as OrchestrationV2ThreadProjection;
}

function buildHeavyCoordinator250TurnFixture() {
  const TURN_COUNT = 250;
  const TOOLS_PER_TURN = 50;
  const HANDOFF_COUNT = 100;
  const SUBAGENT_COUNT = 100;

  const runs: Array<Record<string, unknown>> = [];
  const attempts: Array<Record<string, unknown>> = [];
  const nodes: Array<Record<string, unknown>> = [];
  const subagents: Array<Record<string, unknown>> = [];
  const providerTurns: Array<Record<string, unknown>> = [];
  const messages: Array<Record<string, unknown>> = [];
  const checkpointScopes: Array<Record<string, unknown>> = [];
  const checkpoints: Array<Record<string, unknown>> = [];
  const contextHandoffs: Array<Record<string, unknown>> = [];
  const contextTransfers: Array<Record<string, unknown>> = [];
  const visibleTurnItems: OrchestrationV2ProjectedTurnItem[] = [];

  // Workflow coordinator script outside the recent window must stay retained.
  messages.push({
    id: MessageId.make("msg-workflow-script"),
    threadId: THREAD,
    runId: RunId.make("run-0"),
    nodeId: null,
    role: "user",
    text: "Coordinator workflow script",
    attachments: [],
    streaming: false,
    createdBy: "agent",
    creationSource: "provider",
    createdAt: NOW,
    updatedAt: NOW,
    workflowScript: true,
  });

  // Initial baseline checkpoint (runId === null, ordinalWithinScope === 0, status === 'ready') must stay retained.
  const baselineScopeId = CheckpointScopeId.make("scope-baseline");
  checkpointScopes.push({
    id: baselineScopeId,
    threadId: THREAD,
    runId: null,
    nodeId: NodeId.make("node-root-0"),
    parentScopeId: null,
    providerThreadId: PROVIDER_THREAD,
    kind: "root_run",
    ordinalWithinParent: 0,
    createdAt: NOW,
  });
  checkpoints.push({
    id: CheckpointId.make("cp-baseline"),
    threadId: THREAD,
    scopeId: baselineScopeId,
    runId: null,
    nodeId: NodeId.make("node-root-0"),
    parentCheckpointId: null,
    ordinalWithinScope: 0,
    appRunOrdinal: null,
    ref: CheckpointRef.make("refs/goat/checkpoints/baseline"),
    status: "ready",
    files: [{ path: "README.md", kind: "modified", additions: 1, deletions: 0 }],
    capturedAt: NOW,
  });

  let ordinal = 1;
  const subagentTurns = new Set<number>(
    Array.from({ length: SUBAGENT_COUNT }, (_, idx) =>
      Math.min(TURN_COUNT - 1, Math.floor(((idx + 1) * TURN_COUNT) / SUBAGENT_COUNT) - 1),
    ),
  );
  // Ensure the final turn (249) has a subagent so we verify wire truncation in the retained tail.
  subagentTurns.add(TURN_COUNT - 1);

  for (let turn = 0; turn < TURN_COUNT; turn += 1) {
    const runId = RunId.make(`run-${turn}`);
    const attemptId = RunAttemptId.make(`attempt-${turn}`);
    const rootNodeId = NodeId.make(`node-root-${turn}`);
    const toolNodeId = NodeId.make(`node-tool-${turn}`);
    const providerTurnId = ProviderTurnId.make(`pturn-${turn}`);
    const userMessageId = MessageId.make(`msg-user-${turn}`);
    const assistantMessageId = MessageId.make(`msg-assistant-${turn}`);
    const scopeId = CheckpointScopeId.make(`scope-${turn}`);
    const checkpointId = CheckpointId.make(`cp-${turn}`);

    runs.push({
      id: runId,
      threadId: THREAD,
      ordinal: turn + 1,
      providerInstanceId: PROVIDER,
      modelSelection: { instanceId: PROVIDER, model: "gpt-5.4" },
      providerThreadId: PROVIDER_THREAD,
      userMessageId,
      rootNodeId,
      activeAttemptId: attemptId,
      status: "completed",
      requestedAt: NOW,
      startedAt: NOW,
      completedAt: NOW,
      checkpointId,
      contextHandoffId: null,
    });
    attempts.push({
      id: attemptId,
      threadId: THREAD,
      runId,
      attemptOrdinal: 1,
      rootNodeId,
      providerThreadId: PROVIDER_THREAD,
      status: "completed",
      startedAt: NOW,
      completedAt: NOW,
    });
    nodes.push(
      {
        id: rootNodeId,
        threadId: THREAD,
        runId,
        parentNodeId: null,
        rootNodeId,
        kind: "root_run",
        status: "completed",
        startedAt: NOW,
        completedAt: NOW,
      },
      {
        id: toolNodeId,
        threadId: THREAD,
        runId,
        parentNodeId: rootNodeId,
        rootNodeId,
        kind: "tool_call",
        status: "completed",
        startedAt: NOW,
        completedAt: NOW,
      },
    );
    providerTurns.push({
      id: providerTurnId,
      threadId: THREAD,
      providerThreadId: PROVIDER_THREAD,
      runAttemptId: attemptId,
      nodeId: rootNodeId,
      ordinal: turn + 1,
      status: "completed",
      startedAt: NOW,
      completedAt: NOW,
    });
    checkpointScopes.push({
      id: scopeId,
      threadId: THREAD,
      runId,
      nodeId: rootNodeId,
      parentScopeId: null,
      providerThreadId: PROVIDER_THREAD,
      kind: "root_run",
      ordinalWithinParent: turn + 1,
      createdAt: NOW,
    });
    checkpoints.push({
      id: checkpointId,
      threadId: THREAD,
      scopeId,
      runId,
      nodeId: rootNodeId,
      parentCheckpointId: null,
      ordinalWithinScope: 1,
      appRunOrdinal: turn + 1,
      ref: CheckpointRef.make(`refs/goat/checkpoints/turn-${turn}`),
      status: "ready",
      files: [{ path: `src/turn-${turn}.ts`, kind: "modified", additions: 5, deletions: 2 }],
      capturedAt: NOW,
    });

    messages.push(
      {
        id: userMessageId,
        threadId: THREAD,
        runId,
        nodeId: rootNodeId,
        role: "user",
        text: `Turn ${turn}: coordinate wave ${turn}`,
        attachments: [],
        streaming: false,
        createdBy: "user",
        creationSource: "mobile",
        createdAt: NOW,
        updatedAt: NOW,
        ...(turn < TURN_COUNT - 5
          ? {
              delegatedCompletion: {
                batchId: `batch-${turn}`,
                entries: [],
              },
            }
          : {}),
      },
      {
        id: assistantMessageId,
        threadId: THREAD,
        runId,
        nodeId: rootNodeId,
        role: "assistant",
        text: `Completed wave ${turn} across worker lanes.`,
        attachments: [],
        streaming: false,
        createdBy: "agent",
        creationSource: "provider",
        createdAt: NOW,
        updatedAt: NOW,
      },
    );

    const userRow: OrchestrationV2ProjectedTurnItem = {
      position: visibleTurnItems.length,
      visibility: "local",
      sourceThreadId: THREAD,
      sourceItemId: TurnItemId.make(`item-user-${turn}`),
      item: {
        id: TurnItemId.make(`item-user-${turn}`),
        type: "user_message",
        threadId: THREAD,
        runId,
        nodeId: rootNodeId,
        providerThreadId: PROVIDER_THREAD,
        providerTurnId,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: ordinal++,
        status: "completed",
        title: null,
        messageId: userMessageId,
        inputIntent: "turn_start",
        text: `Turn ${turn}: coordinate wave ${turn}`,
        attachments: [],
        createdBy: "user",
        creationSource: "mobile",
        startedAt: NOW,
        completedAt: NOW,
        updatedAt: NOW,
      } as OrchestrationV2TurnItem,
    };
    visibleTurnItems.push(userRow);

    for (let toolIndex = 0; toolIndex < TOOLS_PER_TURN; toolIndex += 1) {
      const toolId = TurnItemId.make(`item-tool-${turn}-${toolIndex}`);
      const isOversizedInput = turn === TURN_COUNT - 5 && toolIndex === 0;
      const row = {
        position: visibleTurnItems.length,
        visibility: "local" as const,
        sourceThreadId: THREAD,
        sourceItemId: toolId,
        item: {
          id: toolId,
          type: "command_execution" as const,
          threadId: THREAD,
          runId,
          nodeId: toolNodeId,
          providerThreadId: PROVIDER_THREAD,
          providerTurnId,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: ordinal++,
          status: "completed" as const,
          title: `Tool ${turn}.${toolIndex}`,
          input: isOversizedInput
            ? `bash -lc '${"x".repeat(48_000)}'`
            : `vp test run suite-${turn}-${toolIndex}`,
          output: `output-${turn}-${toolIndex}-${"y".repeat(4_096)}`,
          exitCode: 0,
          startedAt: NOW,
          completedAt: NOW,
          updatedAt: NOW,
          runStatus: "completed",
        },
      };
      visibleTurnItems.push(row as unknown as OrchestrationV2ProjectedTurnItem);
    }

    if (subagentTurns.has(turn)) {
      const subagentId = NodeId.make(`subagent-${turn}`);
      const isTailTurn = turn >= TURN_COUNT - 3;
      const largePrompt = `Subagent prompt ${turn}: ${"p".repeat(64_000)}`;
      const largeProgress = isTailTurn
        ? `Subagent progress ${turn}: completed`
        : `Subagent progress ${turn}: ${"g".repeat(40_000)}`;
      const largeResult = isTailTurn
        ? `Subagent result ${turn}: ok`
        : `Subagent result ${turn}: ${"r".repeat(64_000)}`;
      subagents.push({
        id: subagentId,
        threadId: THREAD,
        runId,
        parentNodeId: rootNodeId,
        origin: "app_owned",
        createdBy: "agent",
        driver: DRIVER,
        providerInstanceId: PROVIDER,
        providerThreadId: null,
        childThreadId: null,
        nativeTaskRef: null,
        prompt: largePrompt,
        title: `Worker ${turn}`,
        model: "gpt-5.4",
        status: "completed",
        progress: largeProgress,
        result: largeResult,
        startedAt: NOW,
        completedAt: NOW,
        updatedAt: NOW,
      });
      const subagentItemId = TurnItemId.make(`item-subagent-${turn}`);
      visibleTurnItems.push({
        position: visibleTurnItems.length,
        visibility: "local",
        sourceThreadId: THREAD,
        sourceItemId: subagentItemId,
        item: {
          id: subagentItemId,
          type: "subagent",
          threadId: THREAD,
          runId,
          nodeId: subagentId,
          providerThreadId: PROVIDER_THREAD,
          providerTurnId,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: ordinal++,
          status: "completed",
          title: `Worker ${turn}`,
          subagentId,
          origin: "app_owned",
          driver: DRIVER,
          providerInstanceId: PROVIDER,
          childThreadId: null,
          prompt: largePrompt,
          progress: largeProgress,
          result: largeResult,
          startedAt: NOW,
          completedAt: NOW,
          updatedAt: NOW,
        } as unknown as OrchestrationV2TurnItem,
      });
    }

    const assistantId = TurnItemId.make(`item-assistant-${turn}`);
    visibleTurnItems.push({
      position: visibleTurnItems.length,
      visibility: "local",
      sourceThreadId: THREAD,
      sourceItemId: assistantId,
      item: {
        id: assistantId,
        type: "assistant_message",
        threadId: THREAD,
        runId,
        nodeId: rootNodeId,
        providerThreadId: PROVIDER_THREAD,
        providerTurnId,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: ordinal++,
        status: "completed",
        title: null,
        messageId: assistantMessageId,
        text: `Completed wave ${turn} across worker lanes.`,
        streaming: false,
        startedAt: NOW,
        completedAt: NOW,
        updatedAt: NOW,
      } as OrchestrationV2TurnItem,
    });
  }

  for (let h = 0; h < HANDOFF_COUNT; h += 1) {
    const handoffId = ContextHandoffId.make(`handoff-ready-${h}`);
    const transferId = ContextTransferId.make(`transfer-${h}`);
    contextHandoffs.push({
      id: handoffId,
      threadId: THREAD,
      targetRunId: RunId.make(`run-${h}`),
      transferId,
      fromProviderThreadIds: [PROVIDER_THREAD],
      toProviderThreadId: PROVIDER_THREAD,
      coveredRunOrdinals: { from: 1, to: h + 1 },
      strategy: "full_thread_summary",
      status: "ready",
      summaryMessageId: null,
      summaryText: `Handoff summary ${h}: ${"h".repeat(8_192)}`,
      createdByProviderInstanceId: PROVIDER,
      createdAt: NOW,
      updatedAt: NOW,
    });
    contextTransfers.push({
      id: transferId,
      type: "fork",
      sourceThreadId: THREAD,
      targetThreadId: THREAD,
      sourcePoint: { type: "run", threadId: THREAD, runId: RunId.make(`run-${h}`) },
      basePoint: null,
      sourceProviderInstanceId: PROVIDER,
      targetProviderInstanceId: PROVIDER,
      targetRunId: RunId.make(`run-${h}`),
      status: "consumed",
      resolution: { strategy: "portable_context", contextHandoffId: handoffId },
      createdBy: "user",
      error: null,
      createdAt: NOW,
      updatedAt: NOW,
    });
  }
  contextHandoffs.push({
    id: ContextHandoffId.make("handoff-pending-live"),
    threadId: THREAD,
    targetRunId: RunId.make(`run-${TURN_COUNT - 1}`),
    fromProviderThreadIds: [PROVIDER_THREAD],
    toProviderThreadId: PROVIDER_THREAD,
    coveredRunOrdinals: { from: 1, to: TURN_COUNT },
    strategy: "full_thread_summary",
    status: "pending",
    summaryMessageId: null,
    summaryText: "",
    createdByProviderInstanceId: PROVIDER,
    createdAt: NOW,
    updatedAt: NOW,
  });

  const base = makeProjection(visibleTurnItems);
  return {
    ...base,
    runs,
    attempts,
    nodes,
    subagents,
    providerTurns,
    messages,
    checkpointScopes,
    checkpoints,
    contextHandoffs,
    contextTransfers,
  } as unknown as OrchestrationV2ThreadProjection;
}

describe("compact mobile threadHistoryPaging", () => {
  it("caps compact mobile tail snapshots to 3 turns and bytes while keeping cursor paging intact", () => {
    const rows = Array.from({ length: 12 }, (_, turn) => [
      makeTurnStart(turn * 2, "user"),
      makeRow(turn * 2 + 1),
    ]).flat();
    const projection = makeProjection(rows);

    const bounded = buildBoundedThreadProjection({
      projection,
      snapshotSequence: 12,
      policy: threadHistoryPagePolicy(true),
    });

    expect(COMPACT_THREAD_HISTORY_PAGE_POLICY).toEqual({
      maxUserTurns: 3,
      maxItems: 24,
      maxTurnItems: 48,
      maxEncodedBytes: 131_072,
    });
    expect(threadHistoryInlineWorkItemLimit(true)).toBe(
      COMPACT_THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT,
    );
    expect(threadHistoryInlineWorkItemLimit(false)).toBe(THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT);

    expect(bounded.hasMoreHistory).toBe(true);
    expect(bounded.historyCursor).not.toBeNull();
    expect(bounded.projection.visibleTurnItems).toHaveLength(
      COMPACT_THREAD_HISTORY_PAGE_POLICY.maxUserTurns * 2,
    );
    expect(bounded.projection.visibleTurnItems[0]?.sourceItemId).toBe(
      rows[(12 - COMPACT_THREAD_HISTORY_PAGE_POLICY.maxUserTurns) * 2]?.sourceItemId,
    );

    const firstOlder = selectHistoryPageFromCursor({
      items: rows,
      cursor: bounded.historyCursor!,
      snapshotSequence: 12,
      policy: olderThreadHistoryBasePolicy(true),
    });
    expect(firstOlder.items).toHaveLength(COMPACT_OLDER_THREAD_USER_TURN_LIMIT * 2);
    expect(firstOlder.hasMoreHistory).toBe(true);
    expect(firstOlder.nextCursor).not.toBeNull();

    const finalOlder = selectHistoryPageFromCursor({
      items: rows,
      cursor: firstOlder.nextCursor!,
      snapshotSequence: 12,
      policy: olderThreadHistoryBasePolicy(true),
    });
    expect(finalOlder.items).toHaveLength(2);
    expect(finalOlder.hasMoreHistory).toBe(false);
    expect(
      [...finalOlder.items, ...firstOlder.items, ...bounded.projection.visibleTurnItems].map(
        (row) => row.sourceItemId,
      ),
    ).toEqual(rows.map((row) => row.sourceItemId));
  });

  it("bounds a synthetic 250-turn heavy coordinator thread under 128 KiB, defers tool-heavy turns, prunes cohorts, and preserves cursor pagination", () => {
    const raw = buildHeavyCoordinator250TurnFixture();
    const rawBytes = Buffer.byteLength(JSON.stringify(raw), "utf8");

    // Both desktop (limit 24) and compact mobile (limit 12) fold 50-command turns into one anchor per turn.
    const defaultDeferred = deferWorkHistoryRows(
      raw.visibleTurnItems,
      threadHistoryInlineWorkItemLimit(false),
    );
    expect(defaultDeferred.filter((row) => row.item.deferredWork !== undefined)).toHaveLength(250);

    const compactDeferred = deferWorkHistoryRows(
      raw.visibleTurnItems,
      threadHistoryInlineWorkItemLimit(true),
    );
    const deferredAnchors = compactDeferred.filter((row) => row.item.deferredWork !== undefined);
    expect(deferredAnchors).toHaveLength(250);
    expect(deferredAnchors[0]?.item.deferredWork?.itemCount).toBe(50);

    const deferredProjection: OrchestrationV2ThreadProjection = {
      ...raw,
      turnItems: compactDeferred.map((row) => row.item),
      visibleTurnItems: compactDeferred,
    };
    const wire = projectThreadProjectionForWire(deferredProjection);
    const bounded = buildBoundedThreadProjection({
      projection: wire,
      snapshotSequence: 250,
      policy: threadHistoryPagePolicy(true),
    });
    const boundedBytes = Buffer.byteLength(JSON.stringify(bounded.projection), "utf8");

    // Raw fixture is multi-megabyte; compact bounded projection stays strictly under 128 KiB.
    expect(rawBytes).toBeGreaterThan(20_000_000);
    expect(boundedBytes).toBeLessThanOrEqual(COMPACT_THREAD_HISTORY_PAGE_POLICY.maxEncodedBytes);

    // At most 3 user turns in the compact tail.
    const visibleUserTurns = bounded.projection.visibleTurnItems.filter((row) =>
      isThreadHistoryUserTurn(row.item),
    );
    expect(visibleUserTurns.length).toBeGreaterThan(0);
    expect(visibleUserTurns.length).toBeLessThanOrEqual(
      COMPACT_THREAD_HISTORY_PAGE_POLICY.maxUserTurns,
    );
    expect(bounded.hasMoreHistory).toBe(true);
    expect(bounded.historyCursor).not.toBeNull();

    // contextHandoffs is capped to pending + newest ready (down from 101).
    expect(bounded.projection.contextHandoffs.map((h) => String(h.id))).toEqual([
      "handoff-ready-99",
      "handoff-pending-live",
    ]);

    // Non-timeline cohorts are pruned down to retained turns + permanent anchors (baseline & latest checkpoint).
    expect(bounded.projection.runs.length).toBeLessThanOrEqual(3);
    expect(bounded.projection.attempts.length).toBeLessThanOrEqual(3);
    expect(bounded.projection.nodes.length).toBeLessThanOrEqual(10);
    expect(bounded.projection.providerTurns.length).toBeLessThanOrEqual(3);
    expect(bounded.projection.subagents.length).toBeLessThanOrEqual(3);
    expect(bounded.projection.checkpoints.length).toBeLessThanOrEqual(4);
    expect(bounded.projection.checkpoints.some((cp) => String(cp.id) === "cp-baseline")).toBe(true);
    expect(bounded.projection.checkpoints.some((cp) => String(cp.id) === "cp-249")).toBe(true);
    expect(bounded.projection.checkpointScopes.length).toBeLessThanOrEqual(4);
    expect(bounded.projection.contextTransfers.length).toBeLessThanOrEqual(2);

    // Historical delegatedCompletion messages are pruned, while workflowScript stays retained.
    expect(
      bounded.projection.messages.some((msg) => String(msg.id) === "msg-workflow-script"),
    ).toBe(true);
    expect(bounded.projection.messages.length).toBeLessThanOrEqual(10);

    // Wire truncation bounds retained projection.subagents AND oversized command_execution.input.
    expect(bounded.projection.subagents.length).toBeGreaterThan(0);
    for (const subagent of bounded.projection.subagents) {
      expect(Buffer.byteLength(subagent.prompt, "utf8")).toBeLessThanOrEqual(32_768);
      expect(Buffer.byteLength(subagent.progress ?? "", "utf8")).toBeLessThanOrEqual(32_768);
      expect(Buffer.byteLength(subagent.result ?? "", "utf8")).toBeLessThanOrEqual(32_768);
    }
    const oversizedCommand = wire.visibleTurnItems.find(
      (row) => row.sourceItemId === "item-tool-245-0",
    );
    expect(oversizedCommand?.item.type).toBe("command_execution");
    if (oversizedCommand?.item.type === "command_execution") {
      expect(Buffer.byteLength(oversizedCommand.item.input, "utf8")).toBeLessThanOrEqual(32_768);
    }

    // Cursor pagination cleanly pages older turns without gaps or duplicates.
    const olderPage1 = selectHistoryPageFromCursor({
      items: wire.visibleTurnItems,
      cursor: bounded.historyCursor!,
      snapshotSequence: 250,
      policy: olderThreadHistoryBasePolicy(true),
    });
    expect(olderPage1.items.length).toBeGreaterThan(0);
    expect(olderPage1.hasMoreHistory).toBe(true);
    expect(olderPage1.nextCursor).not.toBeNull();
    const tailIds = new Set(bounded.projection.visibleTurnItems.map((row) => row.sourceItemId));
    for (const row of olderPage1.items) {
      expect(tailIds.has(row.sourceItemId)).toBe(false);
    }
    const olderPage2 = selectHistoryPageFromCursor({
      items: wire.visibleTurnItems,
      cursor: olderPage1.nextCursor!,
      snapshotSequence: 250,
      policy: olderThreadHistoryBasePolicy(true),
    });
    expect(olderPage2.items.length).toBeGreaterThan(0);
    const page1Ids = new Set(olderPage1.items.map((row) => row.sourceItemId));
    for (const row of olderPage2.items) {
      expect(page1Ids.has(row.sourceItemId)).toBe(false);
      expect(tailIds.has(row.sourceItemId)).toBe(false);
    }
  });

  it("drops orphaned cohorts when byte budget trims a window while preserving queued delegatedCompletion runs", () => {
    const rows: OrchestrationV2ProjectedTurnItem[] = [];
    const runs: Array<Record<string, unknown>> = [];
    const subagents: Array<Record<string, unknown>> = [];
    const messages: Array<Record<string, unknown>> = [];

    for (let turn = 0; turn < 20; turn += 1) {
      const runId = RunId.make(`run-trim-${turn}`);
      const rootNodeId = NodeId.make(`node-trim-${turn}`);
      const userMessageId = MessageId.make(`msg-trim-${turn}`);
      const row = makeRow(turn, { outputBytes: 6_000 });
      rows.push({
        ...row,
        item: {
          ...row.item,
          runId,
          nodeId: rootNodeId,
        },
      });
      runs.push({
        id: runId,
        threadId: THREAD,
        ordinal: turn + 1,
        providerInstanceId: PROVIDER,
        modelSelection: { instanceId: PROVIDER, model: "gpt-5.4" },
        providerThreadId: PROVIDER_THREAD,
        userMessageId,
        rootNodeId,
        activeAttemptId: null,
        status: "completed",
        requestedAt: NOW,
        startedAt: NOW,
        completedAt: NOW,
        checkpointId: null,
        contextHandoffId: null,
      });
      subagents.push({
        id: NodeId.make(`sub-trim-${turn}`),
        threadId: THREAD,
        runId,
        parentNodeId: rootNodeId,
        origin: "app_owned",
        createdBy: "agent",
        driver: DRIVER,
        providerInstanceId: PROVIDER,
        providerThreadId: null,
        childThreadId: null,
        nativeTaskRef: null,
        prompt: "work",
        title: `Sub ${turn}`,
        model: null,
        status: "completed",
        result: "done",
        startedAt: NOW,
        completedAt: NOW,
        updatedAt: NOW,
      });
      messages.push({
        id: userMessageId,
        threadId: THREAD,
        runId,
        nodeId: rootNodeId,
        role: "user",
        text: `delegated ${turn}`,
        attachments: [],
        streaming: false,
        createdBy: "agent",
        creationSource: "provider",
        createdAt: NOW,
        updatedAt: NOW,
        delegatedCompletion: { batchId: `batch-${turn}`, entries: [] },
      });
    }

    // Add a queued delegatedCompletion run so threadWorkflows.getUserQueuedThreadRuns keeps its message.
    const queuedRunId = RunId.make("run-trim-queued");
    const queuedMessageId = MessageId.make("msg-trim-queued");
    runs.push({
      id: queuedRunId,
      threadId: THREAD,
      ordinal: 21,
      providerInstanceId: PROVIDER,
      modelSelection: { instanceId: PROVIDER, model: "gpt-5.4" },
      providerThreadId: PROVIDER_THREAD,
      userMessageId: queuedMessageId,
      rootNodeId: NodeId.make("node-trim-queued"),
      activeAttemptId: null,
      status: "queued",
      requestedAt: NOW,
      startedAt: null,
      completedAt: null,
      checkpointId: null,
      contextHandoffId: null,
    });
    messages.push({
      id: queuedMessageId,
      threadId: THREAD,
      runId: queuedRunId,
      nodeId: null,
      role: "user",
      text: "queued delegated completion",
      attachments: [],
      streaming: false,
      createdBy: "agent",
      creationSource: "provider",
      createdAt: NOW,
      updatedAt: NOW,
      delegatedCompletion: { batchId: "batch-queued", entries: [] },
    });

    const projection = {
      ...makeProjection(rows),
      runs,
      subagents,
      messages,
    } as unknown as OrchestrationV2ThreadProjection;

    const bounded = buildBoundedThreadProjection({
      projection,
      snapshotSequence: 21,
      policy: { maxUserTurns: 3, maxItems: 24, maxTurnItems: 48, maxEncodedBytes: 40_000 },
    });

    expect(bounded.projection.visibleTurnItems.length).toBeLessThan(6);
    expect(bounded.projection.runs.length).toBeLessThanOrEqual(
      bounded.projection.visibleTurnItems.length + 2,
    );
    expect(bounded.projection.subagents.length).toBeLessThanOrEqual(
      bounded.projection.visibleTurnItems.length + 1,
    );
    // Queued delegatedCompletion run and its message stay retained; old completed delegatedCompletion messages are pruned.
    expect(bounded.projection.runs.some((run) => String(run.id) === "run-trim-queued")).toBe(true);
    expect(bounded.projection.messages.some((msg) => String(msg.id) === "msg-trim-queued")).toBe(
      true,
    );
    expect(bounded.projection.messages.some((msg) => String(msg.id) === "msg-trim-0")).toBe(false);
  });

  it("truncates projection.subagents, subagent.updated events, and oversized command_execution inputs on the wire", () => {
    const subagent = {
      id: NodeId.make("subagent-wire-truncate"),
      threadId: THREAD,
      runId: null,
      parentNodeId: NodeId.make("parent-node"),
      origin: "app_owned" as const,
      createdBy: "agent" as const,
      driver: DRIVER,
      providerInstanceId: PROVIDER,
      providerThreadId: null,
      childThreadId: null,
      nativeTaskRef: null,
      prompt: "p".repeat(64_000),
      title: "Big subagent",
      model: null,
      status: "completed" as const,
      progress: "g".repeat(64_000),
      result: "r".repeat(64_000),
      startedAt: NOW,
      completedAt: NOW,
      updatedAt: NOW,
    };
    const wireProjection = projectThreadProjectionForWire({
      ...makeProjection([]),
      subagents: [subagent],
    });
    const wireSubagent = wireProjection.subagents[0]!;
    expect(Buffer.byteLength(wireSubagent.prompt, "utf8")).toBeLessThanOrEqual(32_768);
    expect(Buffer.byteLength(wireSubagent.progress ?? "", "utf8")).toBeLessThanOrEqual(32_768);
    expect(Buffer.byteLength(wireSubagent.result ?? "", "utf8")).toBeLessThanOrEqual(32_768);
    expect(projectSubagentForWire(wireSubagent)).toBe(wireSubagent);
    const small = { ...subagent, prompt: "short", progress: "ok", result: "done" };
    expect(projectSubagentForWire(small)).toBe(small);

    const subagentEvent = projectDomainEventForWire({
      id: EventId.make("subagent-updated-wire"),
      type: "subagent.updated",
      threadId: THREAD,
      occurredAt: NOW,
      payload: subagent,
    });
    expect(
      subagentEvent.type === "subagent.updated"
        ? Buffer.byteLength(subagentEvent.payload.prompt, "utf8")
        : 0,
    ).toBeLessThanOrEqual(32_768);

    const baseCommand = makeRow(0).item;
    if (baseCommand.type !== "command_execution") {
      throw new Error("Expected command_execution fixture");
    }
    const hugeCommand: OrchestrationV2TurnItem = {
      ...baseCommand,
      input: `cat <<'EOF'\n${"x".repeat(80_000)}\nEOF`,
      output: "ok",
      exitCode: 0,
    };
    const wireCommand = projectTurnItemForWire(hugeCommand);
    expect(
      wireCommand.type === "command_execution" ? Buffer.byteLength(wireCommand.input, "utf8") : 0,
    ).toBeLessThanOrEqual(32_768);
    expect(projectTurnItemForWire(wireCommand)).toEqual(wireCommand);
    const detail = projectTurnItemForDetail(hugeCommand);
    expect(detail.type === "command_execution" ? detail.input : "").toBe(hugeCommand.input);
  });
});
