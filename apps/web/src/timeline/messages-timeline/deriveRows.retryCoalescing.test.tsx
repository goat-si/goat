// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  MessageId,
  OrchestrationV2ProjectedTurnItem,
  RunAttemptId,
  RunId,
  ThreadId,
  TurnItemId,
} from "@goat2/contracts";
import type { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { emptyState } from "../../host/store.ts";
import type { TimelineEntry, WorkLogEntry } from "../../session-logic.ts";
import {
  TimelineRowActivityCtx,
  TimelineRowCtx,
  type TimelineRowActivityState,
  type TimelineRowSharedState,
} from "../../components/chat/timelineRowContext.ts";
import { WorkGroupSection } from "../../components/chat/TimelineWorkGroupRows.tsx";
import { deriveMessagesTimelineRows } from "./deriveRows.ts";
import { deriveMessagesTimelineRowsWithState } from "../../components/chat/MessagesTimeline.logic.ts";
import { timelineTurnFoldRunIdsByEntryId } from "./turnFoldLookup.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD_ID = "thr_retry_test" as ThreadId;
const RUN_1 = "run_1" as RunId;
const RUN_2 = "run_2" as RunId;
const ATTEMPT_1 = "att_1" as RunAttemptId;
const ATTEMPT_2 = "att_2" as RunAttemptId;

const at = (sec: number) => `2026-12-26T02:00:${String(sec).padStart(2, "0")}.000Z`;
const BASE_WIRE_META = {
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
} as const;
const IDLE_ACTIVITY: TimelineRowActivityState = {
  isWorking: false,
  isCompacting: false,
  isRevertingCheckpoint: false,
  activeTurnInProgress: false,
  awaitingUser: false,
  isPreparingWorktree: false,
  providerStartingLabel: null,
  latestRunId: null,
  liveAnswerPreview: null,
  backgroundWorktreeSetup: null,
};

function makeOriginReportEntry(
  id: string,
  sec: number,
  options: {
    readonly runId?: RunId | null;
    readonly failed?: boolean;
    readonly tone?: WorkLogEntry["tone"];
    readonly viaGoatCall?: boolean;
    readonly errorMessage?: string;
    readonly attemptId?: RunAttemptId;
  } = {},
): Extract<TimelineEntry, { kind: "work" }> {
  const failed = options.failed ?? true;
  const runId = options.runId === undefined ? RUN_1 : options.runId;
  const createdAt = at(sec);
  const toolName = options.viaGoatCall ? "goat_call" : "goat_origin_report";
  const input = options.viaGoatCall
    ? { path: "origin.report", args: { status: "completed", summary: "s" } }
    : { status: "completed", summary: "s" };
  const output = failed
    ? {
        status: "error",
        error: {
          code: "invalid_request",
          reason: "invalid_params",
          message: options.errorMessage ?? "summary must be 1 to 4000 characters (got 4500)",
        },
      }
    : { status: "ok", value: { delivered: true } };
  const item: OrchestrationV2ProjectedTurnItem["item"] = {
    ...BASE_WIRE_META,
    type: "dynamic_tool",
    id: id as TurnItemId,
    threadId: THREAD_ID,
    runId,
    nodeId: null,
    parentItemId: null,
    ordinal: sec,
    status: failed ? "failed" : "completed",
    title: null,
    toolName,
    input,
    output,
    startedAt: createdAt as never,
    completedAt: createdAt as never,
    updatedAt: createdAt as never,
  };
  const projectedItem: OrchestrationV2ProjectedTurnItem = {
    position: sec,
    sourceThreadId: THREAD_ID,
    sourceItemId: id as TurnItemId,
    visibility: "local",
    item,
  };
  const entry: WorkLogEntry = {
    id,
    createdAt,
    runId,
    label: "goat_origin_report",
    toolTitle: toolName,
    tone: options.tone ?? (failed ? "error" : "tool"),
    itemType: "dynamic_tool",
    toolLifecycleStatus: failed ? "failed" : "completed",
    toolData: { input, output },
    structuredPayload: item,
    projectedItem,
  };
  return {
    kind: "work",
    id,
    createdAt,
    entry,
    ...(options.attemptId
      ? {
          attempt: {
            id: options.attemptId,
            runId: runId ?? RUN_1,
            attemptOrdinal: 1,
            rootNodeId: "node_1" as never,
            status: "running",
            completedAt: null,
          },
        }
      : {}),
  };
}

function makeUnlistedGoatCallEntry(
  id: string,
  sec: number,
  path: string,
  failed: boolean,
  runId: RunId | null = RUN_1,
): Extract<TimelineEntry, { kind: "work" }> {
  const createdAt = at(sec);
  const input = { path, args: { text: "hello" } };
  const output = failed ? { status: "error", error: { message: "boom" } } : { status: "ok" };
  const item: OrchestrationV2ProjectedTurnItem["item"] = {
    ...BASE_WIRE_META,
    type: "dynamic_tool",
    id: id as TurnItemId,
    threadId: THREAD_ID,
    runId,
    nodeId: null,
    parentItemId: null,
    ordinal: sec,
    status: failed ? "failed" : "completed",
    title: null,
    toolName: "goat_call",
    input,
    output,
    startedAt: createdAt as never,
    completedAt: createdAt as never,
    updatedAt: createdAt as never,
  };
  return {
    kind: "work",
    id,
    createdAt,
    entry: {
      id,
      createdAt,
      runId,
      label: "goat_call",
      toolTitle: "goat_call",
      tone: failed ? "error" : "tool",
      itemType: "dynamic_tool",
      toolLifecycleStatus: failed ? "failed" : "completed",
      toolData: { input, output },
      structuredPayload: item,
      projectedItem: {
        position: sec,
        sourceThreadId: THREAD_ID,
        sourceItemId: id as TurnItemId,
        visibility: "local",
        item,
      },
    },
  };
}

function makeCommandEntry(
  id: string,
  sec: number,
  command: string,
  failed: boolean,
  runId: RunId | null = RUN_1,
): Extract<TimelineEntry, { kind: "work" }> {
  const createdAt = at(sec);
  const item: OrchestrationV2ProjectedTurnItem["item"] = {
    ...BASE_WIRE_META,
    type: "command_execution",
    id: id as TurnItemId,
    threadId: THREAD_ID,
    runId,
    nodeId: null,
    parentItemId: null,
    ordinal: sec,
    status: failed ? "failed" : "completed",
    title: null,
    input: command,
    output: failed ? "exit code 1" : "ok",
    exitCode: failed ? 1 : 0,
    startedAt: createdAt as never,
    completedAt: createdAt as never,
    updatedAt: createdAt as never,
  };
  return {
    kind: "work",
    id,
    createdAt,
    entry: {
      id,
      createdAt,
      runId,
      label: "Ran command",
      command,
      rawCommand: command,
      toolTitle: "Command",
      tone: failed ? "error" : "tool",
      itemType: "command_execution",
      toolLifecycleStatus: failed ? "failed" : "completed",
      structuredPayload: item,
      projectedItem: {
        position: sec,
        sourceThreadId: THREAD_ID,
        sourceItemId: id as TurnItemId,
        visibility: "local",
        item,
      },
    },
  };
}

function makeProviderErrorEntry(
  id: string,
  sec: number,
  message: string,
  runId: RunId | null = RUN_1,
): Extract<TimelineEntry, { kind: "work" }> {
  const createdAt = at(sec);
  const item: OrchestrationV2ProjectedTurnItem["item"] = {
    ...BASE_WIRE_META,
    type: "error",
    id: id as TurnItemId,
    threadId: THREAD_ID,
    runId,
    nodeId: null,
    parentItemId: null,
    ordinal: sec,
    status: "failed",
    title: null,
    failure: {
      class: "provider_error",
      code: null,
      message,
      retryable: false,
    },
    startedAt: createdAt as never,
    completedAt: createdAt as never,
    updatedAt: createdAt as never,
  };
  return {
    kind: "work",
    id,
    createdAt,
    entry: {
      id,
      createdAt,
      runId,
      label: "Provider error",
      detail: message,
      tone: "info",
      itemType: "error",
      toolLifecycleStatus: "failed",
      sourceActivityKind: "runtime.error",
      structuredPayload: item,
      projectedItem: {
        position: sec,
        sourceThreadId: THREAD_ID,
        sourceItemId: id as TurnItemId,
        visibility: "local",
        item,
      },
    },
  };
}

function makeMessageEntry(
  id: string,
  role: "user" | "assistant",
  text: string,
  sec: number,
  runId: RunId | null = RUN_1,
): Extract<TimelineEntry, { kind: "message" }> {
  const createdAt = at(sec);
  return {
    kind: "message",
    id,
    createdAt,
    message: {
      id: id as MessageId,
      role,
      text,
      runId,
      streaming: false,
      createdAt,
      updatedAt: createdAt,
    },
  };
}

const roots: Array<{ root: Root; el: HTMLElement }> = [];
afterEach(() => {
  while (roots.length > 0) {
    const { root, el } = roots.pop()!;
    act(() => root.unmount());
    el.remove();
  }
});

const fakeSnapshot = {
  state: emptyState(),
  connection: "open" as const,
  everConnected: true,
  disconnectCount: 0,
  fromCache: false,
  outbox: [],
  demo: null,
};
const fakeClient = {
  command: vi.fn(),
  getSnapshot: () => fakeSnapshot,
  subscribe: () => () => {},
  setDocumentHidden: () => {},
} as unknown as HostClient;

function mount(node: ReturnType<typeof createElement>): HTMLElement {
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  act(() =>
    root.render(
      createElement(
        HostProvider as React.ComponentType<
          Omit<React.ComponentProps<typeof HostProvider>, "children"> & {
            children?: React.ReactNode;
          }
        >,
        { value: { client: fakeClient, now: () => new Date(at(1)), desktop: false, build: null } },
        node,
      ),
    ),
  );
  roots.push({ root, el });
  return el;
}

function makeCtx(): TimelineRowSharedState {
  return {
    activeThreadEnvironmentId: "env-test" as never,
    routeThreadKey: "env-test:thr_retry_test",
    threadRef: null,
    markdownCwd: "/repo",
    workspaceRoot: "/repo",
    timestampFormat: "24-hour",
    resolvedTheme: "dark",
    retryableWorkspacePreparationRunIds: new Set(),
    workGroupViewState: {
      scrollPositions: new Map(),
      expandedEntries: new Set(),
    },
    onToggleWorkEntry: () => {},
    onToggleWorkGroup: () => {},
    onToggleTurnFold: () => {},
    onToggleAttemptFold: () => {},
    onOpenThread: () => {},
    onImageExpand: () => {},
  } as unknown as TimelineRowSharedState;
}

describe("deriveMessagesTimelineRows: retry-then-succeed folding & consecutive failure coalescing", () => {
  it("folds superseded failed tool retries inside the work group when the same tool later succeeds in the same turn", () => {
    const entries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Report back", 1, null),
      makeOriginReportEntry("f1", 2, { failed: true, tone: "error", viaGoatCall: true }),
      makeOriginReportEntry("f2", 3, { failed: true, tone: "error", viaGoatCall: false }),
      makeOriginReportEntry("f3", 4, { failed: true, tone: "error", viaGoatCall: true }),
      makeOriginReportEntry("s4", 5, { failed: false, tone: "tool", viaGoatCall: false }),
    ];

    const rows = deriveMessagesTimelineRows({
      timelineEntries: entries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });

    // All 4 entries collapse into a single work-toggle group with hasFailure: false (zero exploded red rows).
    expect(rows.filter((row) => row.kind === "work")).toHaveLength(0);
    const toggle = rows.find((row) => row.kind === "work-toggle");
    expect(toggle?.kind).toBe("work-toggle");
    if (toggle?.kind === "work-toggle") {
      expect(toggle.hiddenCount).toBe(4);
      expect(toggle.hasFailure).toBe(false);
    }
  });

  it("still detects superseded retries under toolCallVisibility: hideSuccessful", () => {
    const entries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Report back", 1, null),
      makeOriginReportEntry("f1", 2, { failed: true, tone: "error" }),
      makeOriginReportEntry("f2", 3, { failed: true, tone: "error" }),
      makeOriginReportEntry("s3", 4, { failed: false, tone: "tool" }),
      makeMessageEntry("a1", "assistant", "Done.", 5, RUN_1),
    ];

    // Even when the turn is expanded, f1 and f2 are detected as superseded by s3 (from unfiltered
    // input.timelineEntries) and stay folded in a work-toggle rather than exploding into red rows.
    const rows = deriveMessagesTimelineRows({
      timelineEntries: entries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      toolCallVisibility: "hideSuccessful",
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });

    expect(rows.filter((row) => row.kind === "work")).toHaveLength(0);
    const toggle = rows.find((row) => row.kind === "work-toggle");
    expect(toggle?.kind).toBe("work-toggle");
    if (toggle?.kind === "work-toggle") {
      expect(toggle.hasFailure).toBe(false);
    }
  });

  it("folds trailing superseded retries after a final assistant reply in both deriveRows and turnFoldLookup", () => {
    const entries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Finish up", 1, null),
      makeMessageEntry("a1", "assistant", "Final answer here.", 2, RUN_1),
      makeOriginReportEntry("f1", 3, { failed: true, tone: "error" }),
      makeOriginReportEntry("f2", 4, { failed: true, tone: "error" }),
      makeOriginReportEntry("s3", 5, { failed: false, tone: "tool" }),
    ];
    const input = {
      timelineEntries: entries,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    };

    const rows = deriveMessagesTimelineRows(input);
    expect(rows.filter((row) => row.kind === "work")).toHaveLength(0);
    expect(rows.some((row) => row.kind === "turn-fold" && row.runId === RUN_1)).toBe(true);

    const foldByEntry = timelineTurnFoldRunIdsByEntryId(input);
    expect(foldByEntry.get("f1")).toBe(RUN_1);
    expect(foldByEntry.get("f2")).toBe(RUN_1);
    expect(foldByEntry.get("s3")).toBe(RUN_1);
  });

  it("coalesces 11 consecutive identical unresolved failed tool calls into 1 row with repeatCount 11", () => {
    const failures = Array.from({ length: 11 }, (_, idx) =>
      makeOriginReportEntry(`fail-${idx + 1}`, idx + 2, {
        failed: true,
        tone: "error",
        viaGoatCall: idx % 2 === 0,
        errorMessage: `summary must be 1 to 4000 characters (got ${4100 + idx})`,
      }),
    );
    const entries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Report back", 1, null),
      ...failures,
    ];

    const rows = deriveMessagesTimelineRows({
      timelineEntries: entries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });

    const workRows = rows.filter((row) => row.kind === "work");
    expect(workRows).toHaveLength(1);
    const merged = workRows[0]!;
    expect(merged.id).toBe("fail-1");
    expect(merged.repeatCount).toBe(11);
    expect(merged.groupedEntries).toHaveLength(1);
    expect(merged.groupedEntries[0]!.id).toBe("fail-11");
    expect(merged.createdAt).toBe(at(12));

    // Render the coalesced row and verify the ×11 count badge is visible.
    const host = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: makeCtx() },
        createElement(
          TimelineRowActivityCtx.Provider,
          { value: IDLE_ACTIVITY },
          createElement(WorkGroupSection, {
            anchorKey: merged.id,
            groupedEntries: merged.groupedEntries,
            isExpandedToolGroup: false,
            displayLabel: merged.displayLabel,
            repeatCount: merged.repeatCount,
          }),
        ),
      ),
    );
    const badge = host.querySelector("[data-work-repeat-count]");
    expect(badge?.getAttribute("data-work-repeat-count")).toBe("11");
    expect(badge?.textContent).toBe("×11");
    expect(host.textContent).toContain("Failed to report to the origin");
    const rowButton = host.querySelector('[role="button"][aria-label]');
    expect(rowButton?.getAttribute("aria-label")).toContain("×11");
    expect(rowButton?.getAttribute("aria-label")).not.toContain(": ×11");
  });

  it("keeps a single unresolved failed tool call visible with no repeatCount badge", () => {
    const entries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Report back", 1, null),
      makeOriginReportEntry("only-fail", 2, { failed: true, tone: "error" }),
    ];

    const rows = deriveMessagesTimelineRows({
      timelineEntries: entries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });

    const workRows = rows.filter((row) => row.kind === "work");
    expect(workRows).toHaveLength(1);
    expect(workRows[0]!.id).toBe("only-fail");
    expect(workRows[0]!.repeatCount).toBeUndefined();
  });

  it("never suppresses or coalesces across distinct unlisted goat_call paths, commands, turns, or attempts", () => {
    // Unlisted goat_call paths (slack.upload vs artifact.read) must not collide.
    const unlistedEntries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Do two things", 1, null),
      makeUnlistedGoatCallEntry("slack-fail", 2, "slack.upload", true),
      makeUnlistedGoatCallEntry("artifact-ok", 3, "artifact.read", false),
    ];
    const unlistedRows = deriveMessagesTimelineRows({
      timelineEntries: unlistedEntries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    expect(
      unlistedRows.some(
        (row) => row.kind === "work" && row.groupedEntries.some((e) => e.id === "slack-fail"),
      ),
    ).toBe(true);

    // Distinct commands: `ls` succeeding does NOT suppress failed `cargo test`.
    const cmdEntries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Run checks", 1, null),
      makeCommandEntry("cmd-fail", 2, "cargo test", true),
      makeCommandEntry("cmd-ok", 3, "ls", false),
    ];
    const cmdRows = deriveMessagesTimelineRows({
      timelineEntries: cmdEntries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    expect(
      cmdRows.some(
        (row) => row.kind === "work" && row.groupedEntries.some((e) => e.id === "cmd-fail"),
      ),
    ).toBe(true);

    // Cross-turn isolation (runless turns separated by user message): Turn 2 success must not hide Turn 1 failure.
    const crossTurnEntries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Turn 1", 1, null),
      makeOriginReportEntry("t1-fail", 2, { runId: null, failed: true, tone: "error" }),
      makeMessageEntry("u2", "user", "Turn 2", 3, null),
      makeOriginReportEntry("t2-ok", 4, { runId: null, failed: false, tone: "tool" }),
    ];
    const crossTurnRows = deriveMessagesTimelineRows({
      timelineEntries: crossTurnEntries,
      expandedRunIds: new Set(["runless:u1" as RunId, "runless:u2" as RunId]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    expect(
      crossTurnRows.some(
        (row) => row.kind === "work" && row.groupedEntries.some((e) => e.id === "t1-fail"),
      ),
    ).toBe(true);

    // Distinct file_search queries must not collide on generic "File search" toolTitle.
    const searchEntries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Search", 1, null),
      {
        kind: "work",
        id: "fs-fail",
        createdAt: at(2),
        entry: {
          id: "fs-fail",
          createdAt: at(2),
          runId: RUN_1,
          label: "Searched files",
          detail: "foo.*",
          toolTitle: "File search",
          tone: "error",
          itemType: "file_search",
          toolLifecycleStatus: "failed",
          structuredPayload: {
            ...BASE_WIRE_META,
            type: "file_search",
            id: "fs-fail" as TurnItemId,
            threadId: THREAD_ID,
            runId: RUN_1,
            nodeId: null,
            parentItemId: null,
            ordinal: 2,
            status: "failed",
            title: null,
            pattern: "foo.*",
            startedAt: at(2) as never,
            completedAt: at(2) as never,
            updatedAt: at(2) as never,
          },
        },
      },
      {
        kind: "work",
        id: "fs-ok",
        createdAt: at(3),
        entry: {
          id: "fs-ok",
          createdAt: at(3),
          runId: RUN_1,
          label: "Searched files",
          detail: "bar.*",
          toolTitle: "File search",
          tone: "tool",
          itemType: "file_search",
          toolLifecycleStatus: "completed",
          structuredPayload: {
            ...BASE_WIRE_META,
            type: "file_search",
            id: "fs-ok" as TurnItemId,
            threadId: THREAD_ID,
            runId: RUN_1,
            nodeId: null,
            parentItemId: null,
            ordinal: 3,
            status: "completed",
            title: null,
            pattern: "bar.*",
            startedAt: at(3) as never,
            completedAt: at(3) as never,
            updatedAt: at(3) as never,
          },
        },
      },
    ];
    const searchRows = deriveMessagesTimelineRows({
      timelineEntries: searchEntries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    expect(
      searchRows.some(
        (row) => row.kind === "work" && row.groupedEntries.some((e) => e.id === "fs-fail"),
      ),
    ).toBe(true);

    // Distinct attempts must not coalesce consecutive failures across attempt boundaries.
    const attemptEntries: TimelineEntry[] = [
      makeOriginReportEntry("a1-fail", 2, { failed: true, tone: "error", attemptId: ATTEMPT_1 }),
      makeOriginReportEntry("a2-fail", 3, { failed: true, tone: "error", attemptId: ATTEMPT_2 }),
    ];
    const attemptRows = deriveMessagesTimelineRows({
      timelineEntries: attemptEntries,
      expandedRunIds: new Set([RUN_1]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    expect(attemptRows.filter((row) => row.kind === "work")).toHaveLength(2);
  });

  it("does not coalesce distinct provider error messages, but coalesces identical ones and preserves streaming parity", () => {
    const distinctErrors: TimelineEntry[] = [
      makeProviderErrorEntry("e1", 2, "Rate limit exceeded", RUN_2),
      makeProviderErrorEntry("e2", 3, "Model context length exceeded", RUN_2),
    ];
    const distinctRows = deriveMessagesTimelineRows({
      timelineEntries: distinctErrors,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    expect(distinctRows.filter((row) => row.kind === "work")).toHaveLength(2);

    const identicalErrors: TimelineEntry[] = [
      makeProviderErrorEntry("e1", 2, "Upstream 502 Bad Gateway", RUN_2),
      makeProviderErrorEntry("e2", 3, "Upstream 502 Bad Gateway", RUN_2),
      makeProviderErrorEntry("e3", 4, "Upstream 502 Bad Gateway", RUN_2),
    ];
    const identicalRows = deriveMessagesTimelineRows({
      timelineEntries: identicalErrors,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    const merged = identicalRows.filter((row) => row.kind === "work");
    expect(merged).toHaveLength(1);
    expect(merged[0]!.repeatCount).toBe(3);
    const errorHost = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: makeCtx() },
        createElement(
          TimelineRowActivityCtx.Provider,
          { value: IDLE_ACTIVITY },
          createElement(WorkGroupSection, {
            anchorKey: merged[0]!.id,
            groupedEntries: merged[0]!.groupedEntries,
            isExpandedToolGroup: false,
            repeatCount: merged[0]!.repeatCount,
          }),
        ),
      ),
    );
    expect(errorHost.querySelector("[data-work-repeat-count]")?.textContent).toBe("×3");

    // Streaming fast-path stays equal to full derive when a superseded tone=error sits in active tail.
    const liveEntriesBefore: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Go", 1, null),
      makeOriginReportEntry("f1", 2, { failed: true, tone: "error" }),
      makeOriginReportEntry("s2", 3, { failed: false, tone: "tool" }),
      {
        kind: "work",
        id: "r3",
        createdAt: at(4),
        entry: {
          id: "r3",
          createdAt: at(4),
          runId: RUN_1,
          label: "Thinking",
          detail: "",
          tone: "thinking",
          itemType: "reasoning",
          toolLifecycleStatus: "inProgress",
        },
      },
    ];
    const liveEntriesAfter: TimelineEntry[] = [
      ...liveEntriesBefore.slice(0, 3),
      {
        kind: "work",
        id: "r3",
        createdAt: at(4),
        entry: {
          id: "r3",
          createdAt: at(4),
          runId: RUN_1,
          label: "Thinking",
          detail: "Summarizing results",
          tone: "thinking",
          itemType: "reasoning",
          toolLifecycleStatus: "inProgress",
        },
      },
    ];
    const baseLiveInput = {
      isWorking: true,
      runningRunId: RUN_1,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    };
    const prev = deriveMessagesTimelineRowsWithState({
      ...baseLiveInput,
      timelineEntries: liveEntriesBefore,
    });
    const next = deriveMessagesTimelineRowsWithState(
      { ...baseLiveInput, timelineEntries: liveEntriesAfter },
      prev,
    );
    expect(next.rows).toEqual(deriveMessagesTimelineRows(next.input));
  });

  it("handles completed dynamic_tool items whose MCP output carries status: error (retry-then-succeed and itemized coalescing)", () => {
    const makeMcpOutputError = (id: string, sec: number, runId: RunId = RUN_1) => {
      const base = makeOriginReportEntry(id, sec, { runId, failed: true, tone: "tool", viaGoatCall: true });
      const item = {
        ...base.entry.structuredPayload!,
        status: "completed" as const,
      };
      return {
        ...base,
        entry: {
          ...base.entry,
          toolLifecycleStatus: "completed" as const,
          structuredPayload: item,
          projectedItem: { ...base.entry.projectedItem!, item },
        },
      };
    };

    // Trailing MCP error output after final reply superseded by later success folds cleanly.
    const trailingEntries: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Report", 1, null),
      makeMessageEntry("a1", "assistant", "All done.", 2, RUN_1),
      makeMcpOutputError("m1", 3, RUN_1),
      makeMcpOutputError("m2", 4, RUN_1),
      makeOriginReportEntry("m3", 5, { runId: RUN_1, failed: false, tone: "tool" }),
    ];
    const trailingRows = deriveMessagesTimelineRows({
      timelineEntries: trailingEntries,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    expect(trailingRows.filter((row) => row.kind === "work")).toHaveLength(0);
    expect(trailingRows.some((row) => row.kind === "turn-fold" && row.runId === RUN_1)).toBe(true);

    // Unresolved consecutive MCP error outputs inside a failed (itemized) run coalesce to ×3.
    const itemizedEntries: TimelineEntry[] = [
      makeMcpOutputError("im1", 2, RUN_2),
      makeMcpOutputError("im2", 3, RUN_2),
      makeMcpOutputError("im3", 4, RUN_2),
      makeProviderErrorEntry("err-end", 5, "Run aborted", RUN_2),
    ];
    const itemizedRows = deriveMessagesTimelineRows({
      timelineEntries: itemizedEntries,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    const workRows = itemizedRows.filter((row) => row.kind === "work");
    expect(workRows).toHaveLength(2);
    expect(workRows[0]!.id).toBe("im1");
    expect(workRows[0]!.repeatCount).toBe(3);
    expect(workRows[1]!.id).toBe("err-end");
    expect(workRows[1]!.repeatCount).toBeUndefined();
  });
});
