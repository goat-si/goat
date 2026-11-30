import { describe, it, expect } from "@effect/vitest";
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadProjection } from "@goat/contracts";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { applyLine, foldThread, lineToEvents, toProjection } from "./threadProjection.ts";
import { applyOrchestrationV2ProjectionEvent } from "../state/orchestrationV2Projection.ts";
const at = "2026-11-01T00:00:00Z";
const card = { id: "thread", kind: "user", title: "Thread", projectId: "project", botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: at, epoch: "epoch", appliedSeq: 0, cardSeq: 0 } as ThreadCard;
const line = (seq: number, value: object) => ({ v: 1, seq, at, ...value }) as LogLine;
const accepted = line(1, { type: "input.accepted", inputId: "in", text: "hello", from: { kind: "user" }, mode: "followup", clientRequestId: "req" });
it("exposes a resend request as an actionable question", () => {
  const state = foldThread("thread", [accepted, line(2, {type:"run.started",runId:"run",inputIds:["in"],generation:1,engineRef:null}), line(3, {type:"input.delivered",inputId:"in",runId:"run",as:"turn",outcome:"unknown"})], card);
  expect(toProjection(state).runtimeRequests).toContainEqual(expect.objectContaining({id:"resend:run",kind:"user_input",status:"pending"}));
  expect(toProjection(state).turnItems).toContainEqual(expect.objectContaining({type:"user_input_request",requestId:"resend:run"}));
  applyLine(state, line(4, {type:"request.opened",requestId:"resend:run",runId:"run",itemId:null,kind:"resend",summary:"Resend?"}));
  applyLine(state, line(5, {type:"request.resolved",requestId:"resend:run",outcome:"resend"}));
  expect(toProjection(state).runtimeRequests).toContainEqual(expect.objectContaining({id:"resend:run",status:"resolved"}));
  expect(toProjection(state).runs.find(r => r.userMessageId === "in" && r.status === "queued")?.queueHeld).toBe(false);
});
it("projects many runs and items without quadratic visibility scans", () => {
  const state = foldThread("thread", [accepted, item(2, "seed", { type:"reasoning", text:"x", streaming:false })], card);
  const run = [...state.runs.values()][0]!; const seed = [...state.items.values()][0]!;
  for (let i = 0; i < 20000; i++) {
    const id = `run-${i}`;
    state.runs.set(id, {...run, id} as typeof run);
    state.items.set(`item-${i}`, {...seed, id:`item-${i}`, runId:id} as typeof seed);
  }
  const start = performance.now(); const projection = toProjection(state);
  expect(projection.visibleTurnItems.length).toBe(20001);
  expect(performance.now() - start).toBeLessThan(1500);
});
describe("GOAT 2 thread projection", () => {
  it("decodes and streams the queue transition", () => {
    const state = foldThread("thread", [], card); const before = toProjection(state);
    const delta = lineToEvents(state, accepted); applyLine(state, accepted);
    const after = toProjection(state);
    expect(Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)(Schema.encodeSync(OrchestrationV2ThreadProjection)(after))).toEqual(after);
    expect(delta.events.reduce((p, e) => applyOrchestrationV2ProjectionEvent(p, e)!, before)).toEqual(after);
    expect(after.messages[0]?.text).toBe("hello");
    expect(after.runs[0]?.status).toBe("queued");
  });
});

const baseItem = { threadId: "thread", runId: "run", providerThreadId: null, providerTurnId: null, nativeItemRef: null,
  parentItemId: null, ordinal: 1, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at };
const item = (seq: number, id: string, body: object) => line(seq, { type: "item.completed", runId: "run", item: { ...baseItem, id, ordinal: seq, ...body }, engineLocator: null });
it("folds lifecycle, items and requests through the real reducer", () => {
  const lines = [accepted, line(2, { type: "run.started", runId: "run", inputIds: ["in"], generation: 1, engineRef: null }),
    line(3, { type: "run.accepted", runId: "run", engineTurnRef: { driver: "codex", id: "turn" } }),
    item(4, "answer", { type: "assistant_message", messageId: "answer-message", text: "Hello", streaming: false }),
    item(5, "reason", { type: "reasoning", text: "Thinking", streaming: false }),
    item(6, "cmd", { type: "command_execution", input: "pwd", output: "/repo", exitCode: 0 }),
    item(7, "file", { type: "file_change", fileName: "a.txt", additions: 1 }),
    line(8, { type: "request.opened", requestId: "approval", runId: "run", itemId: null, kind: "approval", summary: "Allow?" }),
    line(9, { type: "request.resolved", requestId: "approval", outcome: "accept" }),
    line(10, { type: "run.finished", runId: "run", outcome: "completed" }),
    item(11, "screen", { type: "screen_cell", cellStatus: "completed", action: "unknown" }),
    line(12, { type: "input.accepted", inputId: "queued", text: "later", from: { kind: "user" }, mode: "followup", clientRequestId: "queued-request" }),
    line(13, { type: "input.changed", inputId: "queued", text: "edited" }),
    line(14, { type: "input.changed", inputId: "queued", cancelled: true })];
  const state = foldThread("thread", [], card);
  for (const l of lines) {
    const before = toProjection(state); const result = lineToEvents(state, l); applyLine(state, l);
    const after = toProjection(state);
    if (!result.snapshotRequired) expect(result.events.reduce((p, e) => applyOrchestrationV2ProjectionEvent(p, e)!, before), l.type).toEqual(after);
    expect(Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)(Schema.encodeSync(OrchestrationV2ThreadProjection)(after))).toEqual(after);
  }
  const p = toProjection(state);
  expect(p.turnItems.find(i => i.id.endsWith(":screen"))).toMatchObject({ type: "system_notice", message: expect.stringContaining("not shown") });
  expect(p.runs.find(r => r.id === "run")?.status).toBe("completed");
  expect(p.runtimeRequests[0]).toMatchObject({ status: "resolved", decision: "accept" });
});
it("keeps loaded items at checkpoints, resumes the checkpoint queue and reports child results", () => {
  const state = foldThread("thread", [], card);
  const prefix = [accepted, line(2, { type: "run.started", runId: "run", inputIds: ["in"], generation: 1, engineRef: null }),
    item(3, "answer", { type: "assistant_message", messageId: "a", text: "before checkpoint", streaming: false }),
    line(4, { type: "child.started", childThreadId: "child", task: "research", byItemId: "tool" })];
  for (const l of prefix) { const before = toProjection(state); const d = lineToEvents(state, l); applyLine(state, l); expect(d.events.reduce((p, e) => applyOrchestrationV2ProjectionEvent(p, e)!, before)).toEqual(toProjection(state)); }
  const checkpoint = line(5, { type: "checkpoint", card: { ...card, appliedSeq: 5 }, fold: {
    activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false,
    queuedInputs: [{ inputId: "q", text: "from checkpoint", mode: "followup", source: { kind: "user" } }], heldInputs: [],
    openRequests: [], runningChildIds: ["child"], lastRunOutcome: "completed", counters: { inputs: 2, runs: 1, items: 1 },
  } });
  expect(lineToEvents(state, checkpoint).snapshotRequired).toBe(true); applyLine(state, checkpoint);
  expect(toProjection(state).turnItems.some(i => i.type === "assistant_message" && i.text === "before checkpoint")).toBe(true);
  expect(toProjection(state).messages.some(m => m.id === "q" && m.text === "from checkpoint")).toBe(true);
  const report = line(6, { type: "child.reported", childThreadId: "child", childRunId: null, status: "completed", summary: "done", childCursor: { epoch: "epoch", seq: 2 } });
  const before = toProjection(state); const d = lineToEvents(state, report); applyLine(state, report);
  expect(d.events.reduce((p, e) => applyOrchestrationV2ProjectionEvent(p, e)!, before)).toEqual(toProjection(state));
  expect(toProjection(state).turnItems.find(i => i.id === "goat2-child:child")).toMatchObject({ type: "system_notice", message: expect.stringContaining("done") });
  const fromCheckpoint = foldThread("thread", [checkpoint], card);
  expect(toProjection(fromCheckpoint).turnItems).toEqual([]);
});
it("maps question requests, failed runs, provider switches and unsupported items", () => {
  const state = foldThread("thread", [], card);
  const lines = [accepted, line(2, { type: "run.started", runId: "run", inputIds: ["in"], generation: 1, engineRef: null }),
    item(3, "question", { type: "user_input_request", requestId: "question", questions: [] }),
    line(4, { type: "request.opened", requestId: "question", runId: "run", itemId: "question", kind: "question", summary: "Question" }),
    line(5, { type: "request.resolved", requestId: "question", outcome: "answered" }),
    item(6, "future", { type: "future_item", value: "x" }),
    item(7, "workspace", { type: "workspace_preparation", error: "error", canRetry: true }),
    line(8, { type: "run.finished", runId: "run", outcome: "failed" }),
    { ...line(9, { type: "provider.switched", contextHandoffId: "handoff", providerInstanceId: "claude", modelSelection: { instanceId: "claude", model: "m" }, fromProviderInstanceId: "codex", fromModelSelection: { instanceId: "codex", model: "m" }, strategy: "manual_context" }), v: 2 }];
  for (const l of lines) {
    const before = toProjection(state), delta = lineToEvents(state, l); applyLine(state, l);
    expect(delta.events.reduce((p, e) => applyOrchestrationV2ProjectionEvent(p, e)!, before), l.type).toEqual(toProjection(state));
  }
  const p = toProjection(state);
  expect(p.runs.find(r => r.id === "run")?.status).toBe("failed");
  expect(p.runtimeRequests.find(r => r.id === "question")?.status).toBe("resolved");
  expect(p.thread.providerInstanceId).toBe("claude");
  expect(p.turnItems.filter(i => i.type === "system_notice" && i.message.includes("not shown"))).toHaveLength(2);
  const unknown = { v: 99, seq: 10, at, type: "future" } as unknown as LogLine;
  expect(lineToEvents(state, unknown)).toMatchObject({ lineSeq: 10, events: [], snapshotRequired: true });
});
it("folds 10,000 lines incrementally", () => {
  const lines = Array.from({ length: 10_000 }, (_, i) => item(i + 1, `item-${i}`, { type: "reasoning", text: "x", streaming: false }));
  const start = performance.now(); const state = foldThread("thread", lines, card);
  expect(performance.now() - start).toBeLessThan(2_000);
  expect(toProjection(state).turnItems).toHaveLength(10_000);
});
it("keeps delivery and hold transitions equivalent to their deltas", () => {
  const state = foldThread("thread", [], card);
  const lines = [accepted, line(2, { type: "thread.changed", title: "Renamed", archivedAt: at }),
    line(3, { type: "run.started", runId: "run", inputIds: ["in"], generation: 1, engineRef: null }),
    line(4, { type: "input.delivered", inputId: "in", runId: "run", as: "turn", outcome: "unknown" }),
    line(5, { type: "run.finished", runId: "run", outcome: "unknown" }),
    line(6, { type: "request.resolved", requestId: "resend:run", outcome: "resend" }),
    line(7, { type: "input.steering", inputId: "in", runId: "run" }),
    line(8, { type: "input.delivered", inputId: "in", runId: "run", as: "steer", outcome: "declined" })];
  for (const l of lines) {
    const before = toProjection(state); const delta = lineToEvents(state, l); applyLine(state, l);
    if (!delta.snapshotRequired) expect(delta.events.reduce((p, e) => applyOrchestrationV2ProjectionEvent(p, e)!, before), l.type).toEqual(toProjection(state));
    if (l.seq === 4) expect(toProjection(state).runs.find(r => r.userMessageId === "in" && r.queueHeld)).toBeDefined();
  }
  expect(toProjection(state).runs.find(r => r.userMessageId === "in" && r.status === "queued")?.queueHeld).toBe(false);
});
it("previews every line without mutating prior state", () => {
  const state = foldThread("thread", [], card); const original = toProjection(state);
  const first = lineToEvents(state, accepted); const second = lineToEvents(state, accepted);
  expect(first).toEqual(second); expect(toProjection(state)).toEqual(original);
});
it("constructs a thread from its creation line without a card", () => {
  const created = line(1, { type: "thread.created", kind: "user", title: "New", projectId: "project", botId: null,
    parent: null, engine: card.engine, followUpMode: "steer" });
  const state = foldThread("thread", [created]);
  expect(toProjection(state).thread).toMatchObject({ id: "thread", title: "New", projectId: "project" });
});
it("preserves structured question answers", () => {
  const lines = [line(1, { type: "request.opened", requestId: "q", runId: null, itemId: null, kind: "question", summary: "Question" }),
    line(2, { type: "request.resolved", requestId: "q", outcome: "answered", answers: { choice: "yes" } })];
  expect(toProjection(foldThread("thread", lines, card)).runtimeRequests[0]?.answers).toEqual({ choice: "yes" });
});
it("previews and applies 10,000 distinct items without copying the accumulated maps", () => {
  const state = foldThread("thread", [], card); const start = performance.now();
  for (let i = 1; i <= 10_000; i++) {
    const l = item(i, `preview-${i}`, { type: "reasoning", text: "x", streaming: false });
    const delta = lineToEvents(state, l); expect(delta.events).toHaveLength(1); applyLine(state, l);
  }
  expect(performance.now() - start).toBeLessThan(2_000);
});
it("replaces open requests from checkpoint without erasing resolved history", () => {
  const old = line(1, { type: "request.opened", requestId: "old", runId: null, itemId: null, kind: "question", summary: "Old" });
  const done = line(2, { type: "request.opened", requestId: "done", runId: null, itemId: null, kind: "approval", summary: "Done" });
  const resolved = line(3, { type: "request.resolved", requestId: "done", outcome: "decline" });
  const checkpoint = line(4, { type: "checkpoint", card: { ...card, appliedSeq: 4 }, fold: {
    activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, queuedInputs: [], heldInputs: [],
    openRequests: [{ requestId: "new", runId: null, itemId: null, kind: "question", summary: "New" }], runningChildIds: [],
    lastRunOutcome: null, counters: { inputs: 0, runs: 0, items: 0 } } });
  const state = foldThread("thread", [old, done, resolved], card);
  expect(lineToEvents(state, checkpoint)).toMatchObject({ events: [], snapshotRequired: true }); applyLine(state, checkpoint);
  expect(toProjection(state).runtimeRequests.map(r => [r.id, r.status])).toEqual([["done", "resolved"], ["new", "pending"]]);
});
