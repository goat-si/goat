import { describe, expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadProjection } from "@goat2/contracts";
import { COMMAND_OUTPUT_TAIL_UTF16, type LogLine, type ThreadCard, type TurnItem } from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import { derivePendingThreadRequests } from "../state/threadRequests.ts";
import { presentRunStartHold, presentRunStop } from "../state/threadExecution.ts";
import { runStopRequested } from "../state/threadWorkflows.ts";
import { hasMissingPendingRequestCard } from "../state/threadPendingRequestCache.ts";
import { getGoat2ProjectionFollowUpMode } from "@goat2/client/thread-confirmation";
import { deriveGoat2PendingQueueIds } from "./threadProjectionQueue.ts";
import {
  appendStream,
  applyItemStarted,
  applyTextAppend,
  applyThreadCaughtUp,
  applyThreadEvent,
  applyThreadEvents,
  applyThreadPage,
  applyThreadReset,
  applyThreadUsage,
  DEFAULT_THREAD_PAGE_LIMIT,
  earlierHistoryBeforeSeq,
  emptyThreadState,
  GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD,
  hasEarlierThreadHistory,
  hasVisibleTimelineContent,
  keepTail,
  MAX_EXPANDED_THREAD_LINES,
  MAX_IN_MEMORY_THREAD_LINES,
  projectGoat2Thread,
  projectTurnItem,
} from "./threadProjection.ts";

const decoderSpy = vi.hoisted(() => ({
  syncCompileCount: 0,
  optionCompileCount: 0,
  decodeTurnItemOptionCalls: 0,
}));
vi.mock("effect/Schema", async (importOriginal) => {
  const actual = await importOriginal<typeof import("effect/Schema")>();
  return {
    ...actual,
    decodeUnknownSync: ((...args: Parameters<typeof actual.decodeUnknownSync>) => {
      decoderSpy.syncCompileCount += 1;
      return actual.decodeUnknownSync(...args);
    }) as typeof actual.decodeUnknownSync,
    decodeUnknownOption: ((...args: Parameters<typeof actual.decodeUnknownOption>) => {
      decoderSpy.optionCompileCount += 1;
      return actual.decodeUnknownOption(...args);
    }) as typeof actual.decodeUnknownOption,
  };
});
vi.mock("./threadProjectionDetails.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./threadProjectionDetails.ts")>();
  return {
    ...actual,
    decodeTurnItemOption: ((...args: Parameters<typeof actual.decodeTurnItemOption>) => {
      decoderSpy.decodeTurnItemOptionCalls += 1;
      return actual.decodeTurnItemOption(...args);
    }) as typeof actual.decodeTurnItemOption,
  };
});
const planSwitch = vi.hoisted(() => ({ on: false }));
vi.mock("@goat2/client/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return planSwitch.on;
  },
}));const AT = "2026-11-01T00:00:00.000Z";
const AT2 = "2026-11-01T00:01:00.000Z";

const baseItem = (id: string, ordinal = 0, runId: string | null = "run-1") => ({
  id,
  threadId: "t-1",
  runId,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal,
  status: "completed",
  title: null,
  startedAt: AT,
  completedAt: AT,
  updatedAt: AT,
});

const makeCard = (overrides: Partial<ThreadCard> = {}): ThreadCard => ({
  id: "t-1",
  kind: "human",
  title: "Checkpoint Title",
  projectId: null,
  botId: null,
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/workspace/app",
  },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "Latest excerpt",
  children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer",
  archivedAt: null,
  updatedAt: AT,
  epoch: "ep-1",
  appliedSeq: 5,
  cardSeq: 1,
  ...overrides,
});

const makeLine = <T extends LogLine["type"]>(
  seq: number,
  body: Extract<LogLine, { type: T }>,
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT });

describe("projectTurnItem", () => {
  it("projects all 19 known v1-compatible TurnItem variants with DateTime and nodeId: null", () => {
    const items: Array<TurnItem> = [
      { ...baseItem("i-1", 0), type: "user_message", createdBy: "user", creationSource: "web", messageId: "m-1", inputIntent: "turn_start", text: "Hello", attachments: [] },
      { ...baseItem("i-2", 1), type: "assistant_message", messageId: "m-2", text: "Hi there", streaming: false },
      { ...baseItem("i-3", 2), type: "reasoning", text: "Thinking...", streaming: false },
      { ...baseItem("i-4", 3), type: "proposed_plan", planId: "p-1", markdown: "# Plan", streaming: false },
      { ...baseItem("i-5", 4), type: "todo_list", planId: "p-2", steps: [{ id: "s-1", text: "Do thing", status: "completed" }], explanation: "Notes" },
      { ...baseItem("i-6", 5), type: "user_input_request", requestId: "req-q", questions: [{ id: "q1", header: "Choice", question: "Pick one?", options: [{ label: "A", description: "Option A" }] }] },
      { ...baseItem("i-7", 6), type: "approval_request", requestId: "req-a", requestKind: "command", prompt: "Run ls?", reason: "Inspect files", options: [{ decision: "accept", label: "Allow" }] },
      { ...baseItem("i-8", 7), type: "file_change", fileName: "src/a.ts", additions: 3, deletions: 1, diffStr: "+x", changes: [{ operation: "modify", path: "src/a.ts" }] },
      { ...baseItem("i-9", 8), type: "command_execution", input: "echo hi", commandActions: [{ type: "read", path: "README.md" }], output: "hi\n", exitCode: 0 },
      { ...baseItem("i-10", 9), type: "web_search", patterns: ["goat"], results: [{ title: "GOAT", url: "https://example.com", snippet: "docs" }] },
      { ...baseItem("i-11", 10), type: "file_search", pattern: "*.ts", results: [{ fileName: "index.ts", line: 1, column: 2, preview: "export" }] },
      { ...baseItem("i-12", 11), type: "checkpoint", checkpointId: "cp-1", scopeId: "sc-1", files: [{ path: "a.ts", kind: "modified", additions: 1, deletions: 0 }] },
      { ...baseItem("i-13", 12), type: "thread_created", targetThreadId: "child-1", targetRunId: "run-c", targetProviderInstanceId: "codex", targetModel: "gpt-5" },
      { ...baseItem("i-14", 13), type: "dynamic_tool", toolName: "custom_tool", input: { a: 1 }, output: { ok: true }, toolSummary: "ran" },
      { ...baseItem("i-15", 14), type: "compaction", driver: "codex", summary: "Compacted", beforeTokenCount: 1000, afterTokenCount: 200 },
      { ...baseItem("i-16", 15), type: "handoff", contextHandoffId: "h-1", fromProviderInstanceIds: ["codex"], toProviderInstanceId: "claude", strategy: "full_thread_summary", summary: "Moved", handoffStatus: "ready" },
      { ...baseItem("i-17", 16), type: "system_notice", message: "Notice", severity: "info" },
      { ...baseItem("i-18", 17), type: "error", failure: { class: "provider_error", message: "Boom", code: "E_BOOM", retryable: true }, retry: { attempt: 1, maxAttempts: 3, retryDelayMs: 500 } },
      { ...baseItem("i-19", 18), type: "subagent", subagentId: "sub-1", origin: "app_owned", driver: "codex", providerInstanceId: "codex", childThreadId: "t-child", prompt: "Inspect", result: "Done" },
    ];

    for (const item of items) {
      const projected = projectTurnItem(item);
      expect(projected).not.toBeNull();
      expect(projected?.type).toBe(item.type);
      expect(projected?.nodeId).toBeNull();
      expect(DateTime.isDateTime(projected?.updatedAt)).toBe(true);
    }
  });

  it("sanitizes blank strings, clamps unknown statuses/requestKinds, and drops invalid attachments", () => {
    const user = projectTurnItem({
      ...baseItem("u-1"),
      status: "future_status",
      type: "user_message",
      createdBy: "user",
      creationSource: "web",
      messageId: "m-1",
      inputIntent: "turn_start",
      text: "Check files",
      attachments: [
        { type: "image", id: "img_1", name: "ok.png", mimeType: "image/png", sizeBytes: 120 },
        { type: "image", id: "bad id with spaces!", name: "", mimeType: "not-image", sizeBytes: -5 } as never,
      ],
    });
    expect(user?.status).toBe("completed");
    expect(user?.type === "user_message" ? user.attachments.length : -1).toBe(1);

    const approval = projectTurnItem({
      ...baseItem("a-1"),
      type: "approval_request",
      requestId: "r-1",
      requestKind: "unknown_future_kind",
      prompt: "Allow?",
    });
    expect(approval?.type === "approval_request" ? approval.requestKind : null).toBe("permission");

    const fileChange = projectTurnItem({ ...baseItem("fc-1"), type: "file_change", fileName: "   " });
    expect(fileChange?.type === "file_change" ? fileChange.fileName : null).toBe("file");

    const created = projectTurnItem({
      ...baseItem("tc-1"),
      type: "thread_created",
      targetThreadId: "t-2",
      targetRunId: null,
      targetProviderInstanceId: "codex",
      targetModel: "   ",
    });
    expect(created?.type === "thread_created" ? created.targetModel : null).toBe("unknown");

    const err = projectTurnItem({
      ...baseItem("e-1"),
      type: "error",
      failure: { class: "unknown", message: "  ", code: "   ", retryable: null },
    });
    expect(err?.type === "error" ? err.failure : null).toMatchObject({ message: "Unknown error", code: null });

    const q = projectTurnItem({
      ...baseItem("q-1"),
      type: "user_input_request",
      requestId: "rq-1",
      questions: [{ id: " ", header: " ", question: " ", options: [{ label: " ", description: " " }] }],
    });
    expect(q?.type === "user_input_request" ? q.questions[0] : null).toMatchObject({
      id: "q-1",
      header: "Question",
      question: "Please respond",
      options: [{ label: "Option 1", description: "Option 1" }],
    });
  });

  it("omits blank workspace logs while preserving useful output and retryability", () => {
    const project = (log: string) => projectTurnItem({
      ...baseItem("wp-log"), type: "workspace_preparation", status: "failed",
      error: "Folder unavailable", reason: "folder_io_error", canRetry: true, log,
    });
    for (const blank of ["", "  \t\n", "```\n \n```"]) {
      const item = project(blank);
      expect(item).toMatchObject({ type: "error", failure: { retryable: true, code: "folder_io_error" } });
      expect(item).not.toHaveProperty("failure.log");
    }
    const log = "  git fetch\n    network unavailable";
    expect(project(log)).toMatchObject({ failure: { log } });
  });

  it("projects screen_cell and workspace_preparation and returns null for unknown or invalid-date items", () => {
    expect(projectTurnItem({
      ...baseItem("sc-1"),
      type: "screen_cell",
      cellStatus: "completed",
      action: "click",
      durationMs: 10,
      images: [],
    })).toMatchObject({
      id: "sc-1",
      type: "dynamic_tool",
      toolName: "screen_run",
      toolSummary: "click · completed · 10ms",
    });
    expect(projectTurnItem({
      ...baseItem("wp-1"),
      type: "workspace_preparation",
      error: "git failed",
      canRetry: true,
      log: null,
    })).toMatchObject({
      id: "wp-1",
      type: "error",
      failure: { message: "git failed", code: "workspace_preparation", retryable: true },
    });
    expect(projectTurnItem({
      ...baseItem("wp-setup"), type: "workspace_preparation", error: "Approval needed",
      canRetry: true, log: null, reason: "setup_script",
      setupScriptApproval: { name: "Setup", command: "make setup", digest: "a".repeat(64) },
    })).toMatchObject({ type: "error", failure: { code: "setup_script", retryable: true,
      setupScriptApproval: { name: "Setup", command: "make setup", digest: "a".repeat(64) } } });
    expect(projectTurnItem({
      ...baseItem("unk-1"),
      type: "future_widget" as never,
    } as TurnItem)).toBeNull();
    expect(projectTurnItem({
      ...baseItem("bad-date"),
      updatedAt: "not-a-timestamp",
      type: "reasoning",
      text: "x",
      streaming: false,
    })).toBeNull();
  });
});

describe("appendStream and keepTail", () => {
  it("handles replace, offset-0 duplicate guard, overlap, append, gap, and divergence", () => {
    expect(appendStream(null, { offset: 0, text: "hello" })).toEqual({ base: 0, text: "hello" });
    expect(appendStream({ base: 0, text: "hello world" }, { offset: 0, text: "hello" })).toBe("same");
    expect(appendStream({ base: 5, text: " world" }, { offset: 0, text: "hello" })).toBe("same");
    expect(appendStream({ base: 5, text: " world" }, { offset: 0, text: "hello wo" })).toBe("same");
    expect(appendStream({ base: 0, text: "hello" }, { offset: 5, text: " world" })).toEqual({ base: 0, text: "hello world" });
    expect(appendStream({ base: 0, text: "hello world" }, { offset: 6, text: "world!" })).toEqual({ base: 0, text: "hello world!" });
    expect(appendStream({ base: 0, text: "hello world" }, { offset: 2, text: "llo" })).toBe("same");
    expect(appendStream({ base: 0, text: "hello" }, { offset: 10, text: "gap" })).toBe("resync");
    expect(appendStream({ base: 0, text: "hello" }, { offset: 2, text: "XX" })).toBe("resync");
    expect(appendStream({ base: 0, text: "hello" }, { offset: 12, text: "tail", replace: true })).toEqual({ base: 12, text: "tail" });
  });

  it("trims UTF-16 tail without splitting surrogate pairs", () => {
    // "a😀b" has UTF-16 units: [a, high, low, b] (length 4).
    const trimmed = keepTail({ base: 0, text: "a😀b" }, 2);
    // cut = 2 lands on low surrogate (0xdc00..0xdfff), so cut advances to 3.
    expect(trimmed).toEqual({ base: 3, text: "b" });
    expect(keepTail({ base: 0, text: "a😀b" }, 3)).toEqual({ base: 1, text: "😀b" });
    expect(keepTail({ base: 2, text: "short" }, 10)).toEqual({ base: 2, text: "short" });
  });
});

describe("Goat2ThreadState reducers and projectGoat2Thread", () => {
  it("cleans checkpoint and completed excerpts while retaining the original message", () => {
    const state = { ...emptyThreadState("t-1"), checkpointCard: makeCard({ latestAnswerExcerpt: "**Ready**" }) };
    expect(projectGoat2Thread(state).thread.latestAnswerExcerpt).toBe("Ready");
    const text = "[보고서](" + "x".repeat(200) + ") `goat_thread_send`";
    const next = applyThreadEvents(state, "t-1", [makeLine(6, {
      type: "item.completed", runId: "run-1", engineLocator: null, v: 1, seq: 6, at: AT,
      item: { ...baseItem("reply"), type: "assistant_message", messageId: "m-1", text, streaming: false },
    })]);
    const projection = projectGoat2Thread(next);
    expect(projection.thread.latestAnswerExcerpt).toBe("보고서 goat_thread_send");
    expect(projection.turnItems).toContainEqual(expect.objectContaining({ type: "assistant_message", text }));
  });

  it("clears the prior goal when a provider switch is followed by its goal-clear event", () => {
    const goal = { objective: "Ship", status: "paused" as const };
    let state = emptyThreadState("t-goal-switch");
    state = { ...state, checkpointCard: makeCard({ goal, engineRef: { driver: "codex", id: "native" } }) };
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t-goal-switch", line: { v: 2, seq: 6, at: AT, type: "provider.switched", contextHandoffId: "handoff", providerInstanceId: "codex-2", modelSelection: { instanceId: "codex-2", model: "gpt-5" }, fromProviderInstanceId: "codex", fromModelSelection: { instanceId: "codex", model: "gpt-5" }, strategy: "full_thread_summary" } });
    expect(projectGoat2Thread(state).providerThreads[0]?.goal).toEqual(goal);
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t-goal-switch", line: { v: 3, seq: 7, at: AT, type: "goal.updated", goal: null } });
    expect(projectGoat2Thread(state).providerThreads[0]?.goal).toBeNull();
  });
  it("projects a goal from a card, updates and clears it from log lines", () => {
    const goal = { objective: "Ship", status: "paused" as const, tokensUsed: 12, tokenBudget: null, timeUsedSeconds: 2 };
    let state = emptyThreadState("t-goal");
    state = { ...state, checkpointCard: makeCard({ goal, engineRef: { driver: "codex", id: "native" } }) };
    expect(projectGoat2Thread(state).providerThreads[0]?.goal).toEqual(goal);
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t-goal", line: { type: "goal.updated", goal: { ...goal, status: "active" }, v: 3, seq: 6, at: AT } });
    expect(projectGoat2Thread(state).providerThreads[0]?.goal?.status).toBe("active");
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t-goal", line: { type: "goal.updated", goal: null, v: 3, seq: 7, at: AT } });
    expect(projectGoat2Thread(state).providerThreads[0]?.goal).toBeNull();
  });
  it("projects an empty state with safe stand-in defaults", () => {
    const proj = projectGoat2Thread(emptyThreadState("t-empty"));
    expect(proj.thread.id).toBe("t-empty");
    expect(proj.thread.title).toBe("Untitled");
    expect(proj.thread.projectId).toBe("goat2-folder:");
    expect(proj.runs).toEqual([]);
    expect(proj.turnItems).toEqual([]);
    expect(hasMissingPendingRequestCard(proj)).toBe(false);
  });

  it("merges out-of-order and duplicate seq lines, handles (runId, itemId) reuse and late run.finished", () => {
    let state = emptyThreadState("t-1");
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(3, { type: "item.completed", runId: "run-1", item: { ...baseItem("shared-id", 1, "run-1"), type: "assistant_message", messageId: "m-1", text: "Run 1 answer", streaming: false }, engineLocator: null, v: 1, seq: 3, at: AT }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(1, { type: "thread.created", kind: "human", title: "My Thread", projectId: null, botId: null, parent: null, engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" }, followUpMode: "steer", v: 1, seq: 1, at: AT }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(2, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null, v: 1, seq: 2, at: AT }),
    });
    // Duplicate seq 3 should not duplicate lines.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(3, { type: "item.completed", runId: "run-1", item: { ...baseItem("shared-id", 1, "run-1"), type: "assistant_message", messageId: "m-1", text: "Run 1 answer", streaming: false }, engineLocator: null, v: 1, seq: 3, at: AT }),
    });
    // Run 2 starts and reuses itemId "shared-id" for live streaming.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(4, { type: "run.started", runId: "run-2", inputIds: ["in-2"], generation: 1, engineRef: null, v: 1, seq: 4, at: AT2 }),
    });
    const appendRes = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: "t-1",
      itemId: "shared-id",
      offset: 0,
      text: "Run 2 streaming",
    });
    expect(appendRes.changed).toBe(true);
    expect(appendRes.needsResync).toBe(false);
    state = appendRes.state;

    // Late run.finished for run-1 must NOT clear run-2's live streaming text.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(5, { type: "run.finished", runId: "run-1", outcome: "completed", v: 1, seq: 5, at: AT2 }),
    });
    expect(state.streaming["shared-id"]).toBe("Run 2 streaming");

    const proj = projectGoat2Thread(state, { environmentId: "env-mode" });
    expect(getGoat2ProjectionFollowUpMode(proj)).toBe("steer");
    expect(getGoat2ProjectionFollowUpMode({ ...proj }, "env-mode", "t-1")).toBe("steer");
    expect(getGoat2ProjectionFollowUpMode({ ...proj }, "other-env", "t-1")).toBeUndefined();
    expect(proj.thread.title).toBe("My Thread");
    expect(proj.thread.projectId).toBe("goat2-folder:/repo");
    expect(proj.runs.map((r) => ({ id: r.id, ordinal: r.ordinal, status: r.status }))).toEqual([
      { id: "run-1", ordinal: 1, status: "completed" },
      { id: "run-2", ordinal: 2, status: "running" },
    ]);
    const assistantItems = proj.turnItems.filter((i) => i.type === "assistant_message");
    expect(assistantItems).toHaveLength(2);
    expect(assistantItems[0]).toMatchObject({ id: "shared-id", text: "Run 1 answer", streaming: false });
    expect(assistantItems[1]).toMatchObject({ id: "goat2-run:run-2:shared-id", text: "Run 2 streaming", streaming: true });
    expect(proj.messages.map((m) => ({ text: m.text, streaming: m.streaming }))).toEqual([
      { text: "Run 1 answer", streaming: false },
      { text: "Run 2 streaming", streaming: true },
    ]);
  });

  it("enforces the pending request card invariant for checkpoint and live open requests", () => {
    let state = emptyThreadState("t-1");
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(10, {
        type: "checkpoint",
        card: makeCard(),
        fold: {
          activeRunId: "run-1",
          activeRunStartedAt: AT,
          activeRunInputIds: ["in-1"],
          activeRunReachedEngine: true,
          queuedInputs: [],
          heldInputs: [],
          openRequests: [
            { requestId: "req-cp", runId: "run-1", itemId: null, kind: "approval", summary: "Run rm -rf?", openedAt: AT },
          ],
          runningChildIds: [],
          lastRunOutcome: null,
          counters: { runs: 1, items: 0, inputs: 1 },
        },
        v: 1,
        seq: 10,
        at: AT,
      }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(11, {
        type: "request.opened",
        requestId: "req-q",
        runId: "run-1",
        itemId: null,
        kind: "decision",
        summary: "Deploy?",
        context: "Choose target",
        options: [{ id: "prod", label: "Production", consequence: "Live deploy" }],
        v: 1,
        seq: 11,
        at: AT2,
      }),
    });

    const pendingProj = projectGoat2Thread(state);
    expect(state.hasOlder).toBe(true);
    expect(pendingProj.runtimeRequests).toHaveLength(2);
    expect(pendingProj.runs[0]?.status).toBe("waiting");
    expect(hasMissingPendingRequestCard(pendingProj)).toBe(false);
    expect(pendingProj.visibleTurnItems.some((r) => r.item.type === "approval_request" && r.item.requestId === "req-cp")).toBe(true);
    expect(pendingProj.visibleTurnItems.some((r) => r.item.type === "user_input_request" && r.item.requestId === "req-q")).toBe(true);

    // Resolving both clears pending status.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(12, { type: "request.resolved", requestId: "req-cp", outcome: "accept", v: 1, seq: 12, at: AT2 }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(13, { type: "request.resolved", requestId: "req-q", outcome: "decided", optionId: "prod", v: 1, seq: 13, at: AT2 }),
    });
    const resolvedProj = projectGoat2Thread(state);
    expect(resolvedProj.runtimeRequests.every((r) => r.status === "resolved")).toBe(true);
    expect(hasMissingPendingRequestCard(resolvedProj)).toBe(false);
  });

  it("overlays command_output tail onto running and unpersisted completed commands, ignores post-completion appends, and applies usage/page/reset", () => {
    let state = emptyThreadState("t-1");
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(1, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 1, at: AT }),
    });
    state = applyItemStarted(state, {
      type: "item_started",
      subId: "s",
      threadId: "t-1",
      item: { ...baseItem("cmd-1", 0, "run-1"), status: "running", type: "command_execution", input: "npm test" },
    });
    const bigChunk = "x".repeat(COMMAND_OUTPUT_TAIL_UTF16 + 50);
    const r1 = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: "t-1",
      itemId: "cmd-1",
      streamKind: "command_output",
      offset: 0,
      text: bigChunk,
    });
    state = r1.state;
    expect(state.toolOutput["cmd-1"]?.text.length).toBe(COMMAND_OUTPUT_TAIL_UTF16);
    expect(state.toolOutput["cmd-1"]?.base).toBe(50);

    // Complete command without persisted output or blob -> live output kept and overlaid.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(2, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem("cmd-1", 0, "run-1"), type: "command_execution", input: "npm test", outputOmitted: true, exitCode: 0 },
        engineLocator: null,
        v: 1,
        seq: 2,
        at: AT2,
      }),
    });
    expect(state.running["cmd-1"]).toBeUndefined();
    const afterComplete = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: "t-1",
      itemId: "cmd-1",
      streamKind: "command_output",
      offset: COMMAND_OUTPUT_TAIL_UTF16 + 50,
      text: "late",
    });
    expect(afterComplete.changed).toBe(false);

    state = applyThreadUsage(state, {
      type: "thread_usage",
      subId: "s",
      threadId: "t-1",
      usage: { usedTokens: 4200, maxTokens: 100000 },
      updatedAt: AT2,
    });
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-1",
      cursor: { epoch: "ep-1", seq: 2 },
    });
    state = applyThreadPage(state, {
      type: "page",
      reqId: "req-1",
      threadId: "t-1",
      lines: [makeLine(1, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 1, at: AT })],
      hasMore: false,
    });
    expect(state.caughtUp).toBe(true);
    expect(state.hasOlder).toBe(false);

    const proj = projectGoat2Thread(state);
    expect(proj.turnItems[0]).toMatchObject({ type: "command_execution", output: "x".repeat(COMMAND_OUTPUT_TAIL_UTF16) });
    expect(proj.providerThreads[0]?.contextUsage?.usedTokens).toBe(4200);

    const reset = applyThreadReset(state, { type: "thread_reset", subId: "s", threadId: "t-1", reason: "epoch_changed", epoch: "ep-2" });
    expect(reset.lines).toEqual([]);
    expect(reset.toolOutput).toEqual({});
    expect(reset.resetCount).toBe(1);
  });

  it.each(["t-1", "goat2-remote:mac:t-1"])("matches host question items to opened requests in %s", (threadId) => {
    const questions = [{ id: "color", header: "Color", question: "Which color?", multiSelect: true, options: [
      { label: "Red", description: "Choose red." },
      { label: "Green", description: "Choose green." },
      { label: "Blue", description: "Choose blue." },
    ] }];
    const item: TurnItem = { ...baseItem("item-1"), status: "waiting", completedAt: null,
      type: "user_input_request", requestId: "engine-request", questions };
    let state = emptyThreadState(threadId);
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId, item });
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId,
      line: makeLine(1, { type: "item.completed", runId: "run-1", item, engineLocator: null, v: 1, seq: 1, at: AT }) });
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId,
      line: makeLine(2, { type: "request.opened", requestId: "host-request", itemId: "item-1", runId: "run-1", kind: "question", summary: "Which color?", v: 1, seq: 2, at: AT }) });
    const projection = projectGoat2Thread(state);
    expect(derivePendingThreadRequests(projection).userInputs).toMatchObject([
      { requestId: "host-request", questions },
    ]);
    expect(projection.turnItems.filter((entry) => entry.type === "user_input_request")).toHaveLength(1);
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId,
      line: makeLine(3, { type: "request.resolved", requestId: "host-request", outcome: "answered", answers: { color: "Green" }, v: 1, seq: 3, at: AT }) });
    expect(derivePendingThreadRequests(projectGoat2Thread(state)).userInputs).toEqual([]);
  });

  it("marks synthesized GOAT 2 decision cards with the sentinel question id and disallows custom answers", async () => {
    const { GOAT2_DECISION_QUESTION_ID } = await import("./threadProjection.ts");
    let state = emptyThreadState("t-dec");
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-dec",
      line: makeLine(1, {
        v: 1,
        seq: 1,
        at: AT,
        type: "request.opened",
        requestId: "req-dec-1",
        runId: null,
        itemId: null,
        kind: "decision",
        summary: "Pick rollout",
        context: "Choose canary or full",
        options: [
          { id: "opt_canary", label: "Canary", consequence: "10% traffic" },
          { id: "opt_full", label: "Full", consequence: "100% traffic" },
        ],
        recommended: "opt_canary",
      }),
    });
    const proj = projectGoat2Thread(state);
    const card = proj.turnItems.find((item) => item.type === "user_input_request");
    expect(card).toBeDefined();
    expect(card).toMatchObject({
      type: "user_input_request",
      requestId: "req-dec-1",
      questions: [
        {
          id: GOAT2_DECISION_QUESTION_ID,
          allowCustomAnswer: false,
          options: [
            { label: "Canary", description: "10% traffic", value: "opt_canary" },
            { label: "Full", description: "100% traffic", value: "opt_full" },
          ],
        },
      ],
    });
  });

  it("caps in-memory lines at 600 in applyThreadEvent while preserving evicted thread metadata and advancing cursor", () => {
    expect(MAX_IN_MEMORY_THREAD_LINES).toBe(600);
    expect(DEFAULT_THREAD_PAGE_LIMIT).toBe(100);
    expect(GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD).toBe("goat2.loadEarlierThreadHistory");

    let state = emptyThreadState("t-cap");
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-cap",
      line: makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Initial Title",
        projectId: "proj-keep",
        botId: null,
        parent: { threadId: "t-parent", byItemId: "item-parent" },
        sideChatOf: "t-side",
        workspace: {
          mode: "worktree",
          root: "/repo/keep",
          branch: "feat/keep",
          worktreePath: "/wt/keep",
          baseRef: "main",
          managed: true,
          preparation: null,
        },
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "auto",
          cwd: "/repo/keep",
        },
        followUpMode: "steer",
        v: 1,
        seq: 1,
        at: AT,
      }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-cap",
      line: makeLine(2, {
        type: "thread.changed",
        title: "Retained Title",
        pinnedAt: AT2,
        pinOrderKey: "pin-1",
        snoozedUntil: AT2,
        settledOverride: "settled",
        v: 1,
        seq: 2,
        at: AT2,
      }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-cap",
      line: makeLine(3, {
        type: "provider.switched",
        contextHandoffId: "h-1",
        fromProviderInstanceId: "codex",
        fromModelSelection: { instanceId: "codex", model: "gpt-5" },
        strategy: "full_thread_summary",
        providerInstanceId: "claude",
        modelSelection: { instanceId: "claude", model: "claude-sonnet" },
        v: 1,
        seq: 3,
        at: AT2,
      }),
    });
    expect(state.cursor).toBeNull();
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-cap",
      cursor: { epoch: "ep-cap", seq: 3 },
    });

    for (let seq = 4; seq <= 608; seq++) {
      state = applyThreadEvent(state, {
        type: "thread_event",
        subId: "s",
        threadId: "t-cap",
        line: makeLine(seq, {
          type: "item.completed",
          runId: "run-1",
          item: { ...baseItem(`m-${seq}`, seq, "run-1"), type: "assistant_message", messageId: `m-${seq}`, text: `msg ${seq}`, streaming: false },
          engineLocator: null,
          v: 1,
          seq,
          at: AT2,
        }),
      });
    }

    expect(state.lines).toHaveLength(MAX_IN_MEMORY_THREAD_LINES);
    expect(state.oldestSeq).toBe(9);
    expect(state.hasOlder).toBe(true);
    // Reaching 600 live lines must NOT hide Load earlier while oldestSeq > 1 and below MAX_EXPANDED_THREAD_LINES.
    expect(hasEarlierThreadHistory(state)).toBe(true);
    expect(state.cursor).toEqual({ epoch: "ep-cap", seq: 608 });

    // Out-of-order older seq does not regress cursor.
    const withOlder = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-cap",
      line: makeLine(10, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem("m-10", 10, "run-1"), type: "assistant_message", messageId: "m-10", text: "msg 10", streaming: false },
        engineLocator: null,
        v: 1,
        seq: 10,
        at: AT2,
      }),
    });
    expect(withOlder.cursor).toEqual({ epoch: "ep-cap", seq: 608 });

    const proj = projectGoat2Thread(state);
    expect(proj.thread.title).toBe("Retained Title");
    expect(proj.thread.projectId).toBe("proj-keep");
    expect(proj.thread.providerInstanceId).toBe("claude");
    expect(proj.thread.modelSelection).toMatchObject({ instanceId: "claude", model: "claude-sonnet" });
    expect(proj.thread.runtimeMode).toBe("auto");
    expect(proj.thread.branch).toBe("feat/keep");
    expect(proj.thread.worktreePath).toBe("/wt/keep");
    expect(proj.thread.lineage.parentThreadId).toBe("t-parent");
    expect(proj.thread.sideChatOf).toBe("t-side");
    expect(proj.thread.pinOrderKey).toBe("pin-1");
    expect(proj.thread.settledOverride).toBe("settled");
    expect(proj.thread.pinnedAt).not.toBeNull();
    expect(proj.thread.snoozedUntil).not.toBeNull();
    expect(proj.thread.createdAt).toEqual(DateTime.makeUnsafe(AT));
  });

  it("does not reopen an exhausted page above seq 1 on catch-up", () => {
    const threadId = "t-truncated";
    const finished = (seq: number): LogLine => ({
      v: 1, seq, at: AT, type: "run.finished", runId: "r", outcome: "completed",
    });
    const state = applyThreadEvent(emptyThreadState(threadId), {
      type: "thread_event", subId: "s", threadId, line: finished(5),
    });
    const paged = applyThreadPage(state, {
      type: "page", reqId: "pg", threadId, lines: [finished(3)], hasMore: false,
    });
    expect(paged.hasOlder).toBe(false);
    const caught = applyThreadCaughtUp(paged, {
      type: "thread_caught_up", subId: "s", threadId, cursor: { epoch: "e", seq: 5 },
    });
    expect(earlierHistoryBeforeSeq(caught)).toBeNull();
    expect(hasEarlierThreadHistory(caught)).toBe(false);
  });

  it("caps applyThreadPage at 600 lines, sets hasOlder on eviction, and preserves evicted metadata", () => {
    let state = emptyThreadState("t-page-cap");
    for (let seq = 101; seq <= 650; seq++) {
      state = applyThreadEvent(state, {
        type: "thread_event",
        subId: "s",
        threadId: "t-page-cap",
        line: makeLine(seq, {
          type: "item.completed",
          runId: "run-1",
          item: { ...baseItem(`m-${seq}`, seq, "run-1"), type: "assistant_message", messageId: `m-${seq}`, text: `msg ${seq}`, streaming: false },
          engineLocator: null,
          v: 1,
          seq,
          at: AT2,
        }),
      });
    }
    expect(state.lines).toHaveLength(550);
    expect(state.oldestSeq).toBe(101);
    expect(hasEarlierThreadHistory(state)).toBe(true);

    const pageLines: Array<LogLine> = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Evicted Page Title",
        projectId: "proj-evicted",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/repo/evicted",
        },
        followUpMode: "steer",
        v: 1,
        seq: 1,
        at: AT,
      }),
    ];
    for (let seq = 2; seq <= 100; seq++) {
      pageLines.push(
        makeLine(seq, {
          type: "item.completed",
          runId: "run-0",
          item: { ...baseItem(`m-${seq}`, seq, "run-0"), type: "assistant_message", messageId: `m-${seq}`, text: `old ${seq}`, streaming: false },
          engineLocator: null,
          v: 1,
          seq,
          at: AT,
        }),
      );
    }

    state = applyThreadPage(state, {
      type: "page",
      reqId: "req-cap",
      threadId: "t-page-cap",
      lines: pageLines,
      hasMore: false,
    });
    expect(state.lines).toHaveLength(MAX_IN_MEMORY_THREAD_LINES);
    expect(state.oldestSeq).toBe(51);
    expect(state.hasOlder).toBe(true);
    expect(hasEarlierThreadHistory(state)).toBe(true);
    const proj = projectGoat2Thread(state);
    expect(proj.thread.title).toBe("Evicted Page Title");
    expect(proj.thread.projectId).toBe("proj-evicted");

    // Explicit expand lifts the cap to MAX_EXPANDED_THREAD_LINES and preserves expanded on subsequent events.
    const expanded = applyThreadPage(
      state,
      {
        type: "page",
        reqId: "req-expand",
        threadId: "t-page-cap",
        lines: pageLines.slice(0, 50),
        hasMore: false,
      },
      { expand: true },
    );
    expect(MAX_EXPANDED_THREAD_LINES).toBe(6_000);
    expect(expanded.expanded).toBe(true);
    expect(expanded.lines).toHaveLength(650);
    expect(expanded.oldestSeq).toBe(1);
    expect(hasEarlierThreadHistory(expanded)).toBe(false);

    const afterLiveEvent = applyThreadEvent(expanded, {
      type: "thread_event",
      subId: "s",
      threadId: "t-page-cap",
      line: makeLine(651, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem("m-651", 651, "run-1"), type: "assistant_message", messageId: "m-651", text: "msg 651", streaming: false },
        engineLocator: null,
        v: 1,
        seq: 651,
        at: AT2,
      }),
    });
    expect(afterLiveEvent.expanded).toBe(true);
    expect(afterLiveEvent.lines).toHaveLength(651);
  });

  it("applyThreadEvents produces exact parity with sequential applyThreadEvent in one O(N) pass", () => {
    const batch: Array<LogLine> = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Batch Thread",
        projectId: "proj-batch",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "auto",
          cwd: "/repo/batch",
        },
        followUpMode: "steer",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: null,
        inputIds: [],
        v: 1,
        seq: 2,
        at: AT,
      }),
      ...Array.from({ length: 610 }, (_, idx) => {
        const seq = idx + 3;
        return makeLine(seq, {
          type: "item.completed",
          runId: "run-1",
          item: { ...baseItem(`b-${seq}`, seq, "run-1"), type: "assistant_message", messageId: `b-${seq}`, text: `batch ${seq}`, streaming: false },
          engineLocator: null,
          v: 1,
          seq,
          at: AT2,
        });
      }),
      makeLine(613, {
        type: "run.finished",
        runId: "run-1",
        outcome: "completed",
        v: 1,
        seq: 613,
        at: AT2,
      }),
    ];

    let sequential = emptyThreadState("t-batch");
    for (const l of batch) {
      sequential = applyThreadEvent(sequential, { type: "thread_event", subId: "s", threadId: "t-batch", line: l });
    }
    const batched = applyThreadEvents(emptyThreadState("t-batch"), "t-batch", batch);
    expect(batched).toEqual(sequential);
    expect(batched.lines).toHaveLength(MAX_IN_MEMORY_THREAD_LINES);
    expect(projectGoat2Thread(batched)).toEqual(projectGoat2Thread(sequential));
  });

  it("evaluates hasVisibleTimelineContent accurately across empty, checkpoint, live, and line states", () => {
    const empty = emptyThreadState("t-vis");
    expect(hasVisibleTimelineContent(empty)).toBe(false);

    const createdOnly = applyThreadEvent(empty, {
      type: "thread_event",
      subId: "s",
      threadId: "t-vis",
      line: makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Empty",
        projectId: null,
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        followUpMode: "steer",
        v: 1,
        seq: 1,
        at: AT,
      }),
    });
    expect(hasVisibleTimelineContent(createdOnly)).toBe(false);

    const emptyCheckpoint = applyThreadEvent(empty, {
      type: "thread_event",
      subId: "s",
      threadId: "t-vis",
      line: makeLine(250, {
        type: "checkpoint",
        card: makeCard({ appliedSeq: 250 }),
        fold: {
          activeRunId: null,
          activeRunInputIds: [],
          activeRunReachedEngine: false,
          queuedInputs: [],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: "completed",
          counters: { runs: 1, items: 10, inputs: 1 },
        },
        v: 1,
        seq: 250,
        at: AT2,
      }),
    });
    expect(hasVisibleTimelineContent(emptyCheckpoint)).toBe(false);

    const withStreaming = applyTextAppend(emptyCheckpoint, {
      type: "text_append",
      subId: "s",
      threadId: "t-vis",
      itemId: "ans-live",
      offset: 0,
      text: "hi",
    }).state;
    expect(hasVisibleTimelineContent(withStreaming)).toBe(true);

    const withInput = applyThreadEvent(emptyCheckpoint, {
      type: "thread_event",
      subId: "s",
      threadId: "t-vis",
      line: makeLine(251, {
        type: "input.accepted",
        inputId: "in-1",
        from: { kind: "user" },
        mode: "followup",
        text: "hello",
        clientRequestId: "c-1",
        v: 1,
        seq: 251,
        at: AT2,
      }),
    });
    expect(hasVisibleTimelineContent(withInput)).toBe(true);
  });

  it("preserves thread metadata, active run status, and pre-window pending requests from thread_caught_up card/fold on mid-turn compact replay", () => {
    const midTurnLines: Array<LogLine> = [];
    for (let seq = 150; seq <= 200; seq++) {
      midTurnLines.push(
        makeLine(seq, {
          type: "item.completed",
          runId: "run-live",
          item: {
            ...baseItem(`it-${seq}`, seq, "run-live"),
            type: "assistant_message",
            messageId: `m-${seq}`,
            text: `tail step ${seq}`,
            streaming: false,
          },
          engineLocator: null,
          v: 1,
          seq,
          at: AT2,
        }),
      );
    }

    let state = applyThreadEvents(emptyThreadState("t-1"), "t-1", midTurnLines);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-1",
      cursor: { epoch: "ep-1", seq: 200 },
      card: makeCard({
        title: "Long Running Deploy",
        appliedSeq: 200,
        workspace: {
          mode: "worktree",
          root: "/workspace/app",
          branch: "feat/compact-tail",
          worktreePath: "/wt/compact-tail",
          baseRef: "main",
          managed: true,
          preparation: null,
        },
      }),
      fold: {
        activeRunId: "run-live",
        activeRunStartedAt: AT,
        activeRunInputIds: ["in-1"],
        activeRunReachedEngine: true,
        queuedInputs: [],
        heldInputs: [],
        openRequests: [
          {
            requestId: "req-early",
            runId: "run-live",
            itemId: "item-req-early",
            kind: "approval",
            summary: "Approve production deploy",
            context: "Needs confirmation",
            openedAt: AT,
          },
        ],
        runningChildIds: [],
        lastRunOutcome: null,
        counters: { runs: 1, items: 200, inputs: 1 },
      },
    });

    const runningProj = projectGoat2Thread(state);
    expect(runningProj.thread.title).toBe("Long Running Deploy");
    expect(runningProj.thread.modelSelection).toMatchObject({ instanceId: "codex", model: "gpt-5" });
    expect(runningProj.thread.branch).toBe("feat/compact-tail");
    expect(runningProj.thread.worktreePath).toBe("/wt/compact-tail");
    expect(runningProj.runs).toEqual([
      expect.objectContaining({ id: "run-live", status: "waiting", userMessageId: "in-1" }),
    ]);
    expect(runningProj.runtimeRequests).toEqual([
      expect.objectContaining({ id: "req-early", status: "pending" }),
    ]);
    expect(
      runningProj.turnItems.some(
        (item) => item.type === "approval_request" && item.requestId === "req-early" && item.status === "waiting",
      ),
    ).toBe(true);
    expect(hasMissingPendingRequestCard(runningProj)).toBe(false);

    // Live request.resolved transitions the pre-window request to resolved and run back to running.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(201, {
        type: "request.resolved",
        requestId: "req-early",
        outcome: "accept",
        v: 1,
        seq: 201,
        at: AT2,
      }),
    });
    const afterResolve = projectGoat2Thread(state);
    expect(afterResolve.runtimeRequests).toEqual([
      expect.objectContaining({ id: "req-early", status: "resolved", decision: "accept" }),
    ]);
    expect(afterResolve.runs).toEqual([
      expect.objectContaining({ id: "run-live", status: "running" }),
    ]);

    // Live run.finished transitions the seeded active run to completed.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: makeLine(202, {
        type: "run.finished",
        runId: "run-live",
        outcome: "completed",
        v: 1,
        seq: 202,
        at: AT2,
      }),
    });
    const afterFinish = projectGoat2Thread(state);
    expect(afterFinish.runs).toEqual([
      expect.objectContaining({ id: "run-live", status: "completed" }),
    ]);

    // Evicting request.resolved and run.finished past the 600-line cap must never resurrect
    // the seeded request as pending or the finished run as running.
    const overflowLines: Array<LogLine> = [];
    for (let seq = 203; seq <= 810; seq++) {
      overflowLines.push(
        makeLine(seq, {
          type: "item.completed",
          runId: "run-live",
          item: {
            ...baseItem(`ov-${seq}`, seq, "run-live"),
            type: "assistant_message",
            messageId: `ovm-${seq}`,
            text: `overflow ${seq}`,
            streaming: false,
          },
          engineLocator: null,
          v: 1,
          seq,
          at: AT2,
        }),
      );
    }
    state = applyThreadEvents(state, "t-1", overflowLines);
    const afterEviction = projectGoat2Thread(state);
    expect(afterEviction.thread.title).toBe("Long Running Deploy");
    expect(afterEviction.runtimeRequests).toEqual([]);
    expect(afterEviction.runs).toEqual([]);
  });

  it("records accepted non-cancelled input clientRequestIds on the projection and omits cancelled inputs", async () => {
    const { goat2ThreadConfirmations, hasGoat2ConfirmedClientRequestId } =
      await import("@goat2/client/thread-confirmation");
    goat2ThreadConfirmations.clearForTests();

    let state = emptyThreadState("t-confirm");
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-confirm",
      line: makeLine(1, {
        type: "input.accepted",
        inputId: "in-ok",
        from: { kind: "user" },
        mode: "followup",
        text: "continue",
        clientRequestId: "cmd-accepted-1",
        v: 1,
        seq: 1,
        at: AT2,
      }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-confirm",
      line: makeLine(2, {
        type: "input.accepted",
        inputId: "in-cancel",
        from: { kind: "user" },
        mode: "followup",
        text: "cancel me",
        clientRequestId: "cmd-cancelled-2",
        v: 1,
        seq: 2,
        at: AT2,
      }),
    });
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-confirm",
      line: makeLine(3, {
        type: "input.changed",
        inputId: "in-cancel",
        cancelled: true,
        v: 1,
        seq: 3,
        at: AT2,
      }),
    });

    const projection = projectGoat2Thread(state, { environmentId: "env-confirm" });
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-confirm",
        threadId: "t-confirm",
        projection,
        clientRequestId: "cmd-accepted-1",
      }),
    ).toBe(true);
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-confirm",
        threadId: "t-confirm",
        projection,
        clientRequestId: "cmd-cancelled-2",
      }),
    ).toBe(false);
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-confirm",
        threadId: "t-confirm",
        projection,
        clientRequestId: "cmd-never-sent",
      }),
    ).toBe(false);
  });

  it("projects queued inputs as pending queued_turn runs, tracks edits/reorders/cancels/startsRun, and promotes to sent on run.started", () => {
    let state = applyThreadEvents(emptyThreadState("t-queue"), "t-queue", [
      makeLine(1, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: null,
        inputIds: [],
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "input.accepted",
        inputId: "in-q1",
        from: { kind: "user" },
        mode: "followup",
        text: "first queued",
        clientRequestId: "cr-1",
        v: 1,
        seq: 2,
        at: AT,
      }),
      makeLine(3, {
        type: "input.accepted",
        inputId: "in-q2",
        from: { kind: "user" },
        mode: "followup",
        text: "second queued",
        clientRequestId: "cr-2",
        v: 1,
        seq: 3,
        at: AT2,
      }),
    ]);

    const initial = projectGoat2Thread(state);
    expect(initial.runs.map((r) => ({ id: r.id, status: r.status, queuePosition: r.queuePosition }))).toEqual([
      { id: "run-1", status: "running", queuePosition: undefined },
      { id: "in-q1", status: "queued", queuePosition: 1 },
      { id: "in-q2", status: "queued", queuePosition: 2 },
    ]);
    expect(
      initial.turnItems
        .filter((item) => item.type === "user_message")
        .map((item) => ({
          id: item.id,
          runId: item.runId,
          status: item.status,
          inputIntent: item.inputIntent,
          text: item.text,
        })),
    ).toEqual([
      { id: "in-q1", runId: "in-q1", status: "pending", inputIntent: "queued_turn", text: "first queued" },
      { id: "in-q2", runId: "in-q2", status: "pending", inputIntent: "queued_turn", text: "second queued" },
    ]);

    // Edit text and reorder in-q2 ahead of in-q1.
    state = applyThreadEvents(state, "t-queue", [
      makeLine(4, {
        type: "input.changed",
        inputId: "in-q1",
        text: "first queued (edited)",
        v: 1,
        seq: 4,
        at: AT2,
      }),
      makeLine(5, {
        type: "input.changed",
        inputId: "in-q2",
        position: 0,
        v: 1,
        seq: 5,
        at: AT2,
      }),
    ]);
    const reordered = projectGoat2Thread(state);
    expect(
      reordered.runs
        .filter((r) => r.status === "queued")
        .map((r) => ({ id: r.id, queuePosition: r.queuePosition })),
    ).toEqual([
      { id: "in-q2", queuePosition: 1 },
      { id: "in-q1", queuePosition: 2 },
    ]);
    expect(reordered.messages.find((m) => m.id === "in-q1")?.text).toBe("first queued (edited)");

    // Active run finishes and run-2 starts carrying in-q2.
    state = applyThreadEvents(state, "t-queue", [
      makeLine(6, {
        type: "run.finished",
        runId: "run-1",
        outcome: "completed",
        v: 1,
        seq: 6,
        at: AT2,
      }),
      makeLine(7, {
        type: "run.started",
        runId: "run-2",
        generation: 1,
        engineRef: null,
        inputIds: ["in-q2"],
        v: 1,
        seq: 7,
        at: AT2,
      }),
    ]);
    const started = projectGoat2Thread(state);
    expect(
      started.runs.map((r) => ({ id: r.id, status: r.status, queuePosition: r.queuePosition })),
    ).toEqual([
      { id: "run-1", status: "completed", queuePosition: undefined },
      { id: "run-2", status: "running", queuePosition: undefined },
      { id: "in-q1", status: "queued", queuePosition: 1 },
    ]);
    expect(
      started.turnItems
        .filter((item) => item.type === "user_message")
        .map((item) => ({
          id: item.id,
          runId: item.runId,
          status: item.status,
          inputIntent: item.inputIntent,
        })),
    ).toEqual([
      { id: "in-q1", runId: "in-q1", status: "pending", inputIntent: "queued_turn" },
      { id: "in-q2", runId: "run-2", status: "completed", inputIntent: "turn_start" },
    ]);

    // Cancel remaining queued input.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-queue",
      line: makeLine(8, {
        type: "input.changed",
        inputId: "in-q1",
        cancelled: true,
        v: 1,
        seq: 8,
        at: AT2,
      }),
    });
    const cancelled = projectGoat2Thread(state);
    expect(cancelled.runs.filter((r) => r.status === "queued")).toEqual([]);
    expect(cancelled.messages.some((m) => m.id === "in-q1")).toBe(false);
  });

  it("handles startsRun admission and withdrawal, checkpoint Fold.queuedInputs, and steer delivery/decline", () => {
    let state = applyThreadEvents(emptyThreadState("t-start"), "t-start", [
      makeLine(1, {
        type: "input.accepted",
        inputId: "in-start",
        from: { kind: "user" },
        mode: "followup",
        text: "starting now",
        clientRequestId: "cr-start",
        startsRun: true,
        v: 1,
        seq: 1,
        at: AT,
      }),
    ]);

    const admitted = projectGoat2Thread(state);
    expect(admitted.runs.filter((r) => r.status === "queued")).toEqual([]);
    expect(admitted.turnItems.find((i) => i.type === "user_message")).toMatchObject({
      id: "in-start",
      status: "completed",
      inputIntent: "turn_start",
    });

    // Host withdraws start admission -> falls back to pending queued_turn.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-start",
      line: makeLine(2, {
        type: "input.changed",
        inputId: "in-start",
        startsRun: false,
        v: 1,
        seq: 2,
        at: AT2,
      }),
    });
    const withdrawn = projectGoat2Thread(state);
    expect(withdrawn.runs).toEqual([
      expect.objectContaining({ id: "in-start", status: "queued", queuePosition: 1 }),
    ]);
    expect(withdrawn.turnItems.find((i) => i.type === "user_message")).toMatchObject({
      id: "in-start",
      status: "pending",
      inputIntent: "queued_turn",
    });

    // Checkpoint line with queuedInputs seeds the queue; steer delivery moves to completed steer,
    // and steer decline requeues it.
    let cpState = applyThreadEvents(emptyThreadState("t-cp"), "t-cp", [
      makeLine(10, {
        type: "checkpoint",
        card: makeCard({ appliedSeq: 10 }),
        fold: {
          activeRunId: "run-live",
          activeRunStartedAt: AT,
          activeRunInputIds: ["in-active"],
          activeRunReachedEngine: true,
          queuedInputs: [
            { inputId: "in-active", text: "active prompt", mode: "followup", source: { kind: "user" } },
            { inputId: "in-cp-q1", text: "checkpoint queued", mode: "followup", source: { kind: "user" } },
          ],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: null,
          counters: { runs: 1, items: 2, inputs: 2 },
        },
        v: 1,
        seq: 10,
        at: AT,
      }),
    ]);
    const fromCp = projectGoat2Thread(cpState);
    // in-active is in activeRunInputIds (not pending queue), in-cp-q1 is pending queued.
    expect(fromCp.runs.map((r) => ({ id: r.id, status: r.status, queuePosition: r.queuePosition }))).toEqual([
      { id: "run-live", status: "running", queuePosition: undefined },
      { id: "in-cp-q1", status: "queued", queuePosition: 1 },
    ]);
    expect(fromCp.turnItems.find((i) => i.id === "in-cp-q1")).toMatchObject({
      type: "user_message",
      status: "pending",
      inputIntent: "queued_turn",
    });

    cpState = applyThreadEvent(cpState, {
      type: "thread_event",
      subId: "s",
      threadId: "t-cp",
      line: makeLine(11, {
        type: "input.delivered",
        inputId: "in-cp-q1",
        runId: "run-live",
        as: "steer",
        outcome: "accepted",
        v: 1,
        seq: 11,
        at: AT2,
      }),
    });
    const steered = projectGoat2Thread(cpState);
    expect(steered.runs.filter((r) => r.status === "queued")).toEqual([]);
    expect(steered.turnItems.find((i) => i.id === "in-cp-q1")).toMatchObject({
      type: "user_message",
      runId: "run-live",
      status: "completed",
      inputIntent: "steer",
    });

    cpState = applyThreadEvent(cpState, {
      type: "thread_event",
      subId: "s",
      threadId: "t-cp",
      line: makeLine(12, {
        type: "input.delivered",
        inputId: "in-cp-q1",
        runId: "run-live",
        as: "steer",
        outcome: "declined",
        v: 1,
        seq: 12,
        at: AT2,
      }),
    });
    const requeued = projectGoat2Thread(cpState);
    expect(requeued.runs.filter((r) => r.status === "queued")).toEqual([
      expect.objectContaining({ id: "in-cp-q1", status: "queued", queuePosition: 1 }),
    ]);
    expect(requeued.turnItems.find((i) => i.id === "in-cp-q1")).toMatchObject({
      type: "user_message",
      status: "pending",
      inputIntent: "queued_turn",
    });
  });

  it("draws an admitted start as the next run's start, never a queue row, also behind a running turn (interrupt during a run)", () => {
    // actor.rs admits_start: while run-a runs, the first interrupt is admitted (startsRun) and heads the next run.
    // Web and phone draw every input in the fold's startingInputIds as that start (owner decision 2026-12-07, devlog
    // 2026-12-08-goat2-client-s4-queue-unify: one queue on both clients, from fold.rs); the phone used to keep one
    // admitted behind a run as a queued_turn until its run.started. The host's pending queue (the reorder payload)
    // still holds it.
    const accepted = makeLine(4, {
      type: "input.accepted",
      inputId: "in-int",
      from: { kind: "user" },
      mode: "interrupt",
      text: "stop and do this instead",
      clientRequestId: "cr-int",
      startsRun: true,
      v: 1,
      seq: 4,
      at: AT2,
    });
    let state = applyThreadEvents(emptyThreadState("t-int"), "t-int", [
      makeLine(1, { type: "input.accepted", inputId: "in-a", from: { kind: "user" }, mode: "followup", text: "long task", clientRequestId: "cr-a", startsRun: true, v: 1, seq: 1, at: AT }),
      makeLine(2, { type: "run.started", runId: "run-a", generation: 1, engineRef: null, inputIds: ["in-a"], v: 1, seq: 2, at: AT }),
      makeLine(3, { type: "run.accepted", runId: "run-a", engineTurnRef: { driver: "codex", id: "turn-a" }, v: 1, seq: 3, at: AT }),
      accepted,
    ]);
    const waiting = projectGoat2Thread(state);
    expect(waiting.turnItems.find((i) => i.id === "in-int")).toMatchObject({ status: "completed", inputIntent: "turn_start" });
    expect(waiting.runs.filter((r) => r.status === "queued")).toEqual([]);
    expect(deriveGoat2PendingQueueIds(state)).toEqual(["in-int"]);

    // run-a has ended but the host has not started in-int's run yet (permit, process start): still the next start.
    state = applyThreadEvents(state, "t-int", [
      makeLine(5, { type: "run.finished", runId: "run-a", outcome: "interrupted", v: 1, seq: 5, at: AT2 }),
    ]);
    const between = projectGoat2Thread(state);
    expect(between.turnItems.find((i) => i.id === "in-int")).toMatchObject({ status: "completed", inputIntent: "turn_start" });
    expect(between.runs.filter((r) => r.status === "queued")).toEqual([]);
    expect(deriveGoat2PendingQueueIds(state)).toEqual(["in-int"]);

    state = applyThreadEvents(state, "t-int", [
      makeLine(6, { type: "run.started", runId: "run-int", generation: 1, engineRef: null, inputIds: ["in-int"], v: 1, seq: 6, at: AT2 }),
    ]);
    const started = projectGoat2Thread(state);
    expect(started.turnItems.find((i) => i.type === "user_message" && i.messageId === "in-int")).toMatchObject({
      status: "completed",
      inputIntent: "turn_start",
      runId: "run-int",
    });
    expect(started.runs.filter((r) => r.status === "queued")).toEqual([]);

    // The same start restored from a checkpoint (reconnect / paged tail) is drawn the same way.
    const cp = applyThreadEvents(emptyThreadState("t-int-cp"), "t-int-cp", [
      makeLine(10, {
        type: "checkpoint",
        card: makeCard({ appliedSeq: 10 }),
        fold: {
          activeRunId: "run-a",
          activeRunStartedAt: AT,
          activeRunInputIds: ["in-a"],
          activeRunReachedEngine: true,
          queuedInputs: [
            { inputId: "in-a", text: "long task", mode: "followup", source: { kind: "user" } },
            { inputId: "in-int", text: "stop and do this instead", mode: "interrupt", source: { kind: "user" } },
          ],
          startingInputIds: ["in-int"],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: null,
          counters: { runs: 1, items: 0, inputs: 2 },
        },
        v: 1,
        seq: 10,
        at: AT,
      }),
    ]);
    expect(projectGoat2Thread(cp).turnItems.find((i) => i.id === "in-int")).toMatchObject({ status: "completed", inputIntent: "turn_start" });
    expect(deriveGoat2PendingQueueIds(cp)).toEqual(["in-int"]);

    // The checkpoint written when run-a ends (no active run, in-int still starting) too.
    const cpAfter = applyThreadEvents(emptyThreadState("t-int-cp2"), "t-int-cp2", [
      makeLine(20, {
        type: "checkpoint",
        card: makeCard({ appliedSeq: 20 }),
        fold: {
          activeRunId: null,
          activeRunInputIds: [],
          activeRunReachedEngine: false,
          queuedInputs: [
            { inputId: "in-int", text: "stop and do this instead", mode: "interrupt", source: { kind: "user" } },
          ],
          startingInputIds: ["in-int"],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: "interrupted",
          counters: { runs: 1, items: 0, inputs: 2 },
        },
        v: 1,
        seq: 20,
        at: AT2,
      }),
    ]);
    expect(projectGoat2Thread(cpAfter).turnItems.find((i) => i.id === "in-int")).toMatchObject({ status: "completed", inputIntent: "turn_start" });
    expect(deriveGoat2PendingQueueIds(cpAfter)).toEqual(["in-int"]);
  });

  it("never marks an admitted start as a Stop-held queue, live or replayed from a checkpoint (backlog P1 composer banners)", () => {
    // log.rs input.accepted.startsRun: the host admits a start only with no Stop hold. Between the interrupted run's
    // run.finished and the new run.started the start is the next run's start, never a queue row, so it can never be
    // a held queue: the phone must not offer Resume (use-thread-composer-state.ts queueHeld) for a thread that is
    // about to start.
    const queuedRun = (projection: ReturnType<typeof projectGoat2Thread>, id: string) =>
      projection.runs.find((r) => r.id === id && r.status === "queued");
    let state = applyThreadEvents(emptyThreadState("t-hold"), "t-hold", [
      makeLine(1, { type: "input.accepted", inputId: "in-a", from: { kind: "user" }, mode: "followup", text: "long task", clientRequestId: "cr-a", startsRun: true, v: 1, seq: 1, at: AT }),
      makeLine(2, { type: "run.started", runId: "run-a", generation: 1, engineRef: null, inputIds: ["in-a"], v: 1, seq: 2, at: AT }),
      makeLine(3, { type: "input.accepted", inputId: "in-int", from: { kind: "user" }, mode: "interrupt", text: "stop and do this instead", clientRequestId: "cr-int", startsRun: true, v: 1, seq: 3, at: AT2 }),
      makeLine(4, { type: "run.finished", runId: "run-a", outcome: "interrupted", v: 1, seq: 4, at: AT2 }),
    ]);
    const liveProjection = projectGoat2Thread(state);
    expect(queuedRun(liveProjection, "in-int")).toBeUndefined();

    const replayed = applyThreadEvents(emptyThreadState("t-hold-cp"), "t-hold-cp", [
      makeLine(10, {
        type: "checkpoint",
        card: makeCard({ appliedSeq: 10 }),
        fold: {
          activeRunId: null,
          activeRunInputIds: [],
          activeRunReachedEngine: false,
          queuedInputs: [
            { inputId: "in-int", text: "stop and do this instead", mode: "interrupt", source: { kind: "user" } },
            { inputId: "in-later", text: "after that", mode: "followup", source: { kind: "user" } },
          ],
          startingInputIds: ["in-int"],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: "interrupted",
          counters: { runs: 1, items: 0, inputs: 3 },
        },
        v: 1,
        seq: 10,
        at: AT2,
      }),
    ]);
    const fromCheckpoint = projectGoat2Thread(replayed);
    expect(queuedRun(fromCheckpoint, "in-int")).toBeUndefined();
    // An ordinary queued input with no run and no admitted start keeps the held marker it has today.
    expect(queuedRun(fromCheckpoint, "in-later")?.queueHeld).toBe(true);

    // Once the host withdraws the admission (input.changed startsRun false) it is an ordinary queued input again.
    state = applyThreadEvents(state, "t-hold", [
      makeLine(5, { type: "input.changed", inputId: "in-int", startsRun: false, v: 1, seq: 5, at: AT2 }),
    ]);
    expect(queuedRun(projectGoat2Thread(state), "in-int")?.queueHeld).toBe(true);
  });


  it("deriveGoat2PendingQueueIds tracks reorder positions, checkpoints, activeRunInputIds, and startingInputIds", () => {
    let state = applyThreadEvents(emptyThreadState("t-qids"), "t-qids", [
      makeLine(1, {
        type: "checkpoint",
        card: makeCard({ appliedSeq: 1 }),
        fold: {
          activeRunId: "run-1",
          activeRunStartedAt: AT,
          activeRunInputIds: ["in-active"],
          activeRunReachedEngine: false,
          queuedInputs: [
            { inputId: "in-active", text: "active", mode: "followup", source: { kind: "user" } },
            { inputId: "in-q1", text: "one", mode: "followup", source: { kind: "user" } },
            { inputId: "in-q2", text: "two", mode: "followup", source: { kind: "user" } },
          ],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: null,
          counters: { runs: 1, items: 0, inputs: 3 },
        },
        v: 1,
        seq: 1,
        at: AT,
      }),
    ]);
    expect(deriveGoat2PendingQueueIds(state)).toEqual(["in-q1", "in-q2"]);

    // Host reorder_queued uses whole-queue positions (index 0 is in-active, so index 1 is first pending).
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-qids",
      line: makeLine(2, {
        type: "input.changed",
        inputId: "in-q2",
        position: 1,
        v: 1,
        seq: 2,
        at: AT2,
      }),
    });
    expect(deriveGoat2PendingQueueIds(state)).toEqual(["in-q2", "in-q1"]);
  });

  it("applies thread_caught_up fold at cursor.seq without resurrecting tail-cancelled or tail-delivered inputs", () => {
    const tailLines: Array<LogLine> = [
      makeLine(190, {
        type: "input.accepted",
        inputId: "in-cancelled",
        from: { kind: "user" },
        mode: "followup",
        text: "cancel me",
        clientRequestId: "cr-c",
        v: 1,
        seq: 190,
        at: AT,
      }),
      makeLine(191, {
        type: "input.changed",
        inputId: "in-cancelled",
        cancelled: true,
        v: 1,
        seq: 191,
        at: AT,
      }),
      makeLine(192, {
        type: "input.accepted",
        inputId: "in-delivered",
        from: { kind: "user" },
        mode: "steer",
        text: "delivered steer",
        clientRequestId: "cr-d",
        v: 1,
        seq: 192,
        at: AT,
      }),
      makeLine(193, {
        type: "input.delivered",
        inputId: "in-delivered",
        runId: "run-live",
        as: "steer",
        outcome: "accepted",
        v: 1,
        seq: 193,
        at: AT,
      }),
      makeLine(194, {
        type: "input.accepted",
        inputId: "in-still-queued",
        from: { kind: "user" },
        mode: "followup",
        text: "still queued",
        clientRequestId: "cr-q",
        v: 1,
        seq: 194,
        at: AT,
      }),
    ];

    let state = applyThreadEvents(emptyThreadState("t-compact"), "t-compact", tailLines);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-compact",
      cursor: { epoch: "ep-1", seq: 200 },
      fold: {
        activeRunId: "run-live",
        activeRunStartedAt: AT,
        activeRunInputIds: ["in-active"],
        activeRunReachedEngine: true,
        queuedInputs: [
          { inputId: "in-pre-window", text: "from before window", mode: "followup", source: { kind: "user" } },
          { inputId: "in-still-queued", text: "still queued", mode: "followup", source: { kind: "user" } },
        ],
        steeredInputs: [
          { inputId: "in-delivered", text: "delivered steer", mode: "steer", source: { kind: "user" } },
        ],
        heldInputs: [],
        openRequests: [],
        runningChildIds: [],
        lastRunOutcome: null,
        counters: { runs: 1, items: 5, inputs: 4 },
      },
    });

    const atCaughtUp = projectGoat2Thread(state);
    expect(
      atCaughtUp.runs
        .filter((r) => r.status === "queued")
        .map((r) => ({ id: r.id, queuePosition: r.queuePosition })),
    ).toEqual([
      { id: "in-pre-window", queuePosition: 1 },
      { id: "in-still-queued", queuePosition: 2 },
    ]);
    expect(atCaughtUp.messages.some((m) => m.id === "in-cancelled")).toBe(false);
    expect(atCaughtUp.turnItems.find((i) => i.id === "in-delivered")).toMatchObject({
      type: "user_message",
      runId: "run-live",
      status: "completed",
      inputIntent: "steer",
    });

    // Live event after caught-up cursor mutates the authoritative seq=200 fold cleanly.
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t-compact",
      line: makeLine(201, {
        type: "input.changed",
        inputId: "in-pre-window",
        cancelled: true,
        v: 1,
        seq: 201,
        at: AT2,
      }),
    });
    const afterLive = projectGoat2Thread(state);
    expect(afterLive.runs.filter((r) => r.status === "queued").map((r) => r.id)).toEqual([
      "in-still-queued",
    ]);
  });

  it("folds declined/unknown deliveries and resend resolutions across the 600-line eviction boundary", () => {
    let state = applyThreadCaughtUp(emptyThreadState("t-evict-q"), {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-evict-q",
      cursor: { epoch: "ep-1", seq: 1 },
      fold: {
        activeRunId: "run-1",
        activeRunStartedAt: AT,
        activeRunInputIds: [],
        activeRunReachedEngine: true,
        queuedInputs: [],
        heldInputs: [],
        openRequests: [],
        runningChildIds: [],
        lastRunOutcome: null,
        counters: { runs: 1, items: 0, inputs: 0 },
      },
    });

    const events: Array<LogLine> = [
      // 1) Steer accepted then declined -> requeued at back as followup.
      makeLine(2, {
        type: "input.accepted",
        inputId: "in-steer-declined",
        from: { kind: "user" },
        mode: "steer",
        text: "declined steer survives eviction",
        clientRequestId: "cr-sd",
        v: 1,
        seq: 2,
        at: AT,
      }),
      makeLine(3, {
        type: "input.delivered",
        inputId: "in-steer-declined",
        runId: "run-1",
        as: "steer",
        outcome: "accepted",
        v: 1,
        seq: 3,
        at: AT,
      }),
      makeLine(4, {
        type: "input.delivered",
        inputId: "in-steer-declined",
        runId: "run-1",
        as: "steer",
        outcome: "declined",
        v: 1,
        seq: 4,
        at: AT,
      }),
      // 2) Unknown delivery -> held behind resend:run-1, then resolved as resend -> prepended to queue.
      makeLine(5, {
        type: "input.accepted",
        inputId: "in-resend-ok",
        from: { kind: "user" },
        mode: "followup",
        text: "resent after hold",
        clientRequestId: "cr-ro",
        v: 1,
        seq: 5,
        at: AT,
      }),
      makeLine(6, {
        type: "input.delivered",
        inputId: "in-resend-ok",
        runId: "run-1",
        as: "turn",
        outcome: "unknown",
        v: 1,
        seq: 6,
        at: AT,
      }),
      makeLine(7, {
        type: "request.resolved",
        requestId: "resend:run-1",
        outcome: "resend",
        v: 1,
        seq: 7,
        at: AT,
      }),
      // 3) Unknown delivery -> held behind resend:run-2, then dropped -> stays gone.
      makeLine(8, {
        type: "input.accepted",
        inputId: "in-resend-drop",
        from: { kind: "user" },
        mode: "followup",
        text: "dropped after hold",
        clientRequestId: "cr-rd",
        v: 1,
        seq: 8,
        at: AT,
      }),
      makeLine(9, {
        type: "input.delivered",
        inputId: "in-resend-drop",
        runId: "run-2",
        as: "turn",
        outcome: "unknown",
        v: 1,
        seq: 9,
        at: AT,
      }),
      makeLine(10, {
        type: "request.resolved",
        requestId: "resend:run-2",
        outcome: "decline",
        v: 1,
        seq: 10,
        at: AT,
      }),
    ];

    // Push > 600 items so seq 2..10 are all evicted into checkpointFold.
    for (let seq = 11; seq <= 630; seq++) {
      events.push(
        makeLine(seq, {
          type: "item.completed",
          runId: "run-1",
          item: {
            ...baseItem(`ev-${seq}`, seq, "run-1"),
            type: "assistant_message",
            messageId: `evm-${seq}`,
            text: `step ${seq}`,
            streaming: false,
          },
          engineLocator: null,
          v: 1,
          seq,
          at: AT2,
        }),
      );
    }

    state = applyThreadEvents(state, "t-evict-q", events);
    const projected = projectGoat2Thread(state);
    expect(
      projected.runs
        .filter((r) => r.status === "queued")
        .map((r) => ({ id: r.id, queuePosition: r.queuePosition })),
    ).toEqual([
      { id: "in-resend-ok", queuePosition: 1 },
      { id: "in-steer-declined", queuePosition: 2 },
    ]);
    expect(projected.messages.some((m) => m.id === "in-resend-drop")).toBe(false);
  });

  it("retires read steers from steeredInputs on input.steer_read across live and evicted folds", () => {
    let state = emptyThreadState("t-steer-read");
    const events: LogLine[] = [
      makeLine(1, {
        type: "run.started",
        runId: "run-1",
        inputIds: [],
        generation: 1,
        engineRef: null,
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "input.accepted",
        inputId: "in-steer-read",
        from: { kind: "user" },
        mode: "steer",
        text: "already read by engine",
        clientRequestId: "cr-sr",
        v: 1,
        seq: 2,
        at: AT,
      }),
      makeLine(3, {
        type: "input.steering",
        inputId: "in-steer-read",
        runId: "run-1",
        v: 1,
        seq: 3,
        at: AT,
      }),
      makeLine(4, {
        type: "input.delivered",
        inputId: "in-steer-read",
        runId: "run-1",
        as: "steer",
        outcome: "accepted",
        v: 1,
        seq: 4,
        at: AT,
      }),
      makeLine(5, {
        type: "input.steer_read",
        inputId: "in-steer-read",
        runId: "run-1",
        v: 1,
        seq: 5,
        at: AT,
      }),
      // A stray declined after input.steer_read must not requeue the read steer.
      makeLine(6, {
        type: "input.delivered",
        inputId: "in-steer-read",
        runId: "run-1",
        as: "steer",
        outcome: "declined",
        v: 1,
        seq: 6,
        at: AT,
      }),
    ];
    state = applyThreadEvents(state, "t-steer-read", events);
    const projected = projectGoat2Thread(state);
    expect(projected.runs.filter((r) => r.status === "queued")).toEqual([]);
  });

  it("retains queued inputs and active run when thread.created replay evicts >600 lines without any checkpoint or caught-up fold", () => {
    const lines: Array<LogLine> = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Long First Run",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/workspace/app",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-first",
        generation: 1,
        engineRef: null,
        inputIds: [],
        v: 1,
        seq: 2,
        at: AT,
      }),
      makeLine(3, {
        type: "input.accepted",
        inputId: "in-early-q1",
        from: { kind: "user" },
        mode: "followup",
        text: "queued early during long first run",
        clientRequestId: "cr-early-q1",
        v: 1,
        seq: 3,
        at: AT,
      }),
    ];
    for (let seq = 4; seq <= 625; seq++) {
      lines.push(
        makeLine(seq, {
          type: "item.completed",
          runId: "run-first",
          item: {
            ...baseItem(`first-${seq}`, seq, "run-first"),
            type: "assistant_message",
            messageId: `first-m-${seq}`,
            text: `step ${seq}`,
            streaming: false,
          },
          engineLocator: null,
          v: 1,
          seq,
          at: AT2,
        }),
      );
    }

    // No checkpoint line and no fold on thread_caught_up (host omits caught-up snapshot on thread.created replay).
    let state = applyThreadEvents(emptyThreadState("t-no-cp"), "t-no-cp", lines);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-no-cp",
      cursor: { epoch: "ep-1", seq: 625 },
    });

    const projected = projectGoat2Thread(state);
    expect(projected.runs.map((r) => ({ id: r.id, status: r.status, queuePosition: r.queuePosition }))).toEqual([
      { id: "run-first", status: "running", queuePosition: undefined },
      { id: "in-early-q1", status: "queued", queuePosition: 1 },
    ]);
    expect(projected.turnItems.find((i) => i.id === "in-early-q1")).toMatchObject({
      type: "user_message",
      status: "pending",
      inputIntent: "queued_turn",
      text: "queued early during long first run",
    });
    expect(deriveGoat2PendingQueueIds(state)).toEqual(["in-early-q1"]);
  });

  it("projects card.startHold into starting run + presentRunStartHold and clears on run.accepted, finish, or fence", () => {
    const startLines = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Hold thread",
        projectId: null,
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/workspace/app",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-hold",
        inputIds: [],
        generation: 1,
        engineRef: null,
        v: 1,
        seq: 2,
        at: AT,
      }),
    ];
    let state = applyThreadEvents(emptyThreadState("t-1"), "t-1", startLines);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-1",
      cursor: { epoch: "ep-1", seq: 2 },
      card: makeCard({
        appliedSeq: 2,
        status: "running",
        activeRunId: "run-hold",
        startHold: {
          runId: "run-hold",
          reason: "unowned_turn",
          nativeTurnId: "native-turn-7",
        },
      }),
    });

    const unownedProj = projectGoat2Thread(state);
    expect(presentRunStartHold(unownedProj.runs)).toEqual({
      runId: "run-hold",
      reason: "unowned_turn",
      nativeTurnId: "native-turn-7",
      title: "Waiting for another Codex turn",
      description:
        "Codex is working on turn native-turn-7 that no message here started, such as a goal continuation. This message starts when it ends.",
    });

    // Live card overlay (`restart_survivor`) overrides checkpoint card when newer/present.
    const survivorProj = projectGoat2Thread(state, {
      liveCard: makeCard({
        appliedSeq: 2,
        cardSeq: 2,
        status: "running",
        activeRunId: "run-hold",
        startHold: {
          runId: "run-hold",
          reason: "restart_survivor",
          nativeTurnId: "native-survivor",
        },
      }),
    });
    expect(presentRunStartHold(survivorProj.runs)).toEqual({
      runId: "run-hold",
      reason: "restart_survivor",
      nativeTurnId: "native-survivor",
      title: "Waiting for an earlier Codex turn",
      description:
        "Codex is still working on turn native-survivor, which an earlier run of this thread started. This message starts when it ends.",
    });

    // Stale guard 1: fenced card suppresses startHold.
    const fencedProj = projectGoat2Thread(state, {
      liveCard: makeCard({
        appliedSeq: 2,
        cardSeq: 3,
        fenced: { at: AT2, reason: "log_write_failed" },
        status: "running",
        activeRunId: "run-hold",
        startHold: { runId: "run-hold", reason: "unowned_turn" },
      }),
    });
    expect(presentRunStartHold(fencedProj.runs)).toBeNull();

    // Stale guard 2: once `run.accepted` lands, `startHold` is cleared even before refreshed card arrives.
    const acceptedState = applyThreadEvents(state, "t-1", [
      makeLine(3, {
        type: "run.accepted",
        runId: "run-hold",
        engineTurnRef: { driver: "codex", id: "native-new" },
        v: 1,
        seq: 3,
        at: AT2,
      }),
    ]);
    const acceptedProj = projectGoat2Thread(acceptedState);
    expect(presentRunStartHold(acceptedProj.runs)).toBeNull();
    expect(acceptedProj.runs[0]?.status).toBe("running");

    // Stale guard 3: once `run.finished` lands, `startHold` is cleared even on stale card.
    const finishedState = applyThreadEvents(state, "t-1", [
      makeLine(3, {
        type: "run.finished",
        runId: "run-hold",
        outcome: "interrupted",
        v: 1,
        seq: 3,
        at: AT2,
      }),
    ]);
    expect(presentRunStartHold(projectGoat2Thread(finishedState).runs)).toBeNull();
  });

  it("projects card.runStop into synthetic run_interrupt_request and settles with run_interrupt_result", () => {
    let state = applyThreadEvents(emptyThreadState("t-1"), "t-1", [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Stop thread",
        projectId: null,
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/workspace/app",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-stop",
        inputIds: [],
        generation: 1,
        engineRef: null,
        v: 1,
        seq: 2,
        at: AT,
      }),
    ]);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-1",
      cursor: { epoch: "ep-1", seq: 2 },
      card: makeCard({
        appliedSeq: 2,
        status: "running",
        activeRunId: "run-stop",
        runStop: {
          runId: "run-stop",
          requestedAt: AT2,
          background: false,
        },
      }),
    });

    const stoppingProj = projectGoat2Thread(state);
    expect(runStopRequested(stoppingProj, "run-stop" as never)).toBe(true);
    expect(presentRunStop(stoppingProj)).toMatchObject({
      state: "stopping",
      runId: "run-stop",
      requestedAt: DateTime.formatIso(DateTime.makeUnsafe(AT2)),
      background: false,
    });
    expect(stoppingProj.turnItems).toContainEqual(
      expect.objectContaining({
        type: "run_interrupt_request",
        runId: "run-stop",
        holdsQueue: true,
      }),
    );

    // Unresponsive stop sets `unresponsiveAt` -> `state: "unresponsive"`.
    const unresponsiveProj = projectGoat2Thread(state, {
      liveCard: makeCard({
        appliedSeq: 2,
        cardSeq: 3,
        status: "running",
        activeRunId: "run-stop",
        runStop: {
          runId: "run-stop",
          requestedAt: AT2,
          unresponsiveAt: AT2,
          background: false,
        },
      }),
    });
    expect(presentRunStop(unresponsiveProj)).toMatchObject({
      state: "unresponsive",
      runId: "run-stop",
      background: false,
    });

    // Fenced card clears runStop.
    const fencedProj = projectGoat2Thread(state, {
      liveCard: makeCard({
        appliedSeq: 2,
        cardSeq: 4,
        fenced: { at: AT2, reason: "log_write_failed" },
        status: "running",
        activeRunId: "run-stop",
        runStop: { runId: "run-stop", requestedAt: AT2, background: false },
      }),
    });
    expect(presentRunStop(fencedProj)).toBeNull();

    // Settled interrupted run emits `run_interrupt_result` and `presentRunStop` clears.
    const settledState = applyThreadEvents(state, "t-1", [
      makeLine(3, {
        type: "run.finished",
        runId: "run-stop",
        outcome: "interrupted",
        stoppedBy: "person",
        reason: "stopped",
        v: 1,
        seq: 3,
        at: AT2,
      }),
    ]);
    const settledProj = projectGoat2Thread(settledState);
    expect(presentRunStop(settledProj)).toBeNull();
    expect(settledProj.turnItems).toContainEqual(
      expect.objectContaining({
        type: "run_interrupt_result",
        runId: "run-stop",
        message: "Run interrupted",
      }),
    );

    // Unresponsive background stop persists after `run.finished`.
    const bgStopProj = projectGoat2Thread(
      applyThreadEvents(
        emptyThreadState("t-bg"),
        "t-bg",
        [
          makeLine(1, {
            type: "thread.created",
            kind: "human",
            title: "BG Stop",
            projectId: null,
            botId: null,
            parent: null,
            engine: {
              providerInstanceId: "codex",
              modelSelection: { instanceId: "codex", model: "gpt-5" },
              runtimeMode: "full-access",
              cwd: "/workspace/app",
            },
            followUpMode: "followup",
            v: 1,
            seq: 1,
            at: AT,
          }),
          makeLine(2, {
            type: "run.started",
            runId: "run-bg",
            inputIds: [],
            generation: 1,
            engineRef: null,
            v: 1,
            seq: 2,
            at: AT,
          }),
          makeLine(3, {
            type: "run.finished",
            runId: "run-bg",
            outcome: "interrupted",
            stoppedBy: "person",
            v: 1,
            seq: 3,
            at: AT2,
          }),
        ],
      ),
      {
        liveCard: makeCard({
          id: "t-bg",
          appliedSeq: 3,
          status: "idle",
          runStop: {
            runId: "run-bg",
            requestedAt: AT2,
            unresponsiveAt: AT2,
            background: true,
          },
        }),
      },
    );
    expect(presentRunStop(bgStopProj)).toMatchObject({
      state: "unresponsive",
      runId: "run-bg",
      background: true,
    });
  });

  it("never resurrects a cleared startHold or runStop on same-cursor ThreadCaughtUp replay", () => {
    const baseState = applyThreadEvents(emptyThreadState("t-replay-clear"), "t-replay-clear", [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Replay clear",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace/app",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-clear",
        inputIds: [],
        generation: 1,
        engineRef: null,
        v: 1,
        seq: 2,
        at: AT,
      }),
    ]);

    const heldCaughtUp = applyThreadCaughtUp(baseState, {
      type: "thread_caught_up",
      subId: "sub-1",
      threadId: "t-replay-clear",
      cursor: { epoch: "ep-1", seq: 2 },
      card: makeCard({
        id: "t-replay-clear",
        appliedSeq: 2,
        status: "running",
        activeRunId: "run-clear",
        startHold: {
          runId: "run-clear",
          reason: "unowned_turn",
          nativeTurnId: "native-1",
        },
        runStop: {
          runId: "run-clear",
          requestedAt: AT,
          background: false,
        },
      }),
    });
    expect(presentRunStartHold(projectGoat2Thread(heldCaughtUp).runs)).not.toBeNull();
    expect(presentRunStop(projectGoat2Thread(heldCaughtUp))).not.toBeNull();

    // 1. Fresh host attaches updated card with overlays cleared at the exact same cursor.
    const clearedWithCard = applyThreadCaughtUp(heldCaughtUp, {
      type: "thread_caught_up",
      subId: "sub-2",
      threadId: "t-replay-clear",
      cursor: { epoch: "ep-1", seq: 2 },
      card: makeCard({
        id: "t-replay-clear",
        appliedSeq: 2,
        status: "running",
        activeRunId: "run-clear",
      }),
    });
    expect(presentRunStartHold(projectGoat2Thread(clearedWithCard).runs)).toBeNull();
    expect(presentRunStop(projectGoat2Thread(clearedWithCard))).toBeNull();

    // 2. Older host omitting `card` on same-cursor catch-up strips stale overlays from retained checkpointCard.
    const clearedWithoutCard = applyThreadCaughtUp(heldCaughtUp, {
      type: "thread_caught_up",
      subId: "sub-3",
      threadId: "t-replay-clear",
      cursor: { epoch: "ep-1", seq: 2 },
    });
    expect(presentRunStartHold(projectGoat2Thread(clearedWithoutCard).runs)).toBeNull();
    expect(presentRunStop(projectGoat2Thread(clearedWithoutCard))).toBeNull();
  });
});

describe("a stored tool call keeps its compact metadata (owner bug 2026-12-05)", () => {
  it("reads the outputMeta of an omitted output as the output, still marked omitted", () => {
    // How the log holds Antigravity's thread.launch: the output moved to its blob (thread-store blob.rs prepare_item).
    const stored = {
      ...baseItem("call-1"),
      type: "dynamic_tool",
      toolName: "goat.goat_call",
      input: { path: "thread.launch" },
      outputOmitted: true,
      outputMeta: { threadId: "t-remote" },
    } as unknown as TurnItem;
    expect(projectTurnItem(stored)).toMatchObject({
      type: "dynamic_tool",
      output: { threadId: "t-remote" },
      outputOmitted: true,
    });
    // A kept output (get_turn_item) wins over the metadata.
    const kept = { ...stored, output: { threadId: "t-remote", host: "cc-03", peerNodeId: "peer-c3" }, outputOmitted: undefined } as unknown as TurnItem;
    expect(projectTurnItem(kept)).toMatchObject({ output: { threadId: "t-remote", host: "cc-03", peerNodeId: "peer-c3" } });
  });
});

// Plan mode switch (owner 2026-12-05): off, a thread saved in Plan shows as default, as goat2-host serves and runs it.
describe("Plan mode switch", () => {
  const changed = (state: ReturnType<typeof emptyThreadState>, seq: number, interactionMode: "default" | "plan") =>
    applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t-1", line: makeLine(seq, { type: "thread.changed", interactionMode, v: 1, seq, at: AT }) });
  it("projects a Plan checkpoint and a later switch to Plan as default while Plan is off", () => {
    planSwitch.on = false;
    const state: ReturnType<typeof emptyThreadState> = { ...emptyThreadState("t-1"), checkpointCard: makeCard({ interactionMode: "plan" }) };
    expect(projectGoat2Thread(state).thread.interactionMode).toBe("default");
    expect(projectGoat2Thread(changed(state, 6, "plan")).thread.interactionMode).toBe("default");
  });
  it("projects Plan from a checkpoint and subsequent mode changes while Plan is on", () => {
    planSwitch.on = true;
    try {
      let state: ReturnType<typeof emptyThreadState> = { ...emptyThreadState("t-1"), checkpointCard: makeCard({ interactionMode: "plan" }) };
      expect(projectGoat2Thread(state).thread.interactionMode).toBe("plan");
      state = changed(state, 6, "default");
      expect(projectGoat2Thread(state).thread.interactionMode).toBe("default");
      state = changed(state, 7, "plan");
      expect(projectGoat2Thread(state).thread.interactionMode).toBe("plan");
    } finally {
      planSwitch.on = false;
    }
  });
});
describe("pull request watch updates (goat2-host-core core/pr_watch.rs)", () => {
  it("keeps the engine's echo of GOAT's own input createdBy system, so the phone draws its event row", () => {
    const text = "Pull request #4833 (https://github.com/goat-si/goat/pull/4833) was merged, so GOAT stopped watching it.";
    const state = applyThreadEvents(emptyThreadState("t-1"), "t-1", [
      makeLine(1, { type: "input.accepted", inputId: "w1", from: { kind: "system" }, mode: "steer", text, clientRequestId: "pr-watch:terminal:w1" } as unknown as Extract<LogLine, { type: "input.accepted" }>),
      makeLine(2, { type: "run.started", runId: "run-1", inputIds: ["w1"], generation: 1, engineRef: null } as unknown as Extract<LogLine, { type: "run.started" }>),
      makeLine(3, {
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: { ...baseItem("echo-w1", 1), type: "user_message", messageId: "w1", text, createdBy: "user", creationSource: "provider", inputIntent: "steer", attachments: [] },
      } as unknown as Extract<LogLine, { type: "item.completed" }>),
    ]);
    const users = projectGoat2Thread(state).messages.filter((message) => message.role === "user");
    expect(users.map((message) => [message.text, message.createdBy])).toEqual([[text, "system"]]);
  });
});

it("keeps the bot input's agent attribution when a provider echoes it as the user", () => {
  const threadId = "goat-bot-session:review";
  const state = applyThreadEvents(emptyThreadState(threadId), threadId, [
    { v: 1, seq: 1, at: AT, type: "input.accepted", inputId: "agent", from: { kind: "user" },
      createdBy: "agent", senderThreadId: "worker", mode: "followup", text: "Build finished", clientRequestId: "agent-send" },
    { v: 1, seq: 2, at: AT, type: "run.started", runId: "run-1", inputIds: ["agent"], generation: 1, engineRef: null },
    { v: 1, seq: 3, at: AT, type: "item.completed", runId: "run-1", engineLocator: null,
      item: { ...baseItem("echo", 1), threadId, type: "user_message", messageId: "agent", text: "Build finished",
        createdBy: "user", creationSource: "provider", inputIntent: "turn_start", attachments: [] } },
  ]);
  expect(projectGoat2Thread(state).messages).toMatchObject([{ createdBy: "agent", senderThreadId: "worker" }]);
});

describe("branched threads on paired mobile read path (threadProjection)", () => {
  it("projects only the active branch and keeps sparse branched replays starting at seq 1 pageable", () => {
    const threadId = "t-branched-mobile";
    let state = applyThreadEvents(emptyThreadState(threadId), threadId, [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Branched thread",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/workspace/app",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, { type: "input.accepted", inputId: "in-a", from: { kind: "user" }, mode: "steer", text: "promptA", clientRequestId: "c-a", attachments: [], startsRun: true } as unknown as Extract<LogLine, { type: "input.accepted" }>),
      makeLine(3, { type: "run.started", runId: "r-a", inputIds: ["in-a"], generation: 1, engineRef: null } as unknown as Extract<LogLine, { type: "run.started" }>),
      makeLine(4, {
        type: "item.completed",
        runId: "r-a",
        engineLocator: null,
        item: { ...baseItem("a-msg", 1), threadId, type: "assistant_message", text: "replyA" },
      } as unknown as Extract<LogLine, { type: "item.completed" }>),
      makeLine(5, { type: "run.finished", runId: "r-a", outcome: "completed" } as unknown as Extract<LogLine, { type: "run.finished" }>),
      // Sparse gap between seq 5 and seq 20 (simulating dropped inactive turns while seq 1 is present).
      makeLine(20, {
        type: "branch.switched",
        activeHeadRunId: null,
        previousHeadRunId: "r-a",
        rewoundBeforeRunId: "r-a",
        executionMode: "fresh_root",
        engineRef: null,
      } as unknown as Extract<LogLine, { type: "branch.switched" }>),
      makeLine(21, { type: "input.accepted", inputId: "in-b", from: { kind: "user" }, mode: "steer", text: "promptB", clientRequestId: "c-b", attachments: [], startsRun: true } as unknown as Extract<LogLine, { type: "input.accepted" }>),
      makeLine(22, { type: "run.started", runId: "r-b", inputIds: ["in-b"], generation: 1, engineRef: null } as unknown as Extract<LogLine, { type: "run.started" }>),
      makeLine(23, {
        type: "item.completed",
        runId: "r-b",
        engineLocator: null,
        item: { ...baseItem("b-msg", 1), threadId, type: "assistant_message", text: "replyB" },
      } as unknown as Extract<LogLine, { type: "item.completed" }>),
      makeLine(24, { type: "run.finished", runId: "r-b", outcome: "completed" } as unknown as Extract<LogLine, { type: "run.finished" }>),
      makeLine(25, {
        type: "branch.switched",
        activeHeadRunId: "r-a",
        previousHeadRunId: "r-b",
        executionMode: "context_carryover",
        engineRef: null,
      } as unknown as Extract<LogLine, { type: "branch.switched" }>),
    ]);

    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "sub-1",
      threadId,
      cursor: { epoch: "ep-1", seq: 25 },
    });

    const projected = projectGoat2Thread(state);
    expect(projected.messages.map((m) => m.text)).toEqual(["promptA", "replyA"]);
    expect(state.oldestSeq).toBe(1);
    expect(hasEarlierThreadHistory(state)).toBe(true);
    expect(earlierHistoryBeforeSeq(state)).toBe(20);

    // Exhausting a gap of skipped tags advances cleanly without looping on before=20.
    const paged = applyThreadPage(
      state,
      { type: "page", reqId: "pg-1", threadId, lines: [], hasMore: false },
      { expand: true, beforeSeq: 20 },
    );
    expect(earlierHistoryBeforeSeq(paged)).toBeNull();
    expect(hasEarlierThreadHistory(paged)).toBe(false);
  });

  it("reconciles dormant branch inputs across 600-line live eviction without leaking promptB after switching back to A", () => {
    const threadId = "t-evict-branch";
    const headLines: LogLine[] = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Evict branch",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/workspace/app",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, { type: "input.accepted", inputId: "inA", from: { kind: "user" }, mode: "steer", text: "promptA", clientRequestId: "cA", attachments: [], startsRun: true } as unknown as Extract<LogLine, { type: "input.accepted" }>),
      makeLine(3, { type: "run.started", runId: "rA", inputIds: ["inA"], generation: 1, engineRef: null } as unknown as Extract<LogLine, { type: "run.started" }>),
      makeLine(4, {
        type: "item.completed",
        runId: "rA",
        engineLocator: null,
        item: { ...baseItem("a1", 1), threadId, type: "assistant_message", text: "replyA" },
      } as unknown as Extract<LogLine, { type: "item.completed" }>),
      makeLine(5, { type: "run.finished", runId: "rA", outcome: "completed" } as unknown as Extract<LogLine, { type: "run.finished" }>),
    ];
    const rewindLines: LogLine[] = [
      makeLine(6, {
        type: "branch.switched",
        activeHeadRunId: null,
        previousHeadRunId: "rA",
        rewoundBeforeRunId: "rA",
        executionMode: "fresh_root",
        engineRef: null,
      } as unknown as Extract<LogLine, { type: "branch.switched" }>),
      makeLine(7, { type: "input.accepted", inputId: "inB", from: { kind: "user" }, mode: "steer", text: "promptB", clientRequestId: "cB", attachments: [], startsRun: true } as unknown as Extract<LogLine, { type: "input.accepted" }>),
    ];
    const bLines: LogLine[] = [
      makeLine(8, { type: "run.started", runId: "rB", inputIds: ["inB"], generation: 1, engineRef: null } as unknown as Extract<LogLine, { type: "run.started" }>),
      makeLine(9, { type: "input.delivered", inputId: "inB", runId: "rB", as: "turn", outcome: "accepted" } as unknown as Extract<LogLine, { type: "input.delivered" }>),
    ];
    for (let i = 0; i < 596; i += 1) {
      bLines.push(
        makeLine(10 + i, {
          type: "item.completed",
          runId: "rB",
          engineLocator: null,
          item: { ...baseItem(`b-item-${i}`, i + 1), threadId, type: "reasoning", text: `step ${i}` },
        } as unknown as Extract<LogLine, { type: "item.completed" }>),
      );
    }
    bLines.push(
      makeLine(606, { type: "run.finished", runId: "rB", outcome: "completed" } as unknown as Extract<LogLine, { type: "run.finished" }>),
      makeLine(607, {
        type: "branch.switched",
        activeHeadRunId: "rA",
        previousHeadRunId: "rB",
        executionMode: "context_carryover",
        engineRef: null,
      } as unknown as Extract<LogLine, { type: "branch.switched" }>),
    );

    let state = applyThreadEvents(emptyThreadState(threadId), threadId, headLines);
    state = applyThreadCaughtUp(state, { type: "thread_caught_up", subId: "s1", threadId, cursor: { epoch: "ep-1", seq: 5 } });
    state = applyThreadEvents(state, threadId, [...rewindLines, ...bLines]);
    // seq 1..7 were evicted past 600 lines; promptB must NOT leak as an unassigned active input.
    expect(projectGoat2Thread(state).messages.map((m) => m.text)).toEqual([]);

    // Backfilling seq 1..7 restores Branch A cleanly without leaking promptB.
    const backfilled = applyThreadPage(
      state,
      { type: "page", reqId: "pg-backfill", threadId, lines: [...headLines, ...rewindLines], hasMore: false },
      { expand: true, beforeSeq: 8 },
    );
    expect(projectGoat2Thread(backfilled).messages.map((m) => m.text)).toEqual(["promptA", "replyA"]);
  });

  it("constructs synthetic and streaming turn items structurally without redundant decodeTurnItemOption calls", () => {
    const threadId = "t-structural";
    let state = applyThreadEvents(emptyThreadState(threadId), threadId, [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Structural projection",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/workspace/app",
        },
        followUpMode: "steer",
      } as unknown as Extract<LogLine, { type: "thread.created" }>),
      makeLine(2, {
        type: "input.accepted",
        inputId: "in-1",
        from: { kind: "user" },
        mode: "turn",
        text: "Hello world",
        clientRequestId: "c-1",
        attachments: [],
        startsRun: true,
      } as unknown as Extract<LogLine, { type: "input.accepted" }>),
      makeLine(3, {
        type: "run.started",
        runId: "run-1",
        inputIds: ["in-1"],
        generation: 1,
        engineRef: null,
      } as unknown as Extract<LogLine, { type: "run.started" }>),
      makeLine(4, {
        type: "run.finished",
        runId: "run-1",
        outcome: "interrupted",
      } as unknown as Extract<LogLine, { type: "run.finished" }>),
      makeLine(5, {
        type: "session.cleared",
        reason: "user_clear",
      } as unknown as Extract<LogLine, { type: "session.cleared" }>),
      makeLine(6, {
        type: "run.started",
        runId: "run-2",
        inputIds: [],
        generation: 2,
        engineRef: null,
      } as unknown as Extract<LogLine, { type: "run.started" }>),
    ]);
    state = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId,
      itemId: "stream-ans",
      offset: 0,
      streamKind: "assistant_text",
      text: "Streaming answer...",
    }).state;
    state = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId,
      itemId: "stream-cmd",
      offset: 0,
      streamKind: "command_output",
      text: "stdout line\n",
    }).state;

    const decodeTurnItemBefore = decoderSpy.decodeTurnItemOptionCalls;
    const syncBefore = decoderSpy.syncCompileCount;
    const optionBefore = decoderSpy.optionCompileCount;

    const projection = projectGoat2Thread(state);
    expect(decoderSpy.decodeTurnItemOptionCalls - decodeTurnItemBefore).toBe(0);
    expect(decoderSpy.syncCompileCount - syncBefore).toBe(0);
    expect(decoderSpy.optionCompileCount - optionBefore).toBe(0);

    expect(projection.turnItems.map((i) => i.type)).toEqual([
      "user_message",
      "run_interrupt_result",
      "system_notice",
      "assistant_message",
      "command_execution",
    ]);

    const encoded = Schema.encodeSync(OrchestrationV2ThreadProjection)(projection);
    expect(Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)(encoded)).toEqual(projection);

    // Non-string streaming payloads are dropped cleanly instead of producing malformed items
    const malformedProjection = projectGoat2Thread({
      ...state,
      streaming: { ...state.streaming, "bad-stream": null as unknown as string },
      toolOutput: {
        ...state.toolOutput,
        "bad-tool": { kind: "command_output", text: 123 as unknown as string },
      },
    });
    expect(malformedProjection.turnItems.map((i) => i.id)).toEqual(
      projection.turnItems.map((i) => i.id),
    );
  });
});
