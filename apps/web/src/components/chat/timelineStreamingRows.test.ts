import * as DateTime from "effect/DateTime";
import type {
  MessageId,
  NodeId,
  OrchestrationV2ProjectedTurnItem,
  ProviderDriverKind,
  ProviderInstanceId,
  RunId,
  ThreadId,
  TurnItemId,
} from "@goat2/contracts";
import { describe, expect, it, vi } from "vitest";
import * as deriveRowsModule from "../../timeline/messages-timeline/deriveRows";
import type { TimelineEntry, WorkLogEntry } from "../../session-logic";
import {
  deriveMessagesTimelineRows,
  deriveMessagesTimelineRowsWithState,
  type MessagesTimelineRowsInput,
} from "./MessagesTimeline.logic";
import { replaceStreamingMessageRows } from "./timelineStreamingRows";

const THREAD_ID = "thread-1" as ThreadId;
const RUN_1 = "run-1" as RunId;
const RUN_2 = "run-2" as RunId;
const T0 = DateTime.makeUnsafe("2026-12-20T00:00:00.000Z");
const T1 = DateTime.makeUnsafe("2026-12-20T00:00:01.000Z");
const T2 = DateTime.makeUnsafe("2026-12-20T00:00:02.000Z");

function userMessageEntry(id: string, text: string, runId: RunId, createdAt: string): TimelineEntry {
  return {
    id,
    kind: "message",
    createdAt,
    message: {
      id: id as MessageId,
      role: "user",
      text,
      runId,
      streaming: false,
      createdAt,
      updatedAt: createdAt,
    },
  };
}

function baseTurnItemFields(
  id: string,
  runId: RunId,
  status: "running" | "completed",
  title: string | null,
  updatedAt: DateTime.Utc,
  ordinal: number,
) {
  return {
    id: id as TurnItemId,
    threadId: THREAD_ID,
    runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status,
    title,
    startedAt: T0,
    updatedAt,
    completedAt: status === "completed" ? updatedAt : null,
  } as const;
}

function commandProjectedItem(
  id: string,
  runId: RunId,
  output: string,
  status: "running" | "completed" = "running",
  updatedAt = T1,
): OrchestrationV2ProjectedTurnItem {
  return {
    position: 1,
    visibility: "local",
    sourceThreadId: THREAD_ID,
    sourceItemId: id as TurnItemId,
    item: {
      ...baseTurnItemFields(id, runId, status, "Run tests", updatedAt, 1),
      type: "command_execution",
      input: "pnpm test",
      output,
    },
  };
}

function commandWorkEntry(
  id: string,
  runId: RunId,
  output: string,
  status: "running" | "completed" = "running",
  updatedAt = T1,
): Extract<TimelineEntry, { kind: "work" }> {
  const projected = commandProjectedItem(id, runId, output, status, updatedAt);
  return {
    id,
    kind: "work",
    createdAt: "2026-12-20T00:00:00.000Z",
    entry: {
      id,
      createdAt: "2026-12-20T00:00:00.000Z",
      runId,
      label: "Run tests",
      command: "pnpm test",
      rawCommand: "pnpm test",
      tone: "tool",
      toolTitle: "Run tests",
      itemType: "command_execution",
      toolLifecycleStatus: status === "completed" ? "completed" : "inProgress",
      toolData: projected.item,
      structuredPayload: projected.item,
      projectedItem: projected,
    },
  };
}

function dynamicToolWorkEntry(
  id: string,
  runId: RunId,
  output: unknown,
  status: "running" | "completed" = "running",
  updatedAt = T1,
): Extract<TimelineEntry, { kind: "work" }> {
  const projected: OrchestrationV2ProjectedTurnItem = {
    position: 2,
    visibility: "local",
    sourceThreadId: THREAD_ID,
    sourceItemId: id as TurnItemId,
    item: {
      ...baseTurnItemFields(id, runId, status, "Search codebase", updatedAt, 2),
      type: "dynamic_tool",
      toolName: "code_search",
      input: { query: "timeline" },
      output,
    },
  };
  return {
    id,
    kind: "work",
    createdAt: "2026-12-20T00:00:00.000Z",
    entry: {
      id,
      createdAt: "2026-12-20T00:00:00.000Z",
      runId,
      label: "Search codebase",
      tone: "tool",
      toolTitle: "Search codebase",
      itemType: "dynamic_tool",
      toolLifecycleStatus: status === "completed" ? "completed" : "inProgress",
      toolData: { input: { query: "timeline" }, output },
      structuredPayload: projected.item,
      projectedItem: projected,
    },
  };
}

function mcpToolCallWorkEntry(
  id: string,
  runId: RunId,
  output: string,
): Extract<TimelineEntry, { kind: "work" }> {
  return {
    id,
    kind: "work",
    createdAt: "2026-12-20T00:00:00.000Z",
    entry: {
      id,
      createdAt: "2026-12-20T00:00:00.000Z",
      runId,
      label: "MCP fetch",
      tone: "tool",
      toolTitle: "docs_fetch",
      itemType: "mcp_tool_call" as unknown as NonNullable<WorkLogEntry["itemType"]>,
      toolLifecycleStatus: "inProgress",
      detail: output,
      toolData: { input: { url: "https://example.com" }, output },
    },
  };
}

function reasoningWorkEntry(
  id: string,
  runId: RunId,
  text: string,
  updatedAt = T1,
  createdAt = "2026-12-20T00:00:00.000Z",
): Extract<TimelineEntry, { kind: "work" }> {
  const projected: OrchestrationV2ProjectedTurnItem = {
    position: 3,
    visibility: "local",
    sourceThreadId: THREAD_ID,
    sourceItemId: id as TurnItemId,
    item: {
      ...baseTurnItemFields(id, runId, "running", null, updatedAt, 3),
      type: "reasoning",
      text,
      streaming: true,
    },
  };
  return {
    id,
    kind: "work",
    createdAt,
    entry: {
      id,
      createdAt,
      runId,
      label: "Thinking",
      ...(text ? { detail: text } : {}),
      tone: "thinking",
      itemType: "reasoning",
      toolLifecycleStatus: "inProgress",
      structuredPayload: projected.item,
      projectedItem: projected,
    },
  };
}

function subagentEventEntry(
  id: string,
  runId: RunId,
  progress: string,
  updatedAt = T1,
): Extract<TimelineEntry, { kind: "event" }> {
  const projected: OrchestrationV2ProjectedTurnItem = {
    position: 4,
    visibility: "local",
    sourceThreadId: THREAD_ID,
    sourceItemId: id as TurnItemId,
    item: {
      ...baseTurnItemFields(id, runId, "running", "Research helper", updatedAt, 4),
      type: "subagent",
      subagentId: ("node-" + id) as NodeId,
      origin: "app_owned",
      driver: "codex" as ProviderDriverKind,
      providerInstanceId: "codex" as ProviderInstanceId,
      childThreadId: null,
      prompt: "Inspect files",
      progress,
      result: null,
    },
  };
  return {
    id,
    kind: "event",
    createdAt: "2026-12-20T00:00:00.000Z",
    projectedItem: projected,
  };
}

function baseInput(
  timelineEntries: ReadonlyArray<TimelineEntry>,
  overrides: Partial<MessagesTimelineRowsInput> = {},
): MessagesTimelineRowsInput {
  return {
    timelineEntries,
    runningRunId: RUN_2,
    latestRun: {
      runId: RUN_2,
      status: "running",
      startedAt: "2026-12-20T00:00:00.000Z",
      completedAt: null,
      turnEnded: false,
      survivingRestartNotice: null,
    },
    isWorking: true,
    activeTurnStartedAt: "2026-12-20T00:00:00.000Z",
    turnDiffSummaries: [],
    supportsConversationRollback: false,
    ...overrides,
  };
}

describe("timelineStreamingRows incremental fast-path", () => {
  it("updates command_execution, dynamic_tool, and mcp_tool_call output deltas in-place with zero full rebuilds", () => {
    const userEntry = userMessageEntry("u-1", "Run checks", RUN_2, "2026-12-20T00:00:00.000Z");
    const cmd1 = commandWorkEntry("cmd-1", RUN_2, "line 1\n", "running", T1);
    const tool1 = dynamicToolWorkEntry("tool-1", RUN_2, "match 1", "running", T1);
    const mcp1 = mcpToolCallWorkEntry("mcp-1", RUN_2, "chunk 1");
    const initialInput = baseInput([userEntry, cmd1, tool1, mcp1], {
      expandedWorkGroupIds: new Set(["work-group:cmd-1"]),
    });
    const initial = deriveMessagesTimelineRowsWithState(initialInput);

    const spy = vi.spyOn(deriveRowsModule, "deriveMessagesTimelineRows");
    try {
      // 1) command_execution output delta
      const cmd2 = commandWorkEntry("cmd-1", RUN_2, "line 1\nline 2\n", "running", T2);
      const afterCmd = deriveMessagesTimelineRowsWithState(
        baseInput([userEntry, cmd2, tool1, mcp1], {
          expandedWorkGroupIds: new Set(["work-group:cmd-1"]),
        }),
        initial,
      );
      expect(spy).toHaveBeenCalledTimes(0);
      expect(afterCmd.rows[0]).toBe(initial.rows[0]);
      const liveAfterCmd = afterCmd.rows.find((row) => row.kind === "work-live");
      expect(liveAfterCmd?.kind).toBe("work-live");
      if (liveAfterCmd?.kind === "work-live") {
        expect(liveAfterCmd.groupedEntries[0]).toBe(cmd2.entry);
        expect(liveAfterCmd.groupedEntries[1]).toBe(tool1.entry);
      }

      // 2) dynamic_tool output delta
      const tool2 = dynamicToolWorkEntry("tool-1", RUN_2, "match 1\nmatch 2", "running", T2);
      const afterTool = deriveMessagesTimelineRowsWithState(
        baseInput([userEntry, cmd2, tool2, mcp1], {
          expandedWorkGroupIds: new Set(["work-group:cmd-1"]),
        }),
        afterCmd,
      );
      expect(spy).toHaveBeenCalledTimes(0);
      expect(afterTool.rows[0]).toBe(initial.rows[0]);
      const detailsAfterTool = afterTool.rows.find(
        (row) => row.kind === "work" && row.isExpandedToolGroup,
      );
      expect(detailsAfterTool?.kind).toBe("work");
      if (detailsAfterTool?.kind === "work") {
        expect(detailsAfterTool.groupedEntries[1]).toBe(tool2.entry);
      }

      // 3) mcp_tool_call output delta
      const mcp2 = mcpToolCallWorkEntry("mcp-1", RUN_2, "chunk 1 + chunk 2");
      const afterMcpInput = baseInput([userEntry, cmd2, tool2, mcp2], {
        expandedWorkGroupIds: new Set(["work-group:cmd-1"]),
      });
      const afterMcp = deriveMessagesTimelineRowsWithState(afterMcpInput, afterTool);
      expect(spy).toHaveBeenCalledTimes(0);
      expect(afterMcp.rows[0]).toBe(initial.rows[0]);
      expect(afterMcp.rows).toEqual(deriveMessagesTimelineRows(afterMcpInput));
    } finally {
      spy.mockRestore();
    }
  });

  it("updates streaming subagent event rows (single and grouped) in-place with zero full rebuilds", () => {
    const userEntry = userMessageEntry("u-1", "Delegate", RUN_2, "2026-12-20T00:00:00.000Z");
    const sub1a = subagentEventEntry("sub-1", RUN_2, "step 1", T1);
    const sub2a = subagentEventEntry("sub-2", RUN_2, "step A", T1);
    const initial = deriveMessagesTimelineRowsWithState(baseInput([userEntry, sub1a, sub2a]));

    const spy = vi.spyOn(deriveRowsModule, "deriveMessagesTimelineRows");
    try {
      const sub2b = subagentEventEntry("sub-2", RUN_2, "step A -> step B", T2);
      const nextInput = baseInput([userEntry, sub1a, sub2b]);
      const next = deriveMessagesTimelineRowsWithState(nextInput, initial);
      expect(spy).toHaveBeenCalledTimes(0);
      expect(next.rows[0]).toBe(initial.rows[0]);
      const eventRow = next.rows.find((row) => row.kind === "event");
      expect(eventRow?.kind).toBe("event");
      if (eventRow?.kind === "event") {
        expect(eventRow.subagents?.[0]).toBe(sub1a.projectedItem);
        expect(eventRow.subagents?.[1]).toBe(sub2b.projectedItem);
      }
      expect(next.rows).toEqual(deriveMessagesTimelineRows(nextInput));
    } finally {
      spy.mockRestore();
    }
  });

  it("transitions empty -> non-empty reasoning from bare thinking row to work-live with zero full rebuilds", () => {
    const userEntry = userMessageEntry("u-1", "Explain", RUN_2, "2026-12-20T00:00:00.000Z");
    const emptyReason = reasoningWorkEntry("r-1", RUN_2, "", T0);
    const initial = deriveMessagesTimelineRowsWithState(baseInput([userEntry, emptyReason]));
    expect(initial.rows.at(-1)?.kind).toBe("thinking");

    const spy = vi.spyOn(deriveRowsModule, "deriveMessagesTimelineRows");
    try {
      const startedReason = reasoningWorkEntry("r-1", RUN_2, "Checking timeline rows", T1);
      const nextInput = baseInput([userEntry, startedReason]);
      const next = deriveMessagesTimelineRowsWithState(nextInput, initial);
      expect(spy).toHaveBeenCalledTimes(0);
      expect(next.rows[0]).toBe(initial.rows[0]);
      expect(next.rows.at(-1)?.kind).toBe("work-live");
      expect(next.rows).toEqual(deriveMessagesTimelineRows(nextInput));
      spy.mockClear();

      // Follow-up steady reasoning delta also stays on fast-path.
      const nextReason = reasoningWorkEntry(
        "r-1",
        RUN_2,
        "Checking timeline rows and caches",
        T2,
      );
      const steadyInput = baseInput([userEntry, nextReason]);
      const steady = deriveMessagesTimelineRowsWithState(steadyInput, next);
      expect(spy).toHaveBeenCalledTimes(0);
      expect(steady.rows).toEqual(deriveMessagesTimelineRows(steadyInput));
    } finally {
      spy.mockRestore();
    }
  });

  it("transitions empty -> non-empty reasoning inside an existing live work group with zero full rebuilds", () => {
    const userEntry = userMessageEntry("u-1", "Build", RUN_2, "2026-12-20T00:00:00.000Z");
    const cmd1 = commandWorkEntry("cmd-1", RUN_2, "building...", "running", T1);
    const emptyReason = reasoningWorkEntry(
      "r-2",
      RUN_2,
      "",
      T1,
      "2026-12-20T00:00:01.000Z",
    );
    const expanded = new Set(["work-group:cmd-1"]);
    const initial = deriveMessagesTimelineRowsWithState(
      baseInput([userEntry, cmd1, emptyReason], { expandedWorkGroupIds: expanded }),
    );

    const spy = vi.spyOn(deriveRowsModule, "deriveMessagesTimelineRows");
    try {
      const startedReason = reasoningWorkEntry(
        "r-2",
        RUN_2,
        "Inspecting compiler output",
        T2,
        "2026-12-20T00:00:01.000Z",
      );
      const nextInput = baseInput([userEntry, cmd1, startedReason], {
        expandedWorkGroupIds: expanded,
      });
      const next = deriveMessagesTimelineRowsWithState(nextInput, initial);
      expect(spy).toHaveBeenCalledTimes(0);
      expect(next.rows[0]).toBe(initial.rows[0]);
      const liveRow = next.rows.find((row) => row.kind === "work-live");
      expect(liveRow?.kind).toBe("work-live");
      if (liveRow?.kind === "work-live") {
        expect(liveRow.thought).toBe(startedReason.entry);
        expect(liveRow.entry).toBe(startedReason.entry);
        expect(liveRow.groupedEntries).toEqual([cmd1.entry, startedReason.entry]);
      }
      expect(next.rows).toEqual(deriveMessagesTimelineRows(nextInput));
    } finally {
      spy.mockRestore();
    }
  });

  it("preserves unchanged WorkLogEntry object references across a full rebuild at turn end", () => {
    const priorUser = userMessageEntry("u-0", "Turn 1", RUN_1, "2026-12-20T00:00:00.000Z");
    const priorCmdA = commandWorkEntry("cmd-0", RUN_1, "ok", "completed", T0);
    const currentUser = userMessageEntry("u-1", "Turn 2", RUN_2, "2026-12-20T00:00:01.000Z");
    const runningCmd = commandWorkEntry("cmd-2", RUN_2, "running...", "running", T1);
    const expandedRuns = new Set([RUN_1, RUN_2]);
    const beforeTurnEnd = deriveMessagesTimelineRowsWithState(
      baseInput([priorUser, priorCmdA, currentUser, runningCmd], { expandedRunIds: expandedRuns }),
    );
    const priorRowBefore = beforeTurnEnd.rows.find(
      (row): row is Extract<typeof row, { kind: "work" }> =>
        row.kind === "work" && row.id === "cmd-0",
    );
    expect(priorRowBefore).toBeDefined();
    const originalPriorWorkEntry = priorRowBefore?.groupedEntries[0];
    expect(originalPriorWorkEntry).toBe(priorCmdA.entry);

    // At turn end, simulate recreated equal WorkLogEntry objects from a fresh projection
    // alongside the newly completed command from turn 2.
    const priorCmdRecreated = commandWorkEntry("cmd-0", RUN_1, "ok", "completed", T0);
    expect(priorCmdRecreated.entry).not.toBe(originalPriorWorkEntry);
    const completedCmd = commandWorkEntry("cmd-2", RUN_2, "done", "completed", T2);
    const turnEndInput = baseInput([priorUser, priorCmdRecreated, currentUser, completedCmd], {
      expandedRunIds: expandedRuns,
      isWorking: false,
      runningRunId: null,
      latestRun: {
        runId: RUN_2,
        status: "completed",
        startedAt: "2026-12-20T00:00:01.000Z",
        completedAt: "2026-12-20T00:00:02.000Z",
        turnEnded: true,
        survivingRestartNotice: null,
      },
    });
    expect(replaceStreamingMessageRows(turnEndInput, beforeTurnEnd)).toBeNull();

    const afterTurnEnd = deriveMessagesTimelineRowsWithState(turnEndInput, beforeTurnEnd);
    const priorRowAfter = afterTurnEnd.rows.find(
      (row): row is Extract<typeof row, { kind: "work" }> =>
        row.kind === "work" && row.id === "cmd-0",
    );
    expect(priorRowAfter?.groupedEntries[0]).toBe(originalPriorWorkEntry);
    expect(priorRowAfter?.groupedEntries).toBe(priorRowBefore?.groupedEntries);

    const completedRowAfter = afterTurnEnd.rows.find(
      (row): row is Extract<typeof row, { kind: "work" }> =>
        row.kind === "work" && row.id === "cmd-2",
    );
    expect(completedRowAfter?.groupedEntries[0]).toBe(completedCmd.entry);
  });
});
