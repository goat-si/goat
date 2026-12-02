import {
  MessageId,
  RunId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2ProjectedTurnItem,
  type WorktreeSetupSnapshot,
} from "@goat/contracts";
import { expect, it } from "vite-plus/test";
import {
  deriveTimelineEntriesFromVisibleTurnItemsWithState,
  type WorkLogEntry,
} from "../../session-logic";
import { makeStreamingTimelineFixture } from "../../test-fixtures";
import {
  computeStableMessagesTimelineRows,
  deriveMessagesTimelineRows,
  type MessagesTimelineRow,
} from "./MessagesTimeline.logic";

it("updates cached rows whose spacing or setup handoff changed without new content", () => {
  const working: MessagesTimelineRow = {
    kind: "working",
    id: "working",
    createdAt: "2026-01-01T00:00:00Z",
    continuesWorkLog: true,
  };
  const snapshot: WorktreeSetupSnapshot = {
    threadId: ThreadId.make("thread-setup"),
    phase: "failed",
    startedAt: "2026-01-01T00:00:00Z",
    endedAt: "2026-01-01T00:01:00Z",
    branch: "feature",
    baseRef: "main",
    worktreePath: null,
    setupScript: null,
    stages: [],
    error: null,
    sequence: 3,
  };
  const setup: MessagesTimelineRow = {
    kind: "worktree-setup",
    id: "setup",
    createdAt: snapshot.startedAt,
    snapshot,
    embedded: false,
  };
  const cached = computeStableMessagesTimelineRows([setup, working], {
    result: [],
    byId: new Map(),
  });
  const { continuesWorkLog: _continued, ...settledWorking } = working;
  const next = computeStableMessagesTimelineRows(
    [{ ...setup, embedded: true }, settledWorking],
    cached,
  );
  expect(next.result).toEqual([{ ...setup, embedded: true }, settledWorking]);
});

it("preserves message, assistant-meta, event, work, and work-live row identities when only projectedItem.position changes", () => {
  const fixture = makeStreamingTimelineFixture("Partial");
  const assistantProjected = fixture.visibleTurnItems[2]!;
  const workProjected = fixture.visibleTurnItems[4]!;
  const { providerThreadId: _forkProviderThreadId, ...forkBase } = fixture.base(
    "fork-event",
    fixture.historyRunId,
    4,
  );
  const eventProjected: OrchestrationV2ProjectedTurnItem = {
    position: 5,
    visibility: "local",
    sourceThreadId: fixture.threadId,
    sourceItemId: TurnItemId.make("fork-event"),
    item: {
      ...forkBase,
      type: "fork",
      source: { type: "run", threadId: fixture.threadId, runId: fixture.historyRunId },
      targetThreadId: ThreadId.make("forked-thread"),
    },
  };
  const message = {
    id: MessageId.make("history-assistant"),
    runId: fixture.historyRunId,
    role: "assistant" as const,
    text: "Done",
    createdAt: fixture.time(3),
    updatedAt: fixture.time(4),
    streaming: false,
  };
  const makeWorkEntry = (projectedItem: OrchestrationV2ProjectedTurnItem): WorkLogEntry => ({
    id: "live-work",
    createdAt: fixture.time(6),
    runId: fixture.runId,
    label: "Read index.ts",
    tone: "tool",
    itemType: "dynamic_tool",
    toolLifecycleStatus: "completed",
    changedFiles: ["/repo/src/index.ts"],
    projectedItem,
  });

  const makeRows = (offset: number): MessagesTimelineRow[] => {
    const shiftedWork = makeWorkEntry({
      ...workProjected,
      position: workProjected.position + offset,
    });
    return [
      {
        kind: "message",
        id: "msg-1",
        createdAt: message.createdAt,
        message,
        projectedItem: { ...assistantProjected, position: assistantProjected.position + offset },
        durationStart: message.createdAt,
        showAssistantMeta: false,
        showAssistantCopyButton: false,
        assistantCopyStreaming: false,
      },
      {
        kind: "assistant-meta",
        id: "meta-1",
        createdAt: message.createdAt,
        message,
        projectedItem: { ...assistantProjected, position: assistantProjected.position + offset },
        showAssistantCopyButton: true,
        assistantCopyStreaming: false,
      },
      {
        kind: "event",
        id: "event-1",
        createdAt: fixture.time(4),
        projectedItem: { ...eventProjected, position: eventProjected.position + offset },
      },
      {
        kind: "work",
        id: "work-1",
        createdAt: shiftedWork.createdAt,
        groupedEntries: [shiftedWork],
        isExpandedToolGroup: true,
      },
      {
        kind: "work-live",
        id: "work-live-1",
        createdAt: shiftedWork.createdAt,
        entry: shiftedWork,
        groupedEntries: [shiftedWork],
        groupId: "group-1",
        expanded: false,
        active: true,
      },
    ];
  };

  const first = computeStableMessagesTimelineRows(makeRows(0), { result: [], byId: new Map() });
  const renumbered = computeStableMessagesTimelineRows(makeRows(25), first);
  for (const [index, row] of first.result.entries()) {
    expect(renumbered.result[index]).toBe(row);
  }

  // Real payload change on a work item must invalidate the cached work row.
  const updatedWorkProjected: OrchestrationV2ProjectedTurnItem = {
    ...workProjected,
    position: workProjected.position + 25,
    item: { ...workProjected.item, title: "Updated title" },
  };
  const updatedWorkEntry = makeWorkEntry(updatedWorkProjected);
  const nextRows = makeRows(25).map((row) =>
    row.kind === "work" ? { ...row, groupedEntries: [updatedWorkEntry] } : row,
  );
  const updated = computeStableMessagesTimelineRows(nextRows, renumbered);
  expect(updated.result[3]).not.toBe(renumbered.result[3]);
  expect(updated.result[0]).toBe(renumbered.result[0]);
  expect(updated.result[1]).toBe(renumbered.result[1]);
  expect(updated.result[2]).toBe(renumbered.result[2]);
});

it("keeps existing visible rows referentially stable across an end-to-end Load earlier prepend", () => {
  const fixture = makeStreamingTimelineFixture("Partial");
  const initialInput = {
    visibleTurnItems: fixture.visibleTurnItems,
    optimisticMessages: [],
  };
  const previousEntries = deriveTimelineEntriesFromVisibleTurnItemsWithState(initialInput);
  const baseRowsInput = {
    latestRun: {
      runId: fixture.runId,
      startedAt: fixture.time(5),
      completedAt: null,
      status: "running" as const,
    },
    runningRunId: fixture.runId,
    expandedRunIds: new Set<RunId>(),
    expandedAttemptIds: new Set<never>(),
    expandedWorkGroupIds: new Set<string>(),
    isWorking: true,
    activeTurnStartedAt: fixture.time(5),
    turnDiffSummaries: [],
    supportsConversationRollback: false,
  };
  const initialStable = computeStableMessagesTimelineRows(
    deriveMessagesTimelineRows({ ...baseRowsInput, timelineEntries: previousEntries.entries }),
    { result: [], byId: new Map() },
  );

  const olderRunId = RunId.make("older-run");
  const olderItems: OrchestrationV2ProjectedTurnItem[] = [
    {
      position: 0,
      visibility: "local",
      sourceThreadId: fixture.threadId,
      sourceItemId: TurnItemId.make("older-user-item"),
      item: {
        ...fixture.base("older-user-item", olderRunId, -20),
        type: "user_message",
        messageId: MessageId.make("older-user"),
        text: "Earlier prompt",
        attachments: [],
        inputIntent: "turn_start",
        createdBy: "user",
        creationSource: "web",
      },
    },
    {
      position: 1,
      visibility: "local",
      sourceThreadId: fixture.threadId,
      sourceItemId: TurnItemId.make("older-assistant-item"),
      item: {
        ...fixture.base("older-assistant-item", olderRunId, -19),
        type: "assistant_message",
        messageId: MessageId.make("older-assistant"),
        text: "Earlier reply",
        streaming: false,
      },
    },
  ];
  const prependedEntries = deriveTimelineEntriesFromVisibleTurnItemsWithState(
    {
      ...initialInput,
      visibleTurnItems: [...olderItems, ...fixture.visibleTurnItems].map((row, position) => ({
        ...row,
        position,
      })),
    },
    previousEntries,
  );
  const nextStable = computeStableMessagesTimelineRows(
    deriveMessagesTimelineRows({ ...baseRowsInput, timelineEntries: prependedEntries.entries }),
    initialStable,
  );

  const nextById = new Map(nextStable.result.map((row) => [row.id, row]));
  for (const prevRow of initialStable.result) {
    expect(nextById.get(prevRow.id)).toBe(prevRow);
  }
});
