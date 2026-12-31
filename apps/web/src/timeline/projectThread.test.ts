import { describe, expect, it } from "vitest";
import { blankCard, line, item } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { HANDOFF_NO_PROVIDER_THREAD, composeGoat2History, createDecodeCache, projectGoat2Lines, withStreaming } from "./projectThread.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { createForkHistoryProjection } from "./forkHistoryProjection.ts";
import { deriveTimelineEntriesFromVisibleTurnItems, deriveTimelineEntriesFromVisibleTurnItemsWithState } from "../session-logic.ts";
import { deriveMessagesTimelineRows, deriveMessagesTimelineRowsWithState } from "../components/chat/MessagesTimeline.logic.ts";
import { deriveRevertTurnCountByUserMessageId } from "../sessionRevert.ts";
import { deriveTurnDiffSummaries, toTimelineTurnDiffSummaries } from "./turnDiffSummaries.ts";

const T = "2026-11-28T01:00:00.000Z";
const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();
const accepted = (seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, clientRequestId: "c-" + id });
const sysInput = (seq: number, inputId: string, text: string, clientRequestId: string, mode: "followup" | "steer" = "followup"): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId, from: { kind: "system" }, mode, text, clientRequestId });
const started = (seq: number, runId: string, inputIds: string[]): LogLine =>
  line(seq, at(seq), { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
const finished = (seq: number, runId: string, outcome: "completed" | "interrupted" | "failed" = "completed", reason?: string): LogLine =>
  line(seq, at(seq), { type: "run.finished", runId, outcome, ...(reason ? { reason } : {}) } as never);
const completed = (seq: number, runId: string, id: string, body: Record<string, unknown>, extra?: Record<string, unknown>): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: { ...item("t", runId, id, at(seq), body as never), ...extra } as never });
const answer = (seq: number, runId: string, id: string, text: string, phase?: "commentary" | "final_answer"): LogLine =>
  completed(seq, runId, id, { type: "assistant_message", messageId: "m-" + id, text, streaming: false, ...(phase ? { phase } : {}) });
const command = (seq: number, runId: string, id: string, input: string): LogLine =>
  completed(seq, runId, id, { type: "command_execution", input, exitCode: 0, output: "ok" });
const userEcho = (seq: number, runId: string, id: string, messageId: string, text: string, extra?: Record<string, unknown>): LogLine =>
  completed(seq, runId, id, { type: "user_message", createdBy: "user", creationSource: "web", messageId, inputIntent: "steer", text, attachments: [], ...extra });
const delivered = (seq: number, inputId: string, runId: string, as: "steer" | "followup" = "steer"): LogLine =>
  line(seq, at(seq), { type: "input.delivered", inputId, runId, as, outcome: "accepted" });
const reqOpened = (seq: number, requestId: string, runId: string | null, extra: Record<string, unknown>): LogLine =>
  line(seq, at(seq), { type: "request.opened", requestId, runId, itemId: null, ...extra } as never);
const reqResolved = (seq: number, requestId: string, extra: Record<string, unknown>): LogLine =>
  line(seq, at(seq), { type: "request.resolved", requestId, ...extra } as never);
const notified = (seq: number, runId: string | null, kind: "ack" | "result" | "notice", text: string, source?: string, extra?: Record<string, unknown>): LogLine =>
  line(seq, at(seq), { type: "user.notified", runId, kind, text, ...(source ? { source } : {}), ...extra } as never);
const makeFold = (overrides: Record<string, unknown> = {}) => ({
  activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], openRequests: [],
  runningChildIds: [], lastRunOutcome: null, counters: { inputs: 1, runs: 0, items: 0 }, queuedInputs: [], ...overrides,
});

const project = (lines: LogLine[], streaming: Record<string, string> = {}) => projectGoat2Thread({ threadId: "t", lines, streaming });
const projectBot = (lines: LogLine[], streaming: Record<string, string> = {}) => projectGoat2Thread({ threadId: "t", lines, streaming, isBotThread: true });
const run1 = (prompt: string, ...rest: LogLine[]): LogLine[] => [accepted(1, "i1", prompt), started(2, "r1", ["i1"]), ...rest];
const kinds = (p: ReturnType<typeof project>) => p.visibleTurnItems.map((r) => r.item.type + ":" + r.sourceItemId);
const notices = (p: ReturnType<typeof project>) => p.visibleTurnItems.flatMap((r) => (r.item.type === "system_notice" ? [r.item.message] : []));
const assistantTexts = (p: ReturnType<typeof project>) => p.visibleTurnItems.flatMap((r) => (r.item.type === "assistant_message" ? [r.item.text] : []));
const toEntries = (visibleTurnItems: ReturnType<typeof project>["visibleTurnItems"]) =>
  deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems, optimisticMessages: [] });
const toRows = (visibleTurnItems: ReturnType<typeof project>["visibleTurnItems"], extra: Partial<Parameters<typeof deriveMessagesTimelineRows>[0]> = {}) =>
  deriveMessagesTimelineRows({ timelineEntries: toEntries(visibleTurnItems), isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false, ...extra });

describe("fork history projection cache", () => {
  it("reuses inherited rows across child streaming updates and invalidates changed ancestry", () => {
    const cache = createForkHistoryProjection();
    const lines = [accepted(1, "i", "parent"), started(2, "r", ["i"]), answer(3, "r", "a", "answer")];
    const segments = [{ threadId: "parent", epoch: "e", through: 3, lines, contextLines: [] }];
    const inherited = cache.inheritedProjection(segments, true);
    const childLines = [started(1, "child-run", [])];
    const first = cache.childProjection(true, "child", childLines, project(childLines, { live: "one" }), { live: "one" }, undefined);
    const second = cache.childProjection(true, "child", childLines, project(childLines, { live: "two" }), { live: "two" }, undefined);
    expect(second).not.toBe(first);
    expect(cache.inheritedProjection(segments, true)).toBe(inherited);
    expect(cache.inheritedProjection([...segments], true)).not.toBe(inherited);
    expect(cache.inheritedProjection(segments, false)).toBeNull();
  });

  const askedParent = (itemRequestId: string, hostRequestId: string, hostRunId: string | null): LogLine[] => [
    accepted(1, "i", "draft a reply"), started(2, "r", ["i"]),
    answer(3, "r", "draft", "Draft reply: the export fix ships Monday.", "commentary"),
    command(4, "r", "c", "ls"),
    completed(5, "r", "q-item", {
      type: "user_input_request", requestId: itemRequestId,
      questions: [{ id: "review", header: "Draft", question: "Does this draft work?", options: [{ label: "Looks good", description: "Send it" }, { label: "I have edits", description: "Change it" }] }],
    }),
    reqOpened(6, hostRequestId, hostRunId, { itemId: "q-item", kind: "question", summary: "Does this draft work?" }),
    reqResolved(7, hostRequestId, { outcome: "answered", answers: { review: "I have edits" } }),
    answer(8, "r", "final", "Tell me what to change.", "final_answer"), finished(9, "r"),
  ];
  const forkTexts = (lines: LogLine[], withAnswers: boolean) => {
    const cache = createForkHistoryProjection();
    const childLines = [accepted(1, "ci", "in the fork"), started(2, "child-run", ["ci"]), answer(3, "child-run", "ca", "Forked."), finished(4, "child-run")];
    const childProjected = project(childLines);
    const composed = cache.combine(
      cache.inheritedProjection([{ threadId: "parent", epoch: "e", through: 9, lines, contextLines: [] }], true),
      cache.childProjection(true, "child", childLines, childProjected, {}, undefined),
    );
    const projected = cache.project(childProjected, composed, "child");
    return toRows(projected.visibleTurnItems, withAnswers ? { answeredRequestIds: projected.answeredRequestIds } : {})
      .flatMap((row) => (row.kind === "message" && row.message.role === "assistant" ? [row.message.text] : []));
  };

  it("keeps an inherited answered request.ask's draft out of the fork's fold", () => {
    const lines = askedParent("req-ask", "req-ask", null);
    expect(forkTexts(lines, true)).toEqual(["Draft reply: the export fix ships Monday.", "Tell me what to change.", "Forked."]);
    expect(forkTexts(lines, false)).toEqual(["Tell me what to change.", "Forked."]);
  });

  it("matches an inherited answered question by its qualified run and item when the host request id differs", () => {
    expect(forkTexts(askedParent("native-1", "host-1", "r"), true)).toEqual(["Draft reply: the export fix ships Monday.", "Tell me what to change.", "Forked."]);
  });
});

describe("projectGoat2Thread", () => {
  it("keeps colliding source identities separate and preserves their host addresses", () => {
    const mk = (q: string, a: string) => [accepted(1, "same", q), started(2, "run", ["same"]), answer(3, "run", "answer", a), finished(4, "run")];
    const result = composeGoat2History([{ threadId: "parent", lines: mk("parent question", "parent answer") }, { threadId: "child", lines: mk("child question", "child answer") }]);
    const answers = result.visibleTurnItems.filter((row) => row.item.type === "assistant_message");
    expect(answers).toHaveLength(2);
    expect(answers[0]!.item.id).not.toBe(answers[1]!.item.id);
    expect(answers[0]!.item.runId).not.toBe(answers[1]!.item.runId);
    expect(result.addresses.get(answers[0]!.sourceItemId)).toEqual({ sourceThreadId: "parent", originalItemId: "answer", originalRunId: "run" });
    expect(result.addresses.get(answers[1]!.sourceItemId)).toEqual({ sourceThreadId: "child", originalItemId: "answer", originalRunId: "run" });
  });

  it("uses a segment's earlier context to project a turn split across pages", () => {
    const result = composeGoat2History([{ threadId: "parent", contextLines: [accepted(1, "input", "question"), started(2, "run", ["input"])], lines: [answer(3, "run", "answer", "answer"), finished(4, "run")] }]);
    expect(result.visibleTurnItems.map((row) => row.item.type)).toEqual(["user_message", "assistant_message"]);
    expect(result.visibleTurnItems.map((row) => ("text" in row.item ? row.item.text : null))).toEqual(["question", "answer"]);
  });

  it("keeps literal run separators in original host item ids", () => {
    const result = composeGoat2History([{ threadId: "source", lines: [started(1, "run", []), answer(2, "run", "literal@run:part", "answer")] }]);
    expect(result.addresses.get(result.visibleTurnItems[0]!.sourceItemId)).toEqual({ sourceThreadId: "source", originalItemId: "literal@run:part", originalRunId: "run" });
  });

  it("keeps reused item and message identities stable when older pages arrive", () => {
    const newer = [started(3, "r2", []), answer(4, "r2", "same", "new")];
    const both = [started(1, "r1", []), answer(2, "r1", "same", "old"), ...newer];
    const findNew = (lines: LogLine[]) => {
      const res = composeGoat2History([{ threadId: "source", lines }]);
      return { res, row: res.visibleTurnItems.find((row) => row.item.type === "assistant_message" && row.item.text === "new")! };
    };
    const first = findNew(newer);
    const second = findNew(both);
    expect(second.row.sourceItemId).toBe(first.row.sourceItemId);
    expect(second.row.item.type === "assistant_message" && first.row.item.type === "assistant_message" && second.row.item.messageId).toBe(
      first.row.item.type === "assistant_message" && first.row.item.messageId,
    );
    expect(second.res.addresses.get(second.row.sourceItemId)).toEqual({ sourceThreadId: "source", originalItemId: "same", originalRunId: "r2" });
  });

  it("excludes inherited user messages from the child's rollback scope", () => {
    const result = composeGoat2History([
      { threadId: "parent", inherited: true, lines: [accepted(1, "i", "parent question"), started(2, "r", ["i"])] },
      { threadId: "child", lines: [accepted(1, "i", "child question"), started(2, "r", ["i"])] },
    ]);
    const targets = deriveRevertTurnCountByUserMessageId({ timelineEntries: toEntries(result.visibleTurnItems), checkpoints: [], threadStartCheckpointAvailable: true });
    const messages = result.visibleTurnItems.filter((row) => row.item.type === "user_message");
    expect(messages[0]!.visibility).toBe("inherited");
    if (messages[0]!.item.type !== "user_message" || messages[1]!.item.type !== "user_message") throw new Error("expected user messages");
    expect(targets.has(messages[0]!.item.messageId)).toBe(false);
    expect(targets.get(messages[1]!.item.messageId)).toBe(0);
  });

  it("projects a queued input delivered across a checkpoint and page boundary", () => {
    const card = blankCard("parent", "user", "parent", at(1), { botId: null, parent: null, model: "m", cwd: "/repo" });
    const checkpoint = line(1, at(1), {
      type: "checkpoint",
      card,
      fold: makeFold({ queuedInputs: [{ inputId: "queued", text: "queued question", mode: "followup", source: { kind: "user" } }] }),
    } as never);
    const result = composeGoat2History([{ threadId: "parent", contextLines: [checkpoint, started(2, "run", []), delivered(3, "queued", "run")], lines: [answer(4, "run", "a", "answer"), finished(5, "run")] }]);
    expect(result.visibleTurnItems.map((row) => ("text" in row.item ? row.item.text : null))).toEqual(["queued question", "answer"]);
  });

  it("projects a provider switch's handoff item for v1's lifecycle row", () => {
    const handoff = (id: string, extra: Record<string, unknown>) =>
      completed(3, "r2", id, {
        type: "handoff", contextHandoffId: "ch-" + id, fromProviderInstanceIds: ["codex"], toProviderInstanceId: "claudeAgent",
        toModel: "claude-opus-5-5", strategy: "full_thread_summary", summary: "Context so far", ...extra,
      });
    const [s, f] = [started(1, "r2", []), finished(9, "r2")];
    const ready = project([s, handoff("h1", { handoffStatus: "ready", coveredRunOrdinals: { from: 1, to: 3 } }), f]);
    expect(ready.undecodable).toEqual([]);
    expect(ready.visibleTurnItems.map((r) => r.item)).toEqual([expect.objectContaining({
      type: "handoff", status: "completed", title: "handed off 3 turns", fromProviderInstanceIds: ["codex"],
      toProviderInstanceId: "claudeAgent", toModel: "claude-opus-5-5", fromProviderThreadIds: [], toProviderThreadId: HANDOFF_NO_PROVIDER_THREAD, summary: "Context so far",
    })]);
    expect(toRows(ready.visibleTurnItems).some((r) => r.kind === "event" && r.projectedItem.item.type === "handoff")).toBe(true);
    expect(project([s, handoff("h2", { handoffStatus: "ready", coveredRunOrdinals: { from: 2, to: 2 } })]).visibleTurnItems[0]?.item).toMatchObject({ title: "handed off 1 turn" });
    const pending = project([s, handoff("h3", { handoffStatus: "pending", strategy: "manual_context" })]);
    expect(pending.undecodable).toEqual([]);
    expect(pending.visibleTurnItems[0]?.item).toMatchObject({ status: "running", title: null });
    expect(project([s, handoff("h4", { handoffStatus: "failed" })]).visibleTurnItems[0]?.item).toMatchObject({ status: "failed" });
  });

  it("preserves attachment metadata for image, file, future type and missing blob", () => {
    const attachments = [
      { type: "image", id: "i", name: "a.png", mimeType: "image/png", sizeBytes: 10 },
      { type: "file", id: "f", name: "a.txt", mimeType: "text/plain", sizeBytes: 5 },
      { type: "future", id: "u", name: "future", mimeType: "application/octet-stream", sizeBytes: 0 },
    ];
    const p = project([line(1, at(1), { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "hello", clientRequestId: "c", attachments }), started(2, "r1", ["i1"])]);
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems[0]?.item).toMatchObject({ type: "user_message", attachments });
  });

  it("skips a future item and a screen cell, as v1 shows no row for either", () => {
    const p = project([
      started(1, "r1", []),
      completed(2, "r1", "new", { type: "reasoning", text: "", streaming: false }, { type: "future_item", title: "Future action" }),
      completed(3, "r1", "cell-1", { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 5, images: [] }),
    ]);
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems).toEqual([]);
  });

  it("keeps one quiet line per ask: waiting, then the answer; a runless ask too", () => {
    const decision = (seq: number, id: string, runId: string | null, summary: string) =>
      reqOpened(seq, id, runId, { kind: "decision", summary, options: [{ id: "merge", label: "Merge", consequence: "Lands now" }] });
    const lines = [accepted(1, "i1", "go"), started(2, "r1", ["i1"]), decision(3, "rq1", "r1", "Merge PR #7712?\nmore"), decision(4, "rq2", null, "Tag the release?")];
    expect(notices(project(lines))).toEqual(["Asked: Merge PR #7712? · waiting", "Asked: Tag the release? · waiting"]);
    const p = project([...lines, reqResolved(5, "rq1", { outcome: "decided", optionId: "merge" }), reqResolved(6, "rq2", { outcome: "cancel" })]);
    expect(p.undecodable).toEqual([]);
    expect(notices(p)).toEqual(["Asked: Merge PR #7712? · Answered: Merge", "Asked: Tag the release? · Dismissed"]);
  });

  it("projects quiet one-line status rows for secret and handoff requests without leaking values", () => {
    const openedLines = run1(
      "deploy",
      reqOpened(3, "sec-1", "r1", { kind: "secret", summary: "Need deploy token", secret: { kind: "secret", label: "Deploy API Token", reason: "Authenticates release" } }),
      reqOpened(4, "ho-1", "r1", { kind: "handoff", summary: "Complete sign-in", handoff: { target: { kind: "browser", tabId: "tab-1" }, title: "Finish sign-in in staging", location: "The agent's browser tab" } }),
    );
    expect(notices(project(openedLines))).toEqual(["Secret requested: Deploy API Token · waiting", "Handoff: Finish sign-in in staging · waiting"]);
    const saved = project([...openedLines, reqResolved(5, "sec-1", { outcome: "saved", text: "DO-NOT-LEAK-SECRET-VALUE", answers: { secret: "DO-NOT-LEAK-SECRET-VALUE" } }), reqResolved(6, "ho-1", { outcome: "accept" })]);
    expect(saved.undecodable).toEqual([]);
    expect(notices(saved)).toEqual(["Secret requested: Deploy API Token · saved", "Handoff: Finish sign-in in staging · completed"]);
    expect(JSON.stringify(notices(saved))).not.toContain("DO-NOT-LEAK-SECRET-VALUE");
    expect(notices(project([...openedLines, reqResolved(5, "sec-1", { outcome: "cancel" }), reqResolved(6, "ho-1", { outcome: "cancel" })]))).toEqual(["Secret requested: Deploy API Token · cancelled", "Handoff: Finish sign-in in staging · cancelled"]);
  });

  it("decodes user, tool and assistant items with v1's schema", () => {
    const p = project(run1("hello", command(3, "r1", "c1", "ls"), answer(4, "r1", "a1", "done"), finished(5, "r1")));
    expect(p.undecodable).toEqual([]);
    expect(kinds(p)).toEqual(["user_message:input:i1", "command_execution:c1", "assistant_message:a1"]);
    expect(typeof p.visibleTurnItems[1]!.item.updatedAt).toBe("object");
    expect(p.visibleTurnItems.map((r) => r.position)).toEqual([0, 1, 2]);
    expect(p.runs).toEqual([{ runId: "r1", startedAt: at(2), finishedAt: at(5), outcome: "completed" }]);
    expect(p.activeRunId).toBeNull();
  });

  it("keeps queued inputs out, never shows a cancelled one, shows a delivered one once", () => {
    const p = project([
      started(1, "r1", []), accepted(2, "q1", "queued"), accepted(3, "q2", "cancel me"), accepted(4, "s1", "steer"),
      line(5, at(5), { type: "input.changed", inputId: "q2", cancelled: true }),
      delivered(6, "s1", "r1"),
      userEcho(7, "r1", "echo", "s1", "steer"),
    ]);
    expect(p.undecodable).toEqual([]);
    expect(kinds(p)).toEqual(["user_message:input:s1"]);
    expect(p.visibleTurnItems[0]!.item).toMatchObject({ type: "user_message", inputIntent: "steer", runId: "r1" });
    expect(p.activeRunId).toBe("r1");
  });

  it("keeps scheduled firings queued behind a running turn out of the timeline until their own run starts (P0 phone queued)", () => {
    const busy = [accepted(1, "i1", "long task"), started(2, "r1", ["i1"]), sysInput(3, "f1", "Inbox check 1", "fire-1"), sysInput(4, "f2", "Inbox check 2", "fire-2"), sysInput(5, "f3", "Inbox check 3", "fire-3")];
    expect(kinds(project(busy))).toEqual(["user_message:input:i1"]);
    const p = project([...busy, finished(6, "r1"), started(7, "r2", ["f1"])]);
    expect(p.undecodable).toEqual([]);
    expect(kinds(p)).toEqual(["user_message:input:i1", "system_notice:input:f1"]);
  });

  it("shows a system input (engine continuation) as a quiet system notice, never as a person's message", () => {
    const p = project([sysInput(1, "k1", "Continue: the background task finished.", "continuation:k1"), started(2, "r1", ["k1"])]);
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems.map((r) => r.item)).toMatchObject([{ type: "system_notice", message: "Continue: the background task finished.", runId: "r1" }]);
  });

  it("shows a pull request watch update as one message row for PrWatchEventRow, never a raw notice", () => {
    const text = "Pull request #4833 (https://github.com/goat-si/goat/pull/4833) was merged, so GOAT stopped watching it.";
    const p = project([sysInput(1, "w1", text, "pr-watch:terminal:w1"), started(2, "r1", ["w1"])]);
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems.map((r) => r.item)).toMatchObject([{ type: "user_message", createdBy: "system", text, runId: "r1" }]);
    expect(p.visibleTurnItems.some((r) => r.item.type === "system_notice")).toBe(false);
  });

  it("keeps the engine's echo of a pull request watch update GOAT's own (createdBy system)", () => {
    const text = "Pull request #4833 (https://github.com/goat-si/goat/pull/4833) was merged, so GOAT stopped watching it.";
    for (const clientRequestId of ["pr-watch:terminal:w1", ""]) {
      const p = project([sysInput(1, "w1", text, clientRequestId, "steer"), started(2, "r1", []), userEcho(3, "r1", "echo-w1", "w1", text, { creationSource: "provider" })]);
      expect(p.undecodable).toEqual([]);
      expect(p.visibleTurnItems.filter((r) => r.item.type === "user_message").map((r) => r.item)).toMatchObject([{ createdBy: "system", text }]);
    }
  });

  it("knows inputs accepted before the replay's checkpoint from its fold (the default load path)", () => {
    const card = blankCard("t", "user", "t", at(4), { botId: null, parent: null, model: "m", cwd: "~" });
    const fold = makeFold({
      lastRunOutcome: "completed",
      counters: { inputs: 2, runs: 1, items: 1 },
      queuedInputs: [{ inputId: "i2", text: "follow-up typed during run 1", mode: "followup", source: { kind: "user" } }],
    });
    const p = project([line(5, at(5), { type: "checkpoint", card, fold } as never), started(6, "r2", ["i2"]), answer(7, "r2", "a2", "second answer")]);
    expect(p.undecodable).toEqual([]);
    expect(kinds(p)).toEqual(["user_message:input:i2", "assistant_message:a2"]);
  });

  it("shows a person's message once when the engine's echo comes before the delivery", () => {
    const p = project([accepted(1, "s1", "steer"), started(2, "r1", []), userEcho(3, "r1", "echo", "s1", "steer"), delivered(4, "s1", "r1")]);
    expect(kinds(p)).toEqual(["user_message:echo"]);
  });

  it("keeps a streamed answer's message id when it completes, so its row keeps its key", () => {
    const head = [accepted(1, "i1", "hi"), started(2, "r1", ["i1"])];
    const streamed = project(head, { a1: "par" });
    const done = project([...head, completed(3, "r1", "a1", { type: "assistant_message", messageId: "a1", text: "partial", streaming: false })]);
    const id = (p: ReturnType<typeof project>) => (p.visibleTurnItems.at(-1)!.item as { messageId: string }).messageId;
    expect(id(streamed)).toBe(id(done));
  });

  it("ends an interrupted run with v1's 'Run interrupted' item and the host's reason (owner demo: host killed mid-run)", () => {
    const reason = "The host restarted before the run finished.";
    const p = project([accepted(1, "i1", "hello"), started(2, "r1", ["i1"]), answer(3, "r1", "a1", "First line of the answer."), finished(4, "r1", "interrupted", reason)]);
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems.at(-1)!.item).toMatchObject({ type: "run_interrupt_result", message: reason, runId: "r1" });
    expect(p.activeRunId).toBeNull();
    const rows = toRows(p.visibleTurnItems, { latestRun: { runId: "r1" as never, status: "interrupted", startedAt: at(2), completedAt: at(4) } });
    expect(rows.some((r) => r.kind === "working")).toBe(false);
    expect(rows.some((r) => r.kind === "event" && r.projectedItem.item.type === "run_interrupt_result")).toBe(true);
  });

  it("draws the changed files of a run that ended before any assistant text on its run-end row", () => {
    const rowsFor = (ending: LogLine[], outcome: "interrupted" | "failed") => {
      const p = project(run1("edit it", completed(3, "r1", "e-r1", { type: "file_change", fileName: "a.txt", status: "completed", additions: 1, deletions: 0 }), ...ending, finished(9, "r1", outcome)));
      const hostTurns = [{ turn: 0, runId: null, status: "ready", capturedAt: at(1) }, { turn: 1, runId: "r1", status: "ready", capturedAt: at(9), files: { count: 1, additions: 1, deletions: 0 } }] as never;
      return toRows(p.visibleTurnItems, {
        latestRun: { runId: "r1" as never, status: outcome, startedAt: at(2), completedAt: at(9) },
        turnDiffSummaries: toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(p.visibleTurnItems, p.runs, undefined, hostTurns)),
      });
    };
    const runEndCard = (rows: ReturnType<typeof rowsFor>) => rows.flatMap((r) => (r.kind === "event" && r.turnDiffSummary ? [r.turnDiffSummary.runId] : []));
    const stopped = rowsFor([], "interrupted");
    expect(runEndCard(stopped)).toEqual(["r1"]);
    expect(stopped.find((r) => r.kind === "event" && r.turnDiffSummary)).toMatchObject({ projectedItem: { item: { type: "run_interrupt_result" } } });
    expect(rowsFor([], "failed").flatMap((r) => (r.kind === "work" && r.turnDiffSummary ? [r.turnDiffSummary.runId] : []))).toEqual(["r1"]);
    const answered = rowsFor([answer(4, "r1", "a1", "Partly done.")], "interrupted");
    expect(runEndCard(answered)).toEqual([]);
    expect(answered.flatMap((r) => (r.kind === "message" && r.assistantTurnDiffSummary ? [r.message.id] : []))).toEqual(["m-a1"]);
  });

  it("ends a failed run with an error item carrying the reason, unless the engine already reported one", () => {
    const failed = (extra: LogLine[]) => project([accepted(1, "i1", "hi"), started(2, "r1", ["i1"]), ...extra, finished(9, "r1", "failed", "Codex exited (code 1).")]);
    expect(failed([]).visibleTurnItems.at(-1)!.item).toMatchObject({ type: "error", status: "failed", failure: { class: "unknown", message: "Codex exited (code 1)." } });
    const engineError = completed(3, "r1", "e1", { type: "error", failure: { class: "provider_error", message: "Rate limited", code: null, retryable: true } });
    expect(failed([engineError]).visibleTurnItems.filter((r) => r.item.type === "error").map((r) => r.sourceItemId)).toEqual(["e1"]);
    const reason = "This AI account cannot receive Google Workspace data. Choose another provider for this chat.";
    const kept = project(run1("hello", reqOpened(3, "resend:r1", "r1", { kind: "resend", summary: "The engine could not start. Retry or drop?", context: reason }), finished(4, "r1", "failed", reason)));
    expect(notices(kept).join(" ")).toContain("Google Workspace");
    expect(notices(kept).join(" ")).not.toContain("engine");
    expect(kept.visibleTurnItems.some((r) => r.item.type === "error")).toBe(false);
  });

  it("groups a late item under its origin run, after that run's items", () => {
    const p = project([
      accepted(1, "i1", "one"), started(2, "r1", ["i1"]), command(3, "r1", "c1", "ls"), finished(4, "r1"),
      accepted(5, "i2", "two"), started(6, "r2", ["i2"]), answer(7, "r2", "a2", "second"),
      command(8, "r1", "late", "late subagent result"),
    ]);
    expect(kinds(p)).toEqual(["user_message:input:i1", "command_execution:c1", "command_execution:late", "user_message:input:i2", "assistant_message:a2"]);
  });

  it("puts streaming text last as an in-progress assistant message of the active run", () => {
    const p = project([accepted(1, "i1", "hi"), started(2, "r1", ["i1"])], { s1: "partial" });
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems.at(-1)!.item).toMatchObject({ type: "assistant_message", text: "partial", streaming: true, status: "running", runId: "r1" });
    expect(p.activeRunStartedAt).toBe(at(2));
  });

  it("draws each stream kind as v1's in-progress item; command output and unknown are not drawn", () => {
    const p = projectGoat2Thread({
      threadId: "t",
      lines: [accepted(1, "i1", "hi"), started(2, "r1", ["i1"])],
      streaming: { a: "answer", r: "thinking", s: "summary", pl: "# plan", c: "$ ls", u: "?" },
      streamKinds: { r: "reasoning_text", s: "reasoning_summary_text", pl: "plan_text", c: "command_output", u: "unknown" },
    });
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems.slice(1).map((r) => r.item)).toMatchObject([
      { type: "assistant_message", text: "answer", streaming: true, runId: "r1" },
      { type: "reasoning", text: "thinking", streaming: true },
      { type: "reasoning", text: "summary", streaming: true },
      { type: "proposed_plan", markdown: "# plan", streaming: true },
    ]);
  });

  it("feeds v1's own timeline logic: user row, a work group with the command, the answer", () => {
    const p = project([accepted(1, "i1", "hello"), started(2, "r1", ["i1"]), command(3, "r1", "c1", "ls -la"), answer(4, "r1", "a1", "done"), finished(5, "r1")]);
    expect(toEntries(p.visibleTurnItems).map((e) => e.kind)).toEqual(["message", "work", "message"]);
    const shape = toRows(p.visibleTurnItems).map((r) => r.kind);
    expect(shape).toContain("message");
    expect(shape.some((k) => k === "work" || k === "turn-fold")).toBe(true);
  });

  it("shows a failed workspace preparation as v1's preparation error; only the latest failure retries, a replaced one is cancelled and hidden (P5-W, host lines)", () => {
    const prep = (seq: number, runId: string, canRetry: boolean, itemRunId: string | null = runId): LogLine =>
      completed(seq, runId, "prep-" + seq, { type: "workspace_preparation", error: "Git made no progress for 2m 0s.", canRetry, log: "Fetching dev from its remote." }, { runId: itemRunId, status: "failed" });
    const workspace = (seq: number, preparation: string): LogLine =>
      line(seq, at(seq), { type: "thread.changed", workspace: { mode: "worktree", root: "/r", worktreePath: null, branch: null, baseRef: "HEAD", managed: true, preparation } } as never);
    const errors = (p: ReturnType<typeof project>) => p.visibleTurnItems.filter((r) => r.item.type === "error").map((r) => [r.sourceItemId, r.item.status]);
    const shownErrors = (p: ReturnType<typeof project>) => toEntries(p.visibleTurnItems).filter((e) => JSON.stringify(e).includes("workspace_preparation_failed")).length;

    const failed = project([prep(1, "prep-a", true)]);
    expect(failed.undecodable).toEqual([]);
    expect(failed.visibleTurnItems[0]?.item).toMatchObject({ type: "error", status: "failed", runId: "prep-a", failure: { class: "unknown", code: "workspace_preparation_failed", message: "Git made no progress for 2m 0s.", retryable: true, log: "Fetching dev from its remote." } });
    expect([...failed.retryablePreparationRunIds]).toEqual(["prep-a"]);
    expect(shownErrors(failed)).toBe(1);

    const retrying = project([prep(1, "prep-a", true), workspace(2, "preparing")]);
    expect(errors(retrying)).toEqual([["prep-1", "cancelled"]]);
    expect([...retrying.retryablePreparationRunIds]).toEqual([]);
    expect(shownErrors(retrying)).toBe(0);

    const again = project([prep(1, "prep-a", true), workspace(2, "preparing"), prep(3, "prep-b", true)]);
    expect(errors(again)).toEqual([["prep-1", "cancelled"], ["prep-3", "failed"]]);
    expect([...again.retryablePreparationRunIds]).toEqual(["prep-b"]);

    expect([...project([prep(1, "prep-a", true), workspace(2, "ready"), started(3, "r1", [])]).retryablePreparationRunIds]).toEqual([]);
    expect(project([prep(1, "prep-a", true), started(2, "r1", [])]).retryablePreparationRunIds.size).toBe(0);
    expect([...project([prep(1, "example", true, null)]).retryablePreparationRunIds]).toEqual(["example"]);
    expect([...project([prep(1, "prep-a", false)]).retryablePreparationRunIds]).toEqual([]);
  });
});

describe("running tool items in v1's timeline (P3-R)", () => {
  it("draws a running command as a v1 running item; its item.completed line replaces it", () => {
    const lines = [accepted(1, "i1", "go"), started(2, "r1", ["i1"])];
    const runningItem = { ...item("t", "r1", "cmd1", at(3), { type: "command_execution", input: "pnpm test" }), status: "running", completedAt: null } as never;
    const p = projectGoat2Thread({ threadId: "t", lines, streaming: {}, running: { cmd1: runningItem } });
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems.find((r) => r.item.id === "cmd1")?.item.status).toBe("running");
    const done = projectGoat2Thread({ threadId: "t", lines: [...lines, command(4, "r1", "cmd1", "pnpm test")], streaming: {}, running: {} });
    expect(done.visibleTurnItems.filter((r) => r.item.id === "cmd1").map((r) => r.item.status)).toEqual(["completed"]);
  });
});

describe("outputMeta (a GOAT MCP call logged as the Codex driver logs it)", () => {
  it("v1's readers get the compact metadata as the output, and the item stays omitted for the inspector", () => {
    const p = project([
      started(1, "r1", []),
      completed(2, "r1", "h1", { type: "dynamic_tool", toolName: "goat.goat_call", input: { path: "html.render" }, outputOmitted: true, outputMeta: { htmlRender: { attachmentId: "page-1", title: "Report", height: 240 } } }),
    ]);
    const tool = p.visibleTurnItems.find((r) => r.item.type === "dynamic_tool")!.item as unknown as { output: unknown; outputOmitted?: boolean };
    expect(tool.output).toEqual({ htmlRender: { attachmentId: "page-1", title: "Report", height: 240 } });
    expect(tool.outputOmitted).toBe(true);
    expect(toEntries(p.visibleTurnItems).some((e) => (e as { kind: string }).kind === "html-render")).toBe(true);
  });
});

describe("item ids an engine reused in later runs (owner P1 2026-11-30)", () => {
  const S = "acp-turn-sess";
  const turn = (seq: number, n: number) => [accepted(seq, "i" + n, "ask " + n), started(seq + 1, "r" + n, ["i" + n]), command(seq + 2, "r" + n, S + "-1:tool:1", "ls " + n), answer(seq + 3, "r" + n, S + "-1:assistant:1", "answer " + n), finished(seq + 4, "r" + n)];
  const lines = [...turn(1, 1), ...turn(10, 2), ...turn(20, 3)];

  it("keeps each run's items in that run, under one id per (run, item); the first run keeps the plain id", () => {
    const p = project(lines);
    expect(p.undecodable).toEqual([]);
    const items = p.visibleTurnItems.map((r) => ({ id: r.sourceItemId, run: r.item.runId, type: r.item.type }));
    expect(items).toEqual([1, 2, 3].flatMap((n) => {
      const suf = n === 1 ? "" : `@run:r${n}`;
      return [{ id: `input:i${n}`, run: `r${n}`, type: "user_message" }, { id: `${S}-1:tool:1${suf}`, run: `r${n}`, type: "command_execution" }, { id: `${S}-1:assistant:1${suf}`, run: `r${n}`, type: "assistant_message" }];
    }));
    expect(new Set(items.map((i) => i.id)).size).toBe(items.length);
  });

  it("v1's timeline shows every run's answer after its own question, none overwritten", () => {
    const p = project(lines);
    const entries = toEntries(p.visibleTurnItems);
    expect(entries.flatMap((e) => (e.kind === "message" ? [(e as unknown as { message: { text: string } }).message.text] : []))).toEqual([
      "ask 1", "answer 1", "ask 2", "answer 2", "ask 3", "answer 3",
    ]);
    const ids = toRows(p.visibleTurnItems).map((row) => (row as { id: string }).id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("a live run streaming a reused id draws it as its own run's row, after the earlier turns", () => {
    const live = [...lines, accepted(30, "i4", "ask 4"), started(31, "r4", ["i4"])];
    const last = project(live, { [S + "-1:assistant:1"]: "answer 4 so far" }).visibleTurnItems.at(-1)!;
    expect(last.sourceItemId).toBe(S + "-1:assistant:1@run:r4");
    expect(last.item).toMatchObject({ type: "assistant_message", runId: "r4", text: "answer 4 so far", streaming: true });
    const done = project([...live, answer(32, "r4", S + "-1:assistant:1", "answer 4")]);
    expect(done.visibleTurnItems.at(-1)!.sourceItemId).toBe(S + "-1:assistant:1@run:r4");
    expect(assistantTexts(done)).toEqual(["answer 1", "answer 2", "answer 3", "answer 4"]);
  });
});

describe("subagent run time (owner 2026-12-01: no fake 1ms)", () => {
  it.each([
    ["drops equal start/end", "a", "2026-12-01T03:49:44.000Z", "2026-12-01T03:49:44.000Z", true],
    ["keeps a real start", "b", "2026-12-01T03:48:54.000Z", "2026-12-01T03:49:44.000Z", false],
  ])("%s", (_label, id, startedAt, completedAt, expectNull) => {
    const sub = {
      ...item("t", "r1", id, completedAt, { type: "subagent", origin: "provider_native", driver: "acp", subagentId: id, providerInstanceId: "acp", childThreadId: null, prompt: "task", result: "ok" } as never),
      status: "completed" as const, startedAt, completedAt, updatedAt: completedAt,
    };
    const projected = project([line(1, completedAt, { type: "item.completed", runId: "r1", engineLocator: null, item: sub } as never)]);
    expect(projected.undecodable).toEqual([]);
    const agent = projected.visibleTurnItems.find(({ item }) => item.type === "subagent")!.item as { startedAt: unknown };
    expect(agent.startedAt === null).toBe(expectNull);
  });
});

describe("decode cache (goat2_ts_web_perf: a new line decodes only what changed)", () => {
  const turns = (n: number): LogLine[] =>
    Array.from({ length: n }, (_, i) => {
      const s = i * 5;
      return [accepted(s + 1, "i" + i, "step " + i), started(s + 2, "r" + i, ["i" + i]), command(s + 3, "r" + i, "c" + i, "pnpm test " + i), answer(s + 4, "r" + i, "a" + i, "answer " + i), finished(s + 5, "r" + i)];
    }).flat();

  it("keeps every unchanged item's decoded object when a line is appended, and projects as without the cache", () => {
    const cache = createDecodeCache();
    const lines = turns(20);
    const before = projectGoat2Lines("t", lines, undefined, cache);
    const next = [...lines, accepted(101, "i-new", "one more"), started(102, "r-new", ["i-new"]), answer(103, "r-new", "a-new", "new answer")];
    const after = projectGoat2Lines("t", next, undefined, cache);
    expect(after.visibleTurnItems).toEqual(projectGoat2Lines("t", next).visibleTurnItems);
    expect(after.visibleTurnItems).toHaveLength(before.visibleTurnItems.length + 2);
    before.visibleTurnItems.forEach((row, i) => expect(after.visibleTurnItems[i]).toBe(row));
  });

  it("decodes again an item a later line changed, and moves positions when older lines are prepended", () => {
    const cache = createDecodeCache();
    const lines = [
      ...turns(3),
      accepted(16, "i-ask", "merge?"),
      started(17, "r-ask", ["i-ask"]),
      reqOpened(18, "rq", "r-ask", { kind: "decision", summary: "Merge PR #7712?", options: [{ id: "merge", label: "Merge", consequence: "Lands now" }] }),
    ];
    const waiting = projectGoat2Lines("t", lines, undefined, cache);
    const answered = [...lines, reqResolved(19, "rq", { outcome: "decided", optionId: "merge" })];
    const after = projectGoat2Lines("t", answered, undefined, cache);
    expect(after.visibleTurnItems).toEqual(projectGoat2Lines("t", answered).visibleTurnItems);
    const notice = (p: typeof after) => p.visibleTurnItems.find((r) => r.item.type === "system_notice")!;
    expect((notice(after).item as { message: string }).message).toBe("Asked: Merge PR #7712? · Answered: Merge");
    expect(notice(after)).not.toBe(notice(waiting));
    const tailOnly = projectGoat2Lines("t", turns(6).slice(15), undefined, cache);
    expect(cache.size).toBe(tailOnly.visibleTurnItems.length);
    const paged = projectGoat2Lines("t", turns(6), undefined, cache);
    expect(paged.visibleTurnItems).toEqual(projectGoat2Lines("t", turns(6)).visibleTurnItems);
    expect(paged.visibleTurnItems.map((r) => r.position)).toEqual(paged.visibleTurnItems.map((_, i) => i));
    expect(paged.visibleTurnItems.at(-1)!.item).toBe(tailOnly.visibleTurnItems.at(-1)!.item);
  });
});

describe("bot user.notified multi-bubble projection and dedup", () => {
  const botRun = (prompt: string, ...rest: LogLine[]): LogLine[] => [accepted(1, "i-1", prompt), started(2, "r-1", ["i-1"]), ...rest];
  const bubbles = (lines: LogLine[], streaming: Record<string, string> = {}) =>
    projectBot(lines, streaming).visibleTurnItems.flatMap((r) => (r.item.type === "assistant_message" ? [`${r.item.streaming ? "live:" : ""}${r.item.text}`] : []));

  it("keeps the reply's timeline row id when it stops streaming and the run's user.notified mirror arrives (no end-of-reply remount)", () => {
    const head = botRun("Summarize the release");
    const done = completed(3, "r-1", "msg-a", { type: "assistant_message", messageId: "msg-a", text: "All green.", streaming: false });
    const rowIds = (lines: LogLine[], streaming: Record<string, string>) => {
      const p = projectBot(lines, streaming);
      expect(p.undecodable).toEqual([]);
      return toRows(p.visibleTurnItems).flatMap((r) => (r.kind === "message" && r.message.role === "assistant" ? [r.id] : []));
    };
    const streaming = rowIds(head, { "msg-a": "All gr" });
    expect(streaming).toHaveLength(1);
    expect(rowIds([...head, done], {})).toEqual(streaming);
    expect(rowIds([...head, done, notified(4, "r-1", "result", "All green.", "fallback"), finished(5, "r-1")], {})).toEqual(streaming);
  });

  it.each([
    ["projects 2-3 sequential user.notified lines as distinct bubbles", botRun("Draft a reply", notified(3, "r-1", "ack", "Got it, drafting that now.", "session"), notified(4, "r-1", "result", "Here's a short note you can send right away.", "session"), notified(5, "r-1", "result", "Subject: Launch update\n\nAll checks are green and ready.", "session"), finished(6, "r-1")), ["Got it, drafting that now.", "Here's a short note you can send right away.", "Subject: Launch update\n\nAll checks are green and ready."]],
    ["dedupes user.notified against last_answer / assistant_message mirror", botRun("Status?", answer(3, "r-1", "a-1", "  All green   on main.  "), finished(4, "r-1"), notified(5, "r-1", "result", "All green on main.", "session")), ["  All green   on main.  "]],
    ["dedupes session_first ack mirror and final_text suffix mirror while keeping multi-bubbles", botRun("Check tests", answer(3, "r-1", "a-1", "Checking the tests."), command(4, "r-1", "c-1", "pnpm test"), notified(5, "r-1", "ack", "Checking the tests.", "session"), answer(6, "r-1", "a-2", "Checking the tests. All 42 pass."), finished(7, "r-1"), notified(8, "r-1", "result", "All 42 pass.", "session")), ["Checking the tests.", "Checking the tests. All 42 pass."]],
    ["dedupes an assistant_message repeating an earlier user.notified in the same run", botRun("Say hi", notified(3, "r-1", "ack", "First bubble.", "session"), notified(4, "r-1", "result", "Second bubble.", "session"), answer(5, "r-1", "a-1", "Second bubble."), finished(6, "r-1")), ["First bubble.", "Second bubble."]],
    ["never hides a direct reply after an ack", botRun("Check", notified(3, "r-1", "ack", "On it.", "session"), answer(4, "r-1", "a-1", "All checks pass.")), ["On it.", "All checks pass."]],
    ["keeps every result bubble and hides closing chatter", botRun("Deploy", notified(3, "r-1", "result", "Staging passed.", "session"), notified(4, "r-1", "result", "Production is live.", "session"), answer(5, "r-1", "a-1", "Sent."), finished(6, "r-1")), ["Staging passed.", "Production is live."]],
    ["fallback results do not hide later assistant text", botRun("Hi", notified(3, "r-1", "result", "Still working.", "fallback"), answer(4, "r-1", "a-1", "Done: all set.")), ["Still working.", "Done: all set."]],
    ["other runs are unaffected by an earlier session result", [...botRun("Hi", notified(3, "r-1", "result", "Hello!", "session"), finished(4, "r-1")), accepted(5, "i-2", "Next"), started(6, "r-2", ["i-2"]), answer(7, "r-2", "a-2", "Next answer.")], ["Hello!", "Next answer."]],
  ])("%s", (_name, lines, expected) => {
    const projected = projectBot(lines);
    expect(projected.undecodable).toEqual([]);
    expect(assistantTexts(projected)).toEqual(expected);
  });

  it("projects a watchdog or routine notice as a quiet system line, not a bot reply (goat2_p7_host_events S2/S3)", () => {
    const projected = projectBot([
      ...botRun("Ship the release", notified(3, "r-1", "result", "On it.", "session"), finished(4, "r-1")),
      notified(5, null, "notice", "\"Fix CI\" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting.", "watchdog", { stall: { threadId: "t-w", runId: "r-w", lastActivityAt: at(1) } }),
      notified(6, null, "notice", "Missed 9:00 run of Daily PR check (GOAT was off).", "routine"),
    ]);
    expect(assistantTexts(projected)).toEqual(["On it."]);
    expect(notices(projected)).toEqual(["\"Fix CI\" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting.", "Missed 9:00 run of Daily PR check (GOAT was off)."]);
  });

  it("keeps non-bot threads ignoring user.notified lines", () => {
    expect(assistantTexts(project(botRun("Hello", notified(3, "r-1", "ack", "Working on it", "session"), finished(4, "r-1"))))).toEqual([]);
  });

  it("hides turn-closing chatter after a goat_send_to_user result, completed and while it streams", () => {
    const head = botRun("하이", notified(3, "r-1", "result", "안녕하세요! GOAT입니다.", "session"));
    expect(bubbles(head, { "a-9": "전송했" })).toEqual(["안녕하세요! GOAT입니다."]);
    expect(bubbles([...head, answer(5, "r-1", "a-9", "전송했습니다."), finished(6, "r-1")])).toEqual(["안녕하세요! GOAT입니다."]);
  });

  it("keeps a direct reply as one bubble while it streams and after the run_finished mirror", () => {
    const head = botRun("Hello");
    expect(bubbles(head, { "a-1": "Hey" })).toEqual(["live:Hey"]);
    expect(bubbles([...head, answer(3, "r-1", "a-1", "Hey there!"), finished(4, "r-1"), notified(5, "r-1", "result", "Hey there!", "session")])).toEqual(["Hey there!"]);
  });

  it("shows replies to a message steered in after the result", () => {
    const head = botRun("하이", notified(3, "r-1", "result", "안녕하세요!", "session"), answer(4, "r-1", "a-1", "전송했습니다."), accepted(5, "i-2", "날씨 어때?"), delivered(6, "i-2", "r-1"));
    expect(bubbles(head, { "a-2": "맑아" })).toEqual(["안녕하세요!", "live:맑아"]);
    expect(bubbles([...head, answer(7, "r-1", "a-2", "맑아요.")])).toEqual(["안녕하세요!", "맑아요."]);
  });

  it("keeps the reply to a message steered in before the first result until that message has its own result", () => {
    const head = botRun("Check the deploy", accepted(3, "i-2", "Also the docs"), delivered(4, "i-2", "r-1"), notified(5, "r-1", "result", "Deploy is green.", "session"));
    expect(bubbles(head, { "a-2": "Docs are" })).toEqual(["Deploy is green.", "live:Docs are"]);
    const answered = [...head, answer(6, "r-1", "a-2", "Docs are updated.")];
    expect(bubbles(answered)).toEqual(["Deploy is green.", "Docs are updated."]);
    expect(bubbles([...answered, notified(7, "r-1", "result", "Both done.", "session"), answer(8, "r-1", "a-3", "Sent.")])).toEqual(["Deploy is green.", "Docs are updated.", "Both done."]);
  });
});

describe("bot placeholder answers (Codex NO_REPLY / No response.)", () => {
  it("never shows a whole-reply placeholder as a bot bubble, and keeps an answer that only mentions one", () => {
    const lines = [
      accepted(1, "i-1", "what's next?"), started(2, "r-1", ["i-1"]),
      answer(3, "r-1", "a-1", "NO_REPLY"), answer(4, "r-1", "a-2", "No response."), answer(5, "r-1", "a-3", "(no response)"),
      answer(6, "r-1", "a-4", "No response from the staging server yet."),
      notified(7, "r-1", "result", "No response.", "session"),
      finished(8, "r-1"),
    ];
    expect(assistantTexts(projectBot(lines))).toEqual(["No response from the staging server yet."]);
    expect(assistantTexts(project(lines))).toContain("No response.");
  });

  it("suppresses streaming NO_REPLY prefixes on bot threads and releases immediately on divergence", () => {
    const baseLines = [accepted(1, "i-1", "ping"), started(2, "r-1", ["i-1"])];
    for (const prefix of ["N", "NO", "NO_", "NO_REPLY", "  \nNO_REPLY", "No response.", "[SILENT] reason"]) {
      expect(assistantTexts(projectBot(baseLines, { "a-1": prefix })), prefix).toEqual([]);
    }
    expect(assistantTexts(projectBot(baseLines, { "a-1": "NO_PROBLEM!" }))).toEqual(["NO_PROBLEM!"]);
    expect(assistantTexts(projectBot(baseLines, { "a-1": "NO_REPLY: actually..." }))).toEqual(["NO_REPLY: actually..."]);
    expect(assistantTexts(project(baseLines, { "a-1": "NO_REPLY" }))).toEqual(["NO_REPLY"]);
  });
});

it("does not scan an expanded command group on assistant-only text deltas", () => {
  const lines = [accepted(1, "input", "check"), started(2, "r", ["input"]), ...Array.from({ length: 1000 }, (_, i) => command(i + 3, "r", "cmd-" + i, "check " + i))];
  const base = projectGoat2Lines("t", lines);
  const stream = (text: string) => ({ visibleTurnItems: withStreaming(base, { threadId: "t", streaming: { live: text } }).visibleTurnItems, optimisticMessages: [] });
  let timeline = deriveTimelineEntriesFromVisibleTurnItemsWithState(stream("Starting"));
  const input = { timelineEntries: timeline.entries, isWorking: true, turnDiffSummaries: [], supportsConversationRollback: false };
  const toggle = deriveMessagesTimelineRows(input).find((row) => row.kind === "work-toggle");
  if (!toggle) throw new Error("Expected a collapsed group");
  const expanded = { ...input, expandedWorkGroupIds: new Set([toggle.groupId]) };
  let projection = deriveMessagesTimelineRowsWithState(expanded);
  const work = projection.rows.find((row) => row.kind === "work");
  if (!work) throw new Error("Expected the expanded work row");
  expect(work.groupedEntries).toHaveLength(1000);
  let visits = 0;
  const observed = {
    ...work,
    groupedEntries: new Proxy(work.groupedEntries, {
      get(target, key, receiver) {
        if (typeof key === "string" && /^\d+$/.test(key)) visits++;
        return Reflect.get(target, key, receiver);
      },
    }),
  };
  projection = { ...projection, rows: projection.rows.map((row) => (row === work ? observed : row)) };
  for (let i = 0; i < 10; i++) {
    const text = "Starting " + i;
    timeline = deriveTimelineEntriesFromVisibleTurnItemsWithState(stream(text), timeline);
    projection = deriveMessagesTimelineRowsWithState({ ...expanded, timelineEntries: timeline.entries }, projection);
    expect(projection.rows.find((row) => row.kind === "work")).toBe(observed);
    expect(projection.rows.some((row) => row.kind === "message" && row.message.text === text)).toBe(true);
  }
  expect(visits).toBe(0);
  expect(projection.rows).toEqual(deriveMessagesTimelineRows(projection.input));
});

it("keeps mixed reasoning and assistant updates equivalent to a full projection", () => {
  const base = projectGoat2Lines("t", [started(1, "r", [])]);
  const stream = (text: string) => ({
    visibleTurnItems: withStreaming(base, { threadId: "t", streaming: { thought: "Thinking " + text, live: "Answer " + text }, streamKinds: { thought: "reasoning_text" } }).visibleTurnItems,
    optimisticMessages: [],
  });
  const first = deriveTimelineEntriesFromVisibleTurnItemsWithState(stream("one"));
  const input = { timelineEntries: first.entries, isWorking: true, turnDiffSummaries: [], supportsConversationRollback: false };
  const previous = deriveMessagesTimelineRowsWithState(input);
  const second = deriveTimelineEntriesFromVisibleTurnItemsWithState(stream("two"), first);
  const next = deriveMessagesTimelineRowsWithState({ ...input, timelineEntries: second.entries }, previous);
  expect(second.entries.some((entry) => entry.kind === "work" && entry.entry.detail === "Thinking two")).toBe(true);
  expect(next.rows).toEqual(deriveMessagesTimelineRows(next.input));
  const completedTurn = project([started(1, "r", []), answer(2, "r", "live", "Done"), finished(3, "r")]);
  const final = { ...input, timelineEntries: toEntries(completedTurn.visibleTurnItems), isWorking: false };
  expect(deriveMessagesTimelineRowsWithState(final, next).rows).toEqual(deriveMessagesTimelineRows(final));
});

it.each([
  [true, { outcome: "decided", optionId: "new" }],
  [false, { outcome: "decided", optionId: "new" }],
  [false, { outcome: "answered", text: "Newest first" }],
])("keeps one Bot answer for a runless decision when the provider echoes first=%s, resolved with %j", (echoFirst, resolved) => {
  const text = "Decision answered: Order\nDecision id: decision:t:sort\nAnswer: Newest first\nAnswered by: the person";
  const echo = (seq: number) => userEcho(seq, "run", "provider", "delivery", text, { creationSource: "provider", inputIntent: "turn_start" });
  const lines = [
    reqOpened(1, "sort", null, { origin: "agent", kind: "decision", summary: "Order" }),
    reqResolved(2, "sort", resolved),
    sysInput(3, "delivery", text, "answer:sort"),
    ...(echoFirst ? [echo(4), started(5, "run", ["delivery"])] : [started(4, "run", ["delivery"]), echo(5)]),
    accepted(6, "human", text),
    started(7, "human-run", ["human"]),
  ];
  expect(projectGoat2Lines("t", lines, undefined, undefined, true).visibleTurnItems.map(({ item }) => item)).toMatchObject([
    { type: "system_notice", message: "Answered · Newest first" },
    { type: "user_message", text, createdBy: "user" },
  ]);
});
