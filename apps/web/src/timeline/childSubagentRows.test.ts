import { describe, expect, it } from "vitest";
import { blankCard, item, line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { deriveMessagesTimelineRows } from "../components/chat/MessagesTimeline.logic.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import {
  childCardsEqual,
  EMPTY_CHILD_CARDS,
  firstLine,
  mapChildNotificationOutcome,
  mapChildSubagentStatus,
  selectChildCardsForThread,
  validProviderSlug,
  type ChildCardsById,
} from "./childSubagentRows.ts";
import { projectGoat2Lines } from "./projectThread.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";

const BASE_TIME = "2026-12-01T10:00:00.000Z";
const at = (seconds: number) => new Date(Date.parse(BASE_TIME) + seconds * 1000).toISOString();

const userAccepted = (seq: number, inputId: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text, clientRequestId: `c-${inputId}` });
const childAccepted = (seq: number, inputId: string, childThreadId: string, text: string, mode: "followup" | "steer" = "followup"): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId, from: { kind: "child", threadId: childThreadId }, mode, text, clientRequestId: `child-${inputId}` });
const systemAccepted = (seq: number, inputId: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId, from: { kind: "system" }, mode: "followup", text, clientRequestId: `sys-${inputId}` });
const runStarted = (seq: number, runId: string, inputIds: string[]): LogLine =>
  line(seq, at(seq), { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
const runFinished = (seq: number, runId: string): LogLine =>
  line(seq, at(seq), { type: "run.finished", runId, outcome: "completed" });
const childStarted = (seq: number, childThreadId: string, task: string, byItemId = "tool-1"): LogLine =>
  line(seq, at(seq), { type: "child.started", childThreadId, task, byItemId });
const childReported = (seq: number, childThreadId: string, status: "completed" | "failed" | "interrupted" | "interrupted_by_restart" | "unknown", summary: string, timestamp = at(seq)): LogLine =>
  line(seq, timestamp, { type: "child.reported", childThreadId, childRunId: `run-${childThreadId}`, status, summary, childCursor: { epoch: "ep-1", seq: 4 } });
const completed = (seq: number, runId: string, id: string, body: Record<string, unknown>): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("parent-1", runId, id, at(seq), body as never) });
const assistantMessage = (seq: number, runId: string, id: string, text: string) =>
  completed(seq, runId, id, { type: "assistant_message", messageId: `msg-${id}`, text, streaming: false });
const commandItem = (seq: number, runId: string, id: string, input: string) =>
  completed(seq, runId, id, { type: "command_execution", input, exitCode: 0, output: "ok" });
const userMessageEcho = (seq: number, runId: string, id: string, messageId: string, text: string) =>
  completed(seq, runId, id, { type: "user_message", createdBy: "agent", creationSource: "web", messageId, inputIntent: "turn_start", text, attachments: [] });
const steered = (seq: number, inputId: string, runId: string): LogLine =>
  line(seq, at(seq), { type: "input.delivered", inputId, runId, as: "steer", outcome: "accepted" });

const cardMeta = (title: string, providerInstanceId = "codex", driver = providerInstanceId, model = "gpt-5") =>
  ({ title, providerInstanceId, model, driver });
const notifications = (p: ReturnType<typeof projectGoat2Lines>) =>
  p.visibleTurnItems.filter((r) => r.item.type === "notification");
const toRows = (timelineEntries: ReturnType<typeof deriveTimelineEntriesFromVisibleTurnItems>, expandedRunIds?: Set<never>) =>
  deriveMessagesTimelineRows({
    timelineEntries,
    isWorking: false,
    turnDiffSummaries: [],
    supportsConversationRollback: false,
    ...(expandedRunIds ? { expandedRunIds } : {}),
  });

describe("childSubagentRows pure helpers", () => {
  it("normalizes and truncates firstLine cleanly", () => {
    for (const [input, max, expected] of [
      ["", undefined, ""],
      ["   \n\t\n  ", undefined, ""],
      ["\n\n  Review   PR  #7712 \nSecond line", undefined, "Review PR #7712"],
      ["a".repeat(100), 80, `${"a".repeat(79)}…`],
      ["hello world today", 12, "hello world…"],
      ["abc", 1, "…"],
      ["abc", 0, ""],
    ] as const) {
      expect(firstLine(input, max)).toBe(expected);
    }
  });

  it("validates provider slugs against v1 slugSchema", () => {
    for (const [input, expected] of [
      ["codex", "codex"],
      ["claudeAgent", "claudeAgent"],
      ["acp_work-1", "acp_work-1"],
      ["  codex  ", "codex"],
      ["", "unknown"],
      [null, "unknown"],
      [undefined, "unknown"],
      ["123invalid", "unknown"],
      ["has space", "unknown"],
      ["a".repeat(65), "unknown"],
    ] as const) {
      expect(validProviderSlug(input)).toBe(expected);
    }
    expect(validProviderSlug("bad/slug", "codex")).toBe("codex");
  });

  it("maps child reported statuses for subagent rows and notifications", () => {
    for (const [status, expected] of [
      ["completed", "completed"],
      ["failed", "failed"],
      ["interrupted", "interrupted"],
      ["interrupted_by_restart", "interrupted"],
      ["unknown", "interrupted"],
      ["future_status", "interrupted"],
    ] as const) {
      expect(mapChildSubagentStatus(status)).toBe(expected);
    }
    for (const [status, expected] of [
      [undefined, "completed"],
      ["completed", "completed"],
      ["failed", "failed"],
      ["interrupted", "cancelled"],
      ["interrupted_by_restart", "cancelled"],
      ["unknown", "cancelled"],
    ] as const) {
      expect(mapChildNotificationOutcome(status)).toBe(expected);
    }
  });

  it("selects direct child cards and compares shallowly per child entry", () => {
    const baseChildA = blankCard("c-a", "worker", "Inspect tests", at(1), { botId: null, parent: { threadId: "p1", byItemId: "tool-a" }, model: "gpt-5", cwd: "/repo" });
    const childA = { ...baseChildA, engine: { ...baseChildA.engine, providerInstanceId: "codex-work" } };
    const otherChild = blankCard("c-other", "worker", "Other", at(1), { botId: null, parent: { threadId: "p2", byItemId: "tool-b" }, model: "gpt-5", cwd: "/repo" });
    const providers = [{ instanceId: "codex-work", driver: "codex" } as ServerProviderEntry];

    const selected = selectChildCardsForThread({ "c-a": childA, "c-other": otherChild }, "p1", providers);
    expect(selected).toEqual({ "c-a": cardMeta("Inspect tests", "codex-work", "codex") });
    expect(selectChildCardsForThread({ "c-other": otherChild }, "p1", providers)).toBe(EMPTY_CHILD_CARDS);
    expect(childCardsEqual(selected, { "c-a": cardMeta("Inspect tests", "codex-work", "codex") })).toBe(true);
    expect(childCardsEqual(selected, { "c-a": cardMeta("Renamed", "codex-work", "codex") })).toBe(false);
  });
});

describe("child.started and child.reported projection", () => {
  it("projects child.started into a decodable app_owned running subagent item with childCards metadata and title fallback", () => {
    const childCards: ChildCardsById = {
      "child-1": cardMeta("Review PR #7712", "claude-work", "claudeAgent", "claude-opus-4-6"),
      "child-2": cardMeta("   ", "bad slug!", "also bad!", "m"),
    };
    const projected = projectGoat2Thread({
      threadId: "parent-1",
      lines: [
        userAccepted(1, "u1", "Split the review"),
        runStarted(2, "r1", ["u1"]),
        childStarted(3, "child-1", "Run the full test suite\nand report regressions"),
        childStarted(4, "child-2", "\n  Audit   database   migrations  \nwith details"),
        childStarted(5, "child-3", "   \n  "),
      ],
      streaming: {},
      childCards,
    });

    expect(projected.undecodable).toEqual([]);
    const subagents = projected.visibleTurnItems.filter((row) => row.item.type === "subagent");
    expect(subagents).toHaveLength(3);
    expect(subagents[0]).toMatchObject({
      sourceItemId: "child:child-1",
      item: {
        id: "child:child-1",
        runId: "r1",
        type: "subagent",
        origin: "app_owned",
        subagentId: "child-1",
        childThreadId: "child-1",
        title: "Review PR #7712",
        prompt: "Run the full test suite\nand report regressions",
        status: "running",
        providerInstanceId: "claude-work",
        driver: "claudeAgent",
        result: null,
        completedAt: null,
      },
    });
    expect(subagents[0]?.item.startedAt).not.toBeNull();
    expect(subagents[1]?.item).toMatchObject({ id: "child:child-2", title: "Audit database migrations", providerInstanceId: "unknown", driver: "unknown", status: "running" });
    expect(subagents[2]?.item).toMatchObject({ id: "child:child-3", title: "Subagent", providerInstanceId: "unknown", driver: "unknown", status: "running" });
  });

  it("updates child.started in place for every child.reported status, preserving position and guarding zero/negative duration", () => {
    const cases = [
      { childId: "c-ok", reported: "completed", expected: "completed" },
      { childId: "c-fail", reported: "failed", expected: "failed" },
      { childId: "c-int", reported: "interrupted", expected: "interrupted" },
      { childId: "c-rst", reported: "interrupted_by_restart", expected: "interrupted" },
      { childId: "c-unk", reported: "unknown", expected: "interrupted" },
    ] as const;

    const projected = projectGoat2Lines("parent-1", [
      userAccepted(1, "u1", "Launch workers"),
      runStarted(2, "r1", ["u1"]),
      ...cases.map((c, idx) => childStarted(3 + idx, c.childId, `Task for ${c.childId}`)),
      commandItem(10, "r1", "cmd-after", "git status"),
      childReported(11, "c-ok", "completed", "All checks passed", at(3)),
      childReported(12, "c-fail", "failed", "Unit tests failed"),
      childReported(13, "c-int", "interrupted", ""),
      childReported(14, "c-rst", "interrupted_by_restart", "Host restarted"),
      childReported(15, "c-unk", "unknown", "Lost track"),
    ]);

    expect(projected.undecodable).toEqual([]);
    expect(projected.visibleTurnItems.map((row) => row.sourceItemId)).toEqual([
      "input:u1", "child:c-ok", "child:c-fail", "child:c-int", "child:c-rst", "child:c-unk", "cmd-after",
    ]);

    for (const c of cases) {
      const found = projected.visibleTurnItems.find((row) => row.sourceItemId === `child:${c.childId}`);
      expect(found?.item).toMatchObject({ type: "subagent", status: c.expected, prompt: `Task for ${c.childId}`, runId: "r1" });
      if (c.childId === "c-ok") {
        expect(found?.item.startedAt).toBeNull();
        expect(found?.item).toMatchObject({ result: "All checks passed" });
      } else {
        expect(found?.item.startedAt).not.toBeNull();
        if (c.childId === "c-int") expect(found?.item).toMatchObject({ result: null });
      }
      expect(found?.item.completedAt).not.toBeNull();
    }
  });

  it("creates a standalone completed subagent entry with startedAt: null when child.started was absent", () => {
    const projected = projectGoat2Lines(
      "parent-1",
      [runStarted(1, "r2", []), childReported(2, "child-late", "completed", "Finished after checkpoint")],
      { "child-late": cardMeta("Post-checkpoint worker") },
    );
    expect(projected.undecodable).toEqual([]);
    expect(projected.visibleTurnItems).toHaveLength(1);
    expect(projected.visibleTurnItems[0]?.item).toMatchObject({
      id: "child:child-late",
      type: "subagent",
      origin: "app_owned",
      subagentId: "child-late",
      childThreadId: "child-late",
      runId: "r2",
      title: "Post-checkpoint worker",
      prompt: "",
      status: "completed",
      startedAt: null,
      result: "Finished after checkpoint",
      providerInstanceId: "codex",
      driver: "codex",
    });
    expect(projected.visibleTurnItems[0]?.item.completedAt).not.toBeNull();
  });

  it("updates a child subagent in place when child.reported arrives after run.finished (late completion)", () => {
    const projected = projectGoat2Lines("parent-1", [
      userAccepted(1, "u1", "Start work"),
      runStarted(2, "r1", ["u1"]),
      childStarted(3, "child-1", "Background audit"),
      assistantMessage(4, "r1", "a1", "Started the background audit."),
      runFinished(5, "r1"),
      childReported(8, "child-1", "completed", "Found 0 issues."),
      childAccepted(9, "wake-1", "child-1", "Child finished: Found 0 issues."),
      runStarted(10, "r2", ["wake-1"]),
      assistantMessage(11, "r2", "a2", "The audit found 0 issues."),
      runFinished(12, "r2"),
    ]);

    expect(projected.undecodable).toEqual([]);
    expect(projected.visibleTurnItems.map((r) => `${r.item.type}:${r.sourceItemId}`)).toEqual([
      "user_message:input:u1", "subagent:child:child-1", "assistant_message:a1", "notification:input:wake-1", "assistant_message:a2",
    ]);
    const subagent = projected.visibleTurnItems[1]?.item;
    expect(subagent).toMatchObject({ type: "subagent", runId: "r1", status: "completed", result: "Found 0 issues." });
    expect(subagent?.startedAt).not.toBeNull();
    expect(subagent?.completedAt).not.toBeNull();
  });
});

describe("quiet delegated-task completion notifications and coalescing", () => {
  it("emits a quiet notification (never user_message) for run.started and steered child wakes, suppressing engine user_message echo", () => {
    const projected = projectGoat2Lines(
      "parent-1",
      [
        childReported(1, "child-1", "completed", "Looks good"),
        childAccepted(2, "w1", "child-1", "[child completed] Looks good"),
        runStarted(3, "r2", ["w1"]),
        userMessageEcho(4, "r2", "echo-w1", "w1", "[child completed] Looks good"),
        commandItem(5, "r2", "cmd-mid", "git diff"),
        childReported(6, "child-2", "failed", "ESLint failed"),
        childAccepted(7, "w2", "child-2", "[child failed] ESLint failed", "steer"),
        userMessageEcho(8, "r2", "echo-w2", "w2", "[child failed] ESLint failed"),
        steered(9, "w2", "r2"),
      ],
      { "child-1": cardMeta("Review PR"), "child-2": cardMeta("Lint pass") },
    );

    expect(projected.undecodable).toEqual([]);
    expect(projected.visibleTurnItems.some((r) => r.item.type === "user_message")).toBe(false);
    expect(notifications(projected).map((r) => r.item)).toMatchObject([
      { type: "notification", runId: "r2", outcome: "completed", summary: 'Delegated task "Review PR" finished', source: { kind: "delegated_task", taskIds: ["child-1"], childThreadId: "child-1" } },
      { type: "notification", runId: "r2", outcome: "failed", summary: 'Delegated task "Lint pass" failed', source: { kind: "delegated_task", taskIds: ["child-2"], childThreadId: "child-2" } },
    ]);
  });

  it("formats stopped summary for interrupted child wakes and falls back cleanly for titles", () => {
    const projected = projectGoat2Lines("parent-1", [
      childStarted(1, "child-a", "Inspect schema"),
      childReported(2, "child-a", "interrupted_by_restart", ""),
      childAccepted(3, "w-a", "child-a", "stopped"),
      runStarted(4, "r2", ["w-a"]),
      assistantMessage(5, "r2", "a1", "Noted."),
      childAccepted(6, "w-b", "child-orphan", '[child thread child-orphan "" finished: completed]\ndone', "steer"),
      steered(7, "w-b", "r2"),
    ]);

    expect(projected.undecodable).toEqual([]);
    expect(notifications(projected).map((r) => r.item)).toMatchObject([
      { outcome: "cancelled", summary: 'Delegated task "Inspect schema" stopped', source: { kind: "delegated_task", taskIds: ["child-a"], childThreadId: "child-a" } },
      { outcome: "completed", summary: 'Delegated task "child-orphan" finished', source: { kind: "delegated_task", taskIds: ["child-orphan"], childThreadId: "child-orphan" } },
    ]);
  });

  it("keeps origin.report and remote dispatch child inputs as agent user_message rows with full text", () => {
    const reportText = "<remote_reports>\nThread remote-1 (needs_input): Need confirmation before deploying to staging.\n</remote_reports>";
    const progressText = "<remote_reports>\nThread lane-2 (progress): Built step 1 of 3.\n</remote_reports>";
    const projected = projectGoat2Lines("parent-1", [
      childAccepted(1, "rep-1", "remote-1", reportText),
      runStarted(2, "r1", ["rep-1"]),
      childAccepted(3, "rep-2", "lane-2", progressText, "steer"),
      steered(4, "rep-2", "r1"),
    ]);

    expect(projected.undecodable).toEqual([]);
    expect(notifications(projected)).toHaveLength(0);
    expect(projected.visibleTurnItems.map((r) => r.item)).toMatchObject([
      { type: "user_message", createdBy: "agent", text: reportText, runId: "r1" },
      { type: "user_message", createdBy: "agent", text: progressText, runId: "r1" },
    ]);
  });

  it("coalesces multiple consecutive child wakes in one run.started into a single notification", () => {
    const projected = projectGoat2Lines(
      "parent-1",
      [
        childReported(1, "c-alpha", "completed", "ok"),
        childReported(2, "c-beta", "completed", "ok"),
        childAccepted(3, "w1", "c-alpha", "Alpha done"),
        childAccepted(4, "w2", "c-beta", "Beta done"),
        runStarted(5, "r2", ["w1", "w2"]),
      ],
      { "c-alpha": cardMeta("Alpha"), "c-beta": cardMeta("Beta") },
    );

    expect(projected.undecodable).toEqual([]);
    const list = notifications(projected);
    expect(list).toHaveLength(1);
    expect(list[0]?.item).toMatchObject({
      type: "notification",
      outcome: "completed",
      summary: "2 delegated tasks finished: Alpha, Beta",
      source: { kind: "delegated_task", taskIds: ["c-alpha", "c-beta"] },
    });
    expect((list[0]?.item as { source: Record<string, unknown> }).source.childThreadId).toBeUndefined();
  });

  it("combines coalesced outcomes: failed if any failed, cancelled if all cancelled", () => {
    const cards: ChildCardsById = { c1: cardMeta("One", "codex", "codex", "m"), c2: cardMeta("Two", "codex", "codex", "m") };
    for (const [s1, s2, outcome, summary] of [
      ["completed", "failed", "failed", "2 delegated tasks finished: One, Two"],
      ["interrupted", "unknown", "cancelled", "2 delegated tasks stopped: One, Two"],
    ] as const) {
      const projected = projectGoat2Lines(
        "parent-1",
        [childReported(1, "c1", s1, "a"), childReported(2, "c2", s2, "b"), childAccepted(3, "w1", "c1", "d1"), childAccepted(4, "w2", "c2", "d2"), runStarted(5, "r1", ["w1", "w2"])],
        cards,
      );
      expect(projected.undecodable).toEqual([]);
      expect(notifications(projected)[0]?.item).toMatchObject({ outcome, summary, source: { kind: "delegated_task", taskIds: ["c1", "c2"] } });
    }
  });

  it("handles checkpoint replay with queued and steered child inputs", () => {
    const card = blankCard("parent-1", "user", "Parent", at(1), { botId: null, parent: null, model: "gpt-5", cwd: "/repo" });
    const projected = projectGoat2Lines(
      "parent-1",
      [
        line(5, at(5), {
          type: "checkpoint",
          card,
          fold: {
            activeRunId: "r1",
            activeRunInputIds: [],
            activeRunReachedEngine: true,
            heldInputs: [],
            openRequests: [],
            runningChildIds: [],
            lastRunOutcome: "completed",
            counters: { inputs: 2, runs: 1, items: 0 },
            steeredInputs: [{ inputId: "in-steer", text: '[child thread c-steered "Steered worker" finished: completed]\nSteered child wake', mode: "steer", source: { kind: "child", threadId: "c-steered" } }],
            queuedInputs: [{ inputId: "in-queue", text: '[child thread c-queued "Queued worker" finished: failed]\nQueued child wake', mode: "followup", source: { kind: "child", threadId: "c-queued" } }],
          },
        }),
        runFinished(6, "r1"),
        runStarted(7, "r2", ["in-queue"]),
      ],
      { "c-steered": cardMeta("Steered worker"), "c-queued": cardMeta("Queued worker") },
    );

    expect(projected.undecodable).toEqual([]);
    expect(projected.visibleTurnItems.some((r) => r.item.type === "user_message")).toBe(false);
    expect(projected.visibleTurnItems.map((r) => r.item)).toMatchObject([
      { type: "notification", runId: "r1", outcome: "completed", summary: 'Delegated task "Steered worker" finished', source: { kind: "delegated_task", taskIds: ["c-steered"], childThreadId: "c-steered" } },
      { type: "notification", runId: "r2", outcome: "failed", summary: 'Delegated task "Queued worker" failed', source: { kind: "delegated_task", taskIds: ["c-queued"], childThreadId: "c-queued" } },
    ]);
  });

  it("preserves system_notice for system inputs and user_message for user inputs", () => {
    const projected = projectGoat2Lines("parent-1", [
      userAccepted(1, "u1", "Run the checks"),
      runStarted(2, "r1", ["u1"]),
      runFinished(3, "r1"),
      systemAccepted(4, "s1", "Routine resumed"),
      runStarted(5, "r2", ["s1"]),
    ]);
    expect(projected.undecodable).toEqual([]);
    expect(projected.visibleTurnItems.map((r) => r.item)).toMatchObject([
      { type: "user_message", createdBy: "user", text: "Run the checks" },
      { type: "system_notice", message: "Routine resumed" },
    ]);
  });

  it("feeds v1 deriveTimelineEntriesFromVisibleTurnItems and deriveMessagesTimelineRows cleanly", () => {
    const childCards: ChildCardsById = { "child-1": cardMeta("Review auth", "claude-work", "claudeAgent", "claude-opus-4-6") };
    const baseLines = [
      userAccepted(1, "u1", "Delegate auth review"),
      runStarted(2, "r1", ["u1"]),
      childStarted(3, "child-1", "Inspect auth middleware"),
      assistantMessage(4, "r1", "a1", "Delegated auth review."),
      runFinished(5, "r1"),
    ];
    const fullLines = [
      ...baseLines,
      childReported(6, "child-1", "completed", "Auth middleware is clean."),
      childAccepted(7, "w1", "child-1", "Child finished"),
      runStarted(8, "r2", ["w1"]),
      assistantMessage(9, "r2", "a2", "Auth review completed with no issues."),
      runFinished(10, "r2"),
    ];

    const projected = projectGoat2Thread({ threadId: "parent-1", lines: fullLines, streaming: {}, childCards });
    expect(projected.undecodable).toEqual([]);
    const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] });
    expect(entries.map((entry) => entry.kind)).toEqual(["message", "event", "message", "work", "message"]);
    expect(entries[1]).toMatchObject({
      kind: "event",
      projectedItem: { item: { type: "subagent", origin: "app_owned", childThreadId: "child-1", status: "completed", title: "Review auth", result: "Auth middleware is clean." } },
    });
    expect(entries[3]).toMatchObject({ kind: "work", entry: { itemType: "notification", label: 'Delegated task "Review auth" finished' } });

    const liveProjected = projectGoat2Thread({ threadId: "parent-1", lines: baseLines, streaming: {}, childCards });
    const liveRows = toRows(deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: liveProjected.visibleTurnItems, optimisticMessages: [] }));
    expect(liveRows.some((row) => row.kind === "event" && row.projectedItem.item.type === "subagent")).toBe(true);

    expect(toRows(entries).some((row) => row.kind === "turn-fold" && row.runId === "r1")).toBe(true);

    const expandedRows = toRows(entries, new Set(["r1" as never, "r2" as never]));
    expect(expandedRows.find((row) => row.kind === "event" && row.projectedItem.item.type === "subagent")).toBeDefined();
    const userMessageRows = expandedRows.filter((row) => row.kind === "message" && row.message.role === "user");
    expect(userMessageRows).toHaveLength(1);
    expect(userMessageRows[0]?.kind === "message" ? userMessageRows[0].message.text : "").toBe("Delegate auth review");
    expect(expandedRows.some((row) => row.kind === "work" && row.groupedEntries.some((entry) => entry.itemType === "notification"))).toBe(true);
  });

  it("preserves Web display-time report lookup (report after input.accepted) and restart report-map persistence", () => {
    const reportAfterAccept = projectGoat2Lines("parent-1", [
      childAccepted(1, "w-after", "child-1", "plain follow-up"),
      childReported(2, "child-1", "failed", "boom"),
      runStarted(3, "r1", ["w-after"]),
      userMessageEcho(4, "r1", "echo-w-after", "w-after", "plain follow-up"),
    ]);
    expect(reportAfterAccept.undecodable).toEqual([]);
    expect(reportAfterAccept.visibleTurnItems.some((r) => r.item.type === "user_message")).toBe(false);
    expect(notifications(reportAfterAccept)[0]?.item).toMatchObject({ outcome: "failed", summary: 'Delegated task "Subagent" failed' });

    const afterRestart = projectGoat2Lines("parent-1", [
      childStarted(1, "child-1", "round 1"),
      childReported(2, "child-1", "completed", "ok"),
      childStarted(3, "child-1", "round 2"),
      childAccepted(4, "w-2", "child-1", "plain text after restart"),
      runStarted(5, "r2", ["w-2"]),
    ]);
    expect(afterRestart.undecodable).toEqual([]);
    expect(notifications(afterRestart)[0]?.item).toMatchObject({ outcome: "completed", summary: 'Delegated task "round 2" finished' });
  });
});
