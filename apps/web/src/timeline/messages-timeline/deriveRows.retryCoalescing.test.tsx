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
const BASE_WIRE_META = { providerThreadId: null, providerTurnId: null, nativeItemRef: null } as const;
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

function makeWorkEntry(
  id: string,
  sec: number,
  runId: RunId | null,
  itemBody: Record<string, unknown>,
  entryFields: Omit<WorkLogEntry, "id" | "createdAt" | "runId" | "structuredPayload" | "projectedItem">,
  opts: { withProjected?: boolean; attemptId?: RunAttemptId } = {},
): Extract<TimelineEntry, { kind: "work" }> {
  const createdAt = at(sec);
  const item = {
    ...BASE_WIRE_META,
    id: id as TurnItemId,
    threadId: THREAD_ID,
    runId,
    nodeId: null,
    parentItemId: null,
    ordinal: sec,
    title: null,
    startedAt: createdAt as never,
    completedAt: createdAt as never,
    updatedAt: createdAt as never,
    ...itemBody,
  } as unknown as OrchestrationV2ProjectedTurnItem["item"];
  const projectedItem: OrchestrationV2ProjectedTurnItem = {
    position: sec,
    sourceThreadId: THREAD_ID,
    sourceItemId: id as TurnItemId,
    visibility: "local",
    item,
  };
  return {
    kind: "work",
    id,
    createdAt,
    entry: {
      id,
      createdAt,
      runId,
      ...entryFields,
      structuredPayload: item,
      ...(opts.withProjected === false ? {} : { projectedItem }),
    },
    ...(opts.attemptId
      ? {
          attempt: {
            id: opts.attemptId,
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
) {
  const failed = options.failed ?? true;
  const runId = options.runId === undefined ? RUN_1 : options.runId;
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
  const status = failed ? "failed" : "completed";
  return makeWorkEntry(
    id,
    sec,
    runId,
    { type: "dynamic_tool", status, toolName, input, output },
    {
      label: "goat_origin_report",
      toolTitle: toolName,
      tone: options.tone ?? (failed ? "error" : "tool"),
      itemType: "dynamic_tool",
      toolLifecycleStatus: status,
      toolData: { input, output },
    },
    { ...(options.attemptId ? { attemptId: options.attemptId } : {}) },
  );
}

const makeUnlistedGoatCallEntry = (id: string, sec: number, path: string, failed: boolean, runId: RunId | null = RUN_1) => {
  const input = { path, args: { text: "hello" } };
  const output = failed ? { status: "error", error: { message: "boom" } } : { status: "ok" };
  const status = failed ? "failed" : "completed";
  return makeWorkEntry(
    id,
    sec,
    runId,
    { type: "dynamic_tool", status, toolName: "goat_call", input, output },
    { label: "goat_call", toolTitle: "goat_call", tone: failed ? "error" : "tool", itemType: "dynamic_tool", toolLifecycleStatus: status, toolData: { input, output } },
  );
};

const makeCommandEntry = (id: string, sec: number, command: string, failed: boolean, runId: RunId | null = RUN_1) => {
  const status = failed ? "failed" : "completed";
  return makeWorkEntry(
    id,
    sec,
    runId,
    { type: "command_execution", status, input: command, output: failed ? "exit code 1" : "ok", exitCode: failed ? 1 : 0 },
    { label: "Ran command", command, rawCommand: command, toolTitle: "Command", tone: failed ? "error" : "tool", itemType: "command_execution", toolLifecycleStatus: status },
  );
};

const makeFileSearchEntry = (id: string, sec: number, pattern: string, failed: boolean, runId: RunId | null = RUN_1) => {
  const status = failed ? "failed" : "completed";
  return makeWorkEntry(
    id,
    sec,
    runId,
    { type: "file_search", status, pattern },
    { label: "Searched files", detail: pattern, toolTitle: "File search", tone: failed ? "error" : "tool", itemType: "file_search", toolLifecycleStatus: status },
    { withProjected: false },
  );
};

const makeProviderErrorEntry = (id: string, sec: number, message: string, runId: RunId | null = RUN_1) =>
  makeWorkEntry(
    id,
    sec,
    runId,
    { type: "error", status: "failed", failure: { class: "provider_error", code: null, message, retryable: false } },
    { label: "Provider error", detail: message, tone: "info", itemType: "error", toolLifecycleStatus: "failed", sourceActivityKind: "runtime.error" },
  );

const makeThinkingEntry = (id: string, sec: number, detail: string, runId: RunId = RUN_1): Extract<TimelineEntry, { kind: "work" }> => ({
  kind: "work",
  id,
  createdAt: at(sec),
  entry: { id, createdAt: at(sec), runId, label: "Thinking", detail, tone: "thinking", itemType: "reasoning", toolLifecycleStatus: "inProgress" },
});

const makeMessageEntry = (id: string, role: "user" | "assistant", text: string, sec: number, runId: RunId | null = RUN_1): Extract<TimelineEntry, { kind: "message" }> => ({
  kind: "message",
  id,
  createdAt: at(sec),
  message: { id: id as MessageId, role, text, runId, streaming: false, createdAt: at(sec), updatedAt: at(sec) },
});

const deriveRows = (
  timelineEntries: TimelineEntry[],
  extra: Partial<Parameters<typeof deriveMessagesTimelineRows>[0]> = {},
) =>
  deriveMessagesTimelineRows({
    timelineEntries,
    isWorking: false,
    turnDiffSummaries: [],
    supportsConversationRollback: false,
    ...extra,
  });

const hasWorkEntry = (rows: ReturnType<typeof deriveRows>, id: string) =>
  rows.some((row) => row.kind === "work" && row.groupedEntries.some((e) => e.id === id));

const roots: Array<{ root: Root; el: HTMLElement }> = [];
afterEach(() => {
  while (roots.length > 0) {
    const { root, el } = roots.pop()!;
    act(() => root.unmount());
    el.remove();
  }
});

const fakeSnapshot = { state: emptyState(), connection: "open" as const, everConnected: true, disconnectCount: 0, fromCache: false, outbox: [], demo: null };
const fakeClient = { command: vi.fn(), getSnapshot: () => fakeSnapshot, subscribe: () => () => {}, setDocumentHidden: () => {} } as unknown as HostClient;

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
    workGroupViewState: { scrollPositions: new Map(), expandedEntries: new Set() },
    onToggleWorkEntry: () => {},
    onToggleWorkGroup: () => {},
    onToggleTurnFold: () => {},
    onToggleAttemptFold: () => {},
    onOpenThread: () => {},
    onImageExpand: () => {},
  } as unknown as TimelineRowSharedState;
}

function mountWorkGroup(row: Extract<ReturnType<typeof deriveRows>[number], { kind: "work" }>, includeLabel = false): HTMLElement {
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  act(() =>
    root.render(
      createElement(
        HostProvider as React.ComponentType<Omit<React.ComponentProps<typeof HostProvider>, "children"> & { children?: React.ReactNode }>,
        { value: { client: fakeClient, now: () => new Date(at(1)), desktop: false, build: null } },
        createElement(
          TimelineRowCtx.Provider,
          { value: makeCtx() },
          createElement(
            TimelineRowActivityCtx.Provider,
            { value: IDLE_ACTIVITY },
            createElement(WorkGroupSection, {
              anchorKey: row.id,
              groupedEntries: row.groupedEntries,
              isExpandedToolGroup: false,
              ...(includeLabel ? { displayLabel: row.displayLabel } : {}),
              repeatCount: row.repeatCount,
            }),
          ),
        ),
      ),
    ),
  );
  roots.push({ root, el });
  return el;
}

describe("deriveMessagesTimelineRows: retry-then-succeed folding & consecutive failure coalescing", () => {
  it("folds superseded failed tool retries inside the work group when the same tool later succeeds in the same turn", () => {
    const rows = deriveRows(
      [
        makeMessageEntry("u1", "user", "Report back", 1, null),
        makeOriginReportEntry("f1", 2, { failed: true, tone: "error", viaGoatCall: true }),
        makeOriginReportEntry("f2", 3, { failed: true, tone: "error", viaGoatCall: false }),
        makeOriginReportEntry("f3", 4, { failed: true, tone: "error", viaGoatCall: true }),
        makeOriginReportEntry("s4", 5, { failed: false, tone: "tool", viaGoatCall: false }),
      ],
      { expandedRunIds: new Set([RUN_1]) },
    );
    expect(rows.filter((row) => row.kind === "work")).toHaveLength(0);
    const toggle = rows.find((row) => row.kind === "work-toggle");
    expect(toggle).toMatchObject({ kind: "work-toggle", hiddenCount: 4, hasFailure: false });
  });

  it("still detects superseded retries under toolCallVisibility: hideSuccessful", () => {
    const rows = deriveRows(
      [
        makeMessageEntry("u1", "user", "Report back", 1, null),
        makeOriginReportEntry("f1", 2, { failed: true, tone: "error" }),
        makeOriginReportEntry("f2", 3, { failed: true, tone: "error" }),
        makeOriginReportEntry("s3", 4, { failed: false, tone: "tool" }),
        makeMessageEntry("a1", "assistant", "Done.", 5, RUN_1),
      ],
      { expandedRunIds: new Set([RUN_1]), toolCallVisibility: "hideSuccessful" },
    );
    expect(rows.filter((row) => row.kind === "work")).toHaveLength(0);
    expect(rows.find((row) => row.kind === "work-toggle")).toMatchObject({ kind: "work-toggle", hasFailure: false });
  });

  it("folds trailing superseded retries after a final assistant reply in both deriveRows and turnFoldLookup", () => {
    const input = {
      timelineEntries: [
        makeMessageEntry("u1", "user", "Finish up", 1, null),
        makeMessageEntry("a1", "assistant", "Final answer here.", 2, RUN_1),
        makeOriginReportEntry("f1", 3, { failed: true, tone: "error" }),
        makeOriginReportEntry("f2", 4, { failed: true, tone: "error" }),
        makeOriginReportEntry("s3", 5, { failed: false, tone: "tool" }),
      ],
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    };
    const rows = deriveMessagesTimelineRows(input);
    expect(rows.filter((row) => row.kind === "work")).toHaveLength(0);
    expect(rows.some((row) => row.kind === "turn-fold" && row.runId === RUN_1)).toBe(true);

    const foldByEntry = timelineTurnFoldRunIdsByEntryId(input);
    expect([foldByEntry.get("f1"), foldByEntry.get("f2"), foldByEntry.get("s3")]).toEqual([RUN_1, RUN_1, RUN_1]);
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
    const workRows = deriveRows([makeMessageEntry("u1", "user", "Report back", 1, null), ...failures], { expandedRunIds: new Set([RUN_1]) })
      .filter((row) => row.kind === "work");
    expect(workRows).toHaveLength(1);
    const merged = workRows[0]!;
    expect(merged.id).toBe("fail-1");
    expect(merged.repeatCount).toBe(11);
    expect(merged.groupedEntries).toHaveLength(1);
    expect(merged.groupedEntries[0]!.id).toBe("fail-11");
    expect(merged.createdAt).toBe(at(12));

    const host = mountWorkGroup(merged, true);
    const badge = host.querySelector("[data-work-repeat-count]");
    expect(badge?.getAttribute("data-work-repeat-count")).toBe("11");
    expect(badge?.textContent).toBe("×11");
    expect(host.textContent).toContain("Failed to report to the origin");
    const rowButton = host.querySelector('[role="button"][aria-label]');
    expect(rowButton?.getAttribute("aria-label")).toContain("×11");
    expect(rowButton?.getAttribute("aria-label")).not.toContain(": ×11");
  });

  it("keeps a single unresolved failed tool call visible with no repeatCount badge", () => {
    const workRows = deriveRows(
      [makeMessageEntry("u1", "user", "Report back", 1, null), makeOriginReportEntry("only-fail", 2, { failed: true, tone: "error" })],
      { expandedRunIds: new Set([RUN_1]) },
    ).filter((row) => row.kind === "work");
    expect(workRows).toHaveLength(1);
    expect(workRows[0]!.id).toBe("only-fail");
    expect(workRows[0]!.repeatCount).toBeUndefined();
  });

  it("never suppresses or coalesces across distinct unlisted goat_call paths, commands, turns, or attempts", () => {
    const nonCollidingCases: Array<{ entries: TimelineEntry[]; expectedId: string; expandedRunIds: Set<RunId> }> = [
      {
        entries: [makeMessageEntry("u1", "user", "Do two things", 1, null), makeUnlistedGoatCallEntry("slack-fail", 2, "slack.upload", true), makeUnlistedGoatCallEntry("artifact-ok", 3, "artifact.read", false)],
        expectedId: "slack-fail",
        expandedRunIds: new Set([RUN_1]),
      },
      {
        entries: [makeMessageEntry("u1", "user", "Run checks", 1, null), makeCommandEntry("cmd-fail", 2, "cargo test", true), makeCommandEntry("cmd-ok", 3, "ls", false)],
        expectedId: "cmd-fail",
        expandedRunIds: new Set([RUN_1]),
      },
      {
        entries: [makeMessageEntry("u1", "user", "Turn 1", 1, null), makeOriginReportEntry("t1-fail", 2, { runId: null, failed: true, tone: "error" }), makeMessageEntry("u2", "user", "Turn 2", 3, null), makeOriginReportEntry("t2-ok", 4, { runId: null, failed: false, tone: "tool" })],
        expectedId: "t1-fail",
        expandedRunIds: new Set(["runless:u1" as RunId, "runless:u2" as RunId]),
      },
      {
        entries: [makeMessageEntry("u1", "user", "Search", 1, null), makeFileSearchEntry("fs-fail", 2, "foo.*", true), makeFileSearchEntry("fs-ok", 3, "bar.*", false)],
        expectedId: "fs-fail",
        expandedRunIds: new Set([RUN_1]),
      },
    ];
    for (const { entries, expectedId, expandedRunIds } of nonCollidingCases) {
      expect(hasWorkEntry(deriveRows(entries, { expandedRunIds }), expectedId), expectedId).toBe(true);
    }

    const attemptRows = deriveRows(
      [makeOriginReportEntry("a1-fail", 2, { failed: true, tone: "error", attemptId: ATTEMPT_1 }), makeOriginReportEntry("a2-fail", 3, { failed: true, tone: "error", attemptId: ATTEMPT_2 })],
      { expandedRunIds: new Set([RUN_1]) },
    );
    expect(attemptRows.filter((row) => row.kind === "work")).toHaveLength(2);
  });

  it("does not coalesce distinct provider error messages, but coalesces identical ones and preserves streaming parity", () => {
    expect(
      deriveRows([makeProviderErrorEntry("e1", 2, "Rate limit exceeded", RUN_2), makeProviderErrorEntry("e2", 3, "Model context length exceeded", RUN_2)]).filter((row) => row.kind === "work"),
    ).toHaveLength(2);

    const merged = deriveRows([
      makeProviderErrorEntry("e1", 2, "Upstream 502 Bad Gateway", RUN_2),
      makeProviderErrorEntry("e2", 3, "Upstream 502 Bad Gateway", RUN_2),
      makeProviderErrorEntry("e3", 4, "Upstream 502 Bad Gateway", RUN_2),
    ]).filter((row) => row.kind === "work");
    expect(merged).toHaveLength(1);
    expect(merged[0]!.repeatCount).toBe(3);
    expect(mountWorkGroup(merged[0]!).querySelector("[data-work-repeat-count]")?.textContent).toBe("×3");

    const liveHead: TimelineEntry[] = [
      makeMessageEntry("u1", "user", "Go", 1, null),
      makeOriginReportEntry("f1", 2, { failed: true, tone: "error" }),
      makeOriginReportEntry("s2", 3, { failed: false, tone: "tool" }),
    ];
    const baseLiveInput = { isWorking: true, runningRunId: RUN_1, turnDiffSummaries: [], supportsConversationRollback: false };
    const prev = deriveMessagesTimelineRowsWithState({ ...baseLiveInput, timelineEntries: [...liveHead, makeThinkingEntry("r3", 4, "")] });
    const next = deriveMessagesTimelineRowsWithState({ ...baseLiveInput, timelineEntries: [...liveHead, makeThinkingEntry("r3", 4, "Summarizing results")] }, prev);
    expect(next.rows).toEqual(deriveMessagesTimelineRows(next.input));
  });

  it("handles completed dynamic_tool items whose MCP output carries status: error (retry-then-succeed and itemized coalescing)", () => {
    const makeMcpOutputError = (id: string, sec: number, runId: RunId = RUN_1) => {
      const base = makeOriginReportEntry(id, sec, { runId, failed: true, tone: "tool", viaGoatCall: true });
      const item = { ...base.entry.structuredPayload!, status: "completed" as const };
      return {
        ...base,
        entry: { ...base.entry, toolLifecycleStatus: "completed" as const, structuredPayload: item, projectedItem: { ...base.entry.projectedItem!, item } },
      };
    };

    const trailingRows = deriveRows([
      makeMessageEntry("u1", "user", "Report", 1, null),
      makeMessageEntry("a1", "assistant", "All done.", 2, RUN_1),
      makeMcpOutputError("m1", 3, RUN_1),
      makeMcpOutputError("m2", 4, RUN_1),
      makeOriginReportEntry("m3", 5, { runId: RUN_1, failed: false, tone: "tool" }),
    ]);
    expect(trailingRows.filter((row) => row.kind === "work")).toHaveLength(0);
    expect(trailingRows.some((row) => row.kind === "turn-fold" && row.runId === RUN_1)).toBe(true);

    const workRows = deriveRows([
      makeMcpOutputError("im1", 2, RUN_2),
      makeMcpOutputError("im2", 3, RUN_2),
      makeMcpOutputError("im3", 4, RUN_2),
      makeProviderErrorEntry("err-end", 5, "Run aborted", RUN_2),
    ]).filter((row) => row.kind === "work");
    expect(workRows).toHaveLength(2);
    expect(workRows[0]!.id).toBe("im1");
    expect(workRows[0]!.repeatCount).toBe(3);
    expect(workRows[1]!.id).toBe("err-end");
    expect(workRows[1]!.repeatCount).toBeUndefined();
  });
});
