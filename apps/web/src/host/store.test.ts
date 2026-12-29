import { describe, expect, it } from "vitest";
import { apply, botRows, COMMAND_OUTPUT_TAIL_UTF16, deriveThread, emptyState, emptyThread, isToolOutputFrame, keepTail, mergeLines, presentFenced, stoppedThread, type HostState } from "./store.ts";
import { line, item } from "./fakeHost.ts";
import type { HostFrame, LogLine, ThreadCard } from "./wire.ts";
import { blankCard } from "./fakeHost.ts";

const card = (id: string, cardSeq: number, patch: Partial<ThreadCard> = {}): ThreadCard => ({ ...blankCard(id, "bot", id, "2026-11-28T00:00:00Z", { botId: id, parent: null, model: "m", cwd: "~" }), cardSeq, ...patch });
const withSub = (): HostState => ({ ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } });
const run = (s: HostState, ...frames: HostFrame[]) => frames.reduce((acc, f) => apply(acc, f).state, s);
const ev = (l: LogLine): HostFrame => ({ type: "thread_event", subId: "s1", threadId: "t", line: l });

describe("cards", () => {
  it("upserts by cardSeq, removes, and resets", () => {
    let s = run(withSub(), { type: "card_changed", subId: "c1", card: card("a", 5) }, { type: "card_changed", subId: "c1", card: card("a", 3, { title: "stale" }) });
    expect(s.cards.a!.title).toBe("a");
    s = run(s, { type: "card_changed", subId: "c1", card: card("b", 6) }, { type: "card_removed", subId: "c1", threadId: "a", cardSeq: 7 });
    expect(Object.keys(s.cards)).toEqual(["b"]);
    s = run(s, { type: "cards_reset", subId: "c1", reason: "epoch_changed", epoch: "e2" });
    expect(s.cards).toEqual({});
  });
  it("drops frames from a stale subscription", () => {
    const s = run(withSub(), { type: "card_changed", subId: "old", card: card("a", 1) });
    expect(s.cards).toEqual({});
    const s2 = run(s, { type: "thread_event", subId: "stale", threadId: "t", line: line(1, "t", { type: "run.finished", runId: "r", outcome: "completed" }) });
    expect(s2.threads.t!.lines).toHaveLength(0);
  });
});

describe("thread fold", () => {
  it("keeps inherited pages separate, retains them on incompleteness, and clears them on reset", () => {
    const inheritedLine = line(1, "t", { type: "run.finished", runId: "parent-run", outcome: "completed" });
    const segment = { threadId: "parent", epoch: "e", through: 1, contextLines: [], lines: [inheritedLine] };
    const caught = { type: "thread_caught_up", subId: "s1", threadId: "t", cursor: { epoch: "e", seq: 1 }, inheritedHistory: { status: "resolved", segments: [segment], nextCursor: { v: 1, threadId: "t", epoch: "e", lineageHash: "hash", segment: 0, through: 1 } } } as unknown as HostFrame;
    let s = run(withSub(), caught);
    expect(s.threads.t!.lines).toEqual([]);
    expect(s.threads.t!.inherited?.segments).toEqual([segment]);
    expect(s.threads.t!.inheritedStatus).toBe("idle");
    s = { ...s, threads: { ...s.threads, t: { ...s.threads.t!, pageReqId: "p", pageCursor: s.threads.t!.inherited!.nextCursor } } };
    const retry = run(s, { type: "page", reqId: "p", threadId: "t", lines: [], hasMore: false, inheritedHistory: { status: "resolved", segments: [], nextCursor: { v: 1, threadId: "t", epoch: "e", lineageHash: "hash", segment: 0, through: 1 } } } as unknown as HostFrame);
    expect(retry.threads.t!.pageError).toBe("History page did not advance.");
    expect(retry.threads.t!.inheritedStatus).toBe("error");
    expect(retry.threads.t!.inherited?.nextCursor?.through).toBe(1);
    s = run(s, { type: "page", reqId: "p", threadId: "t", lines: [], hasMore: false, inheritedHistory: { status: "incomplete", detail: "History unavailable", segments: [] } } as unknown as HostFrame);
    expect(s.threads.t!.inherited).toMatchObject({ status: "incomplete", segments: [segment] });
    expect(s.threads.t!.inheritedStatus).toBe("incomplete");
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "epoch_changed", epoch: "e2" });
    expect(s.threads.t!.inherited).toBeUndefined();
    expect(s.threads.t!.inheritedStatus).toBe("idle");
  });
  it("replaces native snapshots, falls back to checkpoints and clears on reset", () => {
    const agent = { driver: "codex" as const, subagentId: "s", runId: "r", status: "running" as const, firstSeq: 1, lastSeq: 2, firstAt: "2026-11-30T00:00:00Z", lastAt: "2026-11-30T00:00:00Z" };
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 0, runs: 0, items: 0 }, queuedInputs: [], openRequests: [], nativeAgents: [agent], nativeAgentsFrom: 1, nativeAgentsTruncated: 0 };
    const caught = { type: "thread_caught_up" as const, subId: "s1", threadId: "t", cursor: { epoch: "e", seq: 2 } };
    let s = run(withSub(), ev(line(2, "t", { type: "checkpoint", card: card("t", 1), fold })), caught);
    expect(s.threads.t!.nativeAgents).toEqual([agent]);
    s = run(s, { ...caught, nativeAgents: [], nativeAgentsFrom: 2, nativeAgentsTruncated: 3 });
    expect(s.threads.t).toMatchObject({ nativeAgents: [], nativeAgentsFrom: 2, nativeAgentsTruncated: 3 });
    s = run(s, ev(line(3, "t", { type: "checkpoint", card: card("t", 1), fold })));
    expect(s.threads.t!.nativeAgents).toEqual([agent]);
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "epoch_changed", epoch: "e2" });
    expect(s.threads.t!.nativeAgents).toBeUndefined();
  });
  it("adds no work step for a future item type or a screen cell; a known tool still shows (G35)", () => {
    const future = { ...item("t", "r1", "a1", "t", { type: "reasoning", text: "", streaming: false }), type: "future_item", title: "Future action" } as unknown as import("./wire.ts").TurnItem;
    const cell = { ...item("t", "r1", "c1", "t", { type: "reasoning", text: "", streaming: false }), type: "screen_cell", cellStatus: "completed", images: [] } as unknown as import("./wire.ts").TurnItem;
    const tool = item("t", "r1", "d1", "t", { type: "dynamic_tool", toolName: "goat_screen_run", toolSummary: "Opened the page" } as never);
    const s = run(withSub(),
      ev(line(1, "t", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })),
      ev(line(2, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: future })),
      ev(line(3, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: cell })));
    expect(deriveThread(s.threads.t).entries.filter((e) => e.kind === "work")).toEqual([]);
    const s2 = run(s, ev(line(4, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: tool })));
    expect(deriveThread(s2.threads.t).entries).toEqual([expect.objectContaining({ kind: "work", steps: [expect.objectContaining({ verb: "goat_screen_run", detail: "Opened the page" })] })]);
  });
  const accepted = (seq: number, id: string, text: string) => line(seq, "2026-11-28T01:00:00Z", { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, clientRequestId: "c-" + id });
  it("shows a user message once its run starts, then the bot answer", () => {
    const s = run(withSub(),
      ev(accepted(1, "i1", "hello")),
      ev(line(2, "t", { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null })),
      ev(line(3, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", "a1", "t", { type: "assistant_message", messageId: "m", text: "hi", streaming: false }) })),
      ev(line(4, "t", { type: "run.finished", runId: "r1", outcome: "completed" })));
    const d = deriveThread(s.threads.t);
    expect(d.entries.map((e) => e.kind)).toEqual(["user", "bot"]);
    expect(d.activeRunId).toBeNull();
    expect(d.acceptedClientRequestIds.has("c-i1")).toBe(true);
  });
  it("keeps inputs accepted during a run in the queue, applies input.changed", () => {
    const s = run(withSub(),
      ev(line(1, "t", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })),
      ev(accepted(2, "q1", "one")), ev(accepted(3, "q2", "two")), ev(accepted(4, "q3", "three")),
      ev(line(5, "t", { type: "input.changed", inputId: "q1", text: "one!" })),
      ev(line(6, "t", { type: "input.changed", inputId: "q3", position: 0 })),
      ev(line(7, "t", { type: "input.changed", inputId: "q2", cancelled: true })));
    expect(deriveThread(s.threads.t).queued.map((q) => [q.inputId, q.text])).toEqual([["q3", "three"], ["q1", "one!"]]);
  });
  it("opens and resolves requests; checkpoint restores open requests and queue", () => {
    const opened = line(1, "t", { type: "request.opened", requestId: "rq", runId: null, itemId: null, kind: "decision", summary: "Merge?", options: [{ id: "merge", label: "Merge", consequence: "Merges it" }] });
    let s = run(withSub(), ev(opened));
    expect(deriveThread(s.threads.t).openRequests[0]!.options![0]!.label).toBe("Merge");
    expect(deriveThread(s.threads.t).entries).toEqual([expect.objectContaining({ kind: "ask", summary: "Merge?", answer: null })]);
    s = run(s, ev(line(2, "t", { type: "request.resolved", requestId: "rq", outcome: "decided", optionId: "merge" })));
    expect(deriveThread(s.threads.t).openRequests).toHaveLength(0);
    // The transcript keeps the ask's line and records the answer by its option label (docs/structure/70).
    expect(deriveThread(s.threads.t).entries).toEqual([expect.objectContaining({ kind: "ask", summary: "Merge?", answer: "Answered: Merge" })]);
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 0, runs: 0, items: 0 },
      queuedInputs: [{ inputId: "q9", text: "later", mode: "followup" as const, source: { kind: "user" as const } }],
      openRequests: [{ requestId: "rq2", runId: null, itemId: null, kind: "approval" as const, summary: "OK?" }] };
    const s2 = run(withSub(), ev(line(40, "t", { type: "checkpoint", card: card("t", 1), fold })));
    const d2 = deriveThread(s2.threads.t);
    expect(s2.threads.t!.hasOlder).toBe(true);
    expect(d2.openRequests.map((r) => r.requestId)).toEqual(["rq2"]);
    expect(d2.queued.map((q) => q.text)).toEqual(["later"]);
  });
  it("an open request keeps the time it was opened across a checkpoint; one known only from a checkpoint takes the checkpoint's", () => {
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 0, runs: 0, items: 0 }, queuedInputs: [],
      openRequests: [{ requestId: "early", runId: null, itemId: null, kind: "approval" as const, summary: "Early?" }, { requestId: "carried", runId: null, itemId: null, kind: "approval" as const, summary: "Carried?" }] };
    const s = run(withSub(),
      ev(line(1, "2026-11-28T01:00:00Z", { type: "request.opened", requestId: "early", runId: null, itemId: null, kind: "approval", summary: "Early?" })),
      ev(line(2, "2026-11-28T02:00:00Z", { type: "checkpoint", card: card("t", 1), fold })));
    const open = deriveThread(s.threads.t).openRequests as ReadonlyArray<{ requestId: string; at?: string }>;
    expect(open.map((r) => [r.requestId, r.at])).toEqual([["early", "2026-11-28T01:00:00Z"], ["carried", "2026-11-28T02:00:00Z"]]);
  });
  it("shows a run's question when its input was accepted before the replay's checkpoint", () => {
    const card0 = card("t", 1);
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], openRequests: [], runningChildIds: [], lastRunOutcome: "completed" as const, counters: { inputs: 2, runs: 1, items: 1 },
      queuedInputs: [{ inputId: "i2", text: "typed during run 1", mode: "followup" as const, source: { kind: "user" as const } }] };
    const s = run(withSub(),
      ev(line(5, "2026-11-28T01:05:00Z", { type: "checkpoint", card: card0, fold })),
      ev(line(6, "2026-11-28T01:06:00Z", { type: "run.started", runId: "r2", inputIds: ["i2"], generation: 1, engineRef: null })));
    const d = deriveThread(s.threads.t);
    expect(d.entries.map((e) => (e.kind === "user" ? e.text : e.kind))).toEqual(["typed during run 1"]);
    expect(d.queued).toEqual([]);
  });
  it("thread_reset clears the thread", () => {
    const s = run(withSub(), ev(accepted(1, "i1", "x")), { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" });
    expect(s.threads.t!.lines).toHaveLength(0);
  });
  it("merges pages by seq and drops stale page answers", () => {
    let s = run(withSub(), ev(accepted(5, "i5", "five")));
    s = { ...s, threads: { t: { ...s.threads.t!, pageReqId: "p1", hasOlder: true } } };
    const older = [accepted(3, "i3", "three"), accepted(5, "i5", "five")];
    expect(run(s, { type: "page", reqId: "nope", threadId: "t", lines: older, hasMore: false }).threads.t!.lines).toHaveLength(1);
    const s2 = run(s, { type: "page", reqId: "p1", threadId: "t", lines: older, hasMore: false });
    expect(s2.threads.t!.lines.map((l) => l.seq)).toEqual([3, 5]);
    expect(s2.threads.t!.hasOlder).toBe(false);
    expect(mergeLines([accepted(2, "a", "a")], [accepted(1, "b", "b")]).map((l) => l.seq)).toEqual([1, 2]);
  });
});

describe("text_append", () => {
  it("appends at the UTF-16 offset and asks for a resync on mismatch", () => {
    const base = withSub();
    const a = apply(base, { type: "text_append", subId: "s1", threadId: "t", itemId: "x", offset: 0, text: "hi 👋" });
    expect(a.state.threads.t!.streaming.x).toBe("hi 👋");
    const b = apply(a.state, { type: "text_append", subId: "s1", threadId: "t", itemId: "x", offset: "hi 👋".length, text: "!" });
    expect(b.state.threads.t!.streaming.x).toBe("hi 👋!");
    // Different text where it overlaps what is held (here the second half of the emoji): the copies diverged, resync.
    const c = apply(b.state, { type: "text_append", subId: "s1", threadId: "t", itemId: "x", offset: 4, text: "?" });
    expect(c.outgoing).toEqual([{ type: "resync_item", subId: "s1", itemId: "x" }]);
    expect(c.state.threads.t!.streaming.x).toBe("hi 👋!");
    // The same text again (a resent piece): nothing new, no resync.
    const same = apply(b.state, { type: "text_append", subId: "s1", threadId: "t", itemId: "x", offset: 1, text: "i 👋!" });
    expect(same.outgoing).toEqual([]);
    expect(same.state).toBe(b.state);
    // A gap past the end asks for a resync.
    const d = apply(b.state, { type: "text_append", subId: "s1", threadId: "t", itemId: "x", offset: 9, text: "?" });
    expect(d.outgoing).toEqual([{ type: "resync_item", subId: "s1", itemId: "x" }]);
  });
  it("fixes the stream kind at the first delta, keeps it on resync, clears it when the item completes", () => {
    let s = run(withSub(), { type: "text_append", subId: "s1", threadId: "t", itemId: "r", offset: 0, text: "think", streamKind: "reasoning_text" });
    s = run(s, { type: "text_append", subId: "s1", threadId: "t", itemId: "r", offset: 5, text: "ing" });
    expect(s.threads.t!.streamKinds.r).toBe("reasoning_text");
    s = run(s, { type: "text_append", subId: "s1", threadId: "t", itemId: "r", offset: 0, text: "thinking!" });
    expect(s.threads.t!.streamKinds.r).toBe("reasoning_text");
    s = run(s, { type: "text_append", subId: "s1", threadId: "t", itemId: "a", offset: 0, text: "answer" });
    expect(s.threads.t!.streamKinds.a).toBe("assistant_text");
    // Only answer text is the bot speaking.
    expect(deriveThread(s.threads.t).entries.map((e) => e.kind === "bot" ? e.text : e.kind)).toEqual(["answer"]);
    s = run(s, ev(line(1, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", "r", "t", { type: "reasoning", text: "thinking!", streaming: false }) })));
    expect(s.threads.t!.streamKinds).toEqual({ a: "assistant_text" });
    expect(s.threads.t!.streaming).toEqual({ a: "answer" });
  });
  it("keeps the latest live usage of the subscription", () => {
    const usage = { usedTokens: 1200, maxTokens: 200000 } as never;
    const s = run(withSub(), { type: "thread_usage", subId: "s1", threadId: "t", usage, updatedAt: "2026-11-29T01:00:00Z" },
      { type: "thread_usage", subId: "stale", threadId: "t", usage, updatedAt: "2026-11-29T02:00:00Z" });
    expect(s.threads.t!.usage).toEqual({ usage, updatedAt: "2026-11-29T01:00:00Z" });
  });
  it("answers ping with pong", () => {
    expect(apply(withSub(), { type: "ping", at: "now" }).outgoing).toEqual([{ type: "pong", at: "now" }]);
  });
});

describe("tool output (P3-R: batched 100ms, never in the thread view)", () => {
  const out = (itemId: string, offset: number, text: string, streamKind?: "command_output" | "file_change_output"): HostFrame =>
    ({ type: "text_append", subId: "s1", threadId: "t", itemId, offset, text, ...(streamKind ? { streamKind } : {}) });
  it("keeps tool output beside the thread view: the view object is not replaced", () => {
    const base = withSub();
    const s = run(base, out("c", 0, "build", "command_output"), out("c", 5, "ing\n"));
    expect(s.toolOutput).toEqual({ t: { c: { kind: "command_output", text: "building\n" } } });
    expect(s.threads.t).toBe(base.threads.t);
    expect(s.threads.t!.streaming).toEqual({});
  });
  it("asks for a resync on an offset mismatch and replaces on offset 0", () => {
    const s = run(withSub(), out("c", 0, "abc", "file_change_output"));
    const bad = apply(s, out("c", 7, "x", "file_change_output"));
    expect(bad.outgoing).toEqual([{ type: "resync_item", subId: "s1", itemId: "c" }]);
    expect(bad.state).toBe(s);
    // A replacement of output already held counts (rev), so readers build their view again.
    expect(run(s, out("c", 0, "whole", "file_change_output")).toolOutput.t!.c).toEqual({ kind: "file_change_output", text: "whole", rev: 1 });
  });
  it("drops an item's output when it completes and a thread's output when it resets; ignores stale subscriptions", () => {
    let s = run(withSub(), out("c", 0, "one", "command_output"), out("d", 0, "two", "command_output"));
    s = run(s, ev(line(1, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", "c", "t", { type: "command_execution", input: "ls", exitCode: 0 }) })));
    // Its line omits the output, so the finished item keeps its live output as the row's copy (owner P1 2026-12-01).
    expect(s.toolOutput).toEqual({ t: { c: { kind: "command_output", text: "one", finishedRunId: "r1" }, d: { kind: "command_output", text: "two" } } });
    expect(apply(s, { ...out("d", 3, "!", "command_output"), subId: "stale" } as HostFrame).state).toBe(s);
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "epoch_changed", epoch: "e2" });
    expect(s.toolOutput).toEqual({});
  });
  it("tells tool-output frames apart from answer text", () => {
    const s = run(withSub(), out("c", 0, "x", "command_output"));
    expect(isToolOutputFrame(s, out("c", 1, "y"))).toBe(true);
    expect(isToolOutputFrame(s, out("n", 0, "y", "command_output"))).toBe(true);
    expect(isToolOutputFrame(s, { type: "text_append", subId: "s1", threadId: "t", itemId: "a", offset: 0, text: "hi" })).toBe(false);
  });
});

describe("send when idle never queues (lane SQ)", () => {
  const accepted = (seq: number, id: string, startsRun?: true) => line(seq, "2026-11-28T01:00:00Z", { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "steer", text: id, clientRequestId: "c-" + id, ...(startsRun ? { startsRun } : {}) });
  it("an input the host admitted to start is the next run's start, never a queue row", () => {
    let s = run(withSub(), ev(accepted(1, "i1", true)));
    let d = deriveThread(s.threads.t);
    expect(d.queued).toEqual([]);
    expect(d.starting.map((x) => [x.inputId, x.clientRequestId])).toEqual([["i1", "c-i1"]]);
    s = run(s, ev(line(2, "t", { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null })));
    d = deriveThread(s.threads.t);
    expect(d.queued).toEqual([]);
    expect(d.starting).toEqual([]);
    expect(d.entries.map((e) => e.kind)).toEqual(["user"]);
  });
  it("an input the host reports waiting (no startsRun) stays in the queue; a withdrawn start goes back to it", () => {
    let s = run(withSub(),
      ev(line(1, "t", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })),
      ev(accepted(2, "q1")), ev(accepted(3, "s1", true)));
    let d = deriveThread(s.threads.t);
    expect(d.queued.map((q) => q.inputId)).toEqual(["q1"]);
    expect(d.starting.map((q) => q.inputId)).toEqual(["s1"]);
    s = run(s, ev(line(4, "t", { type: "input.changed", inputId: "s1", startsRun: false })));
    d = deriveThread(s.threads.t);
    expect(d.queued.map((q) => q.inputId)).toEqual(["q1", "s1"]);
    expect(d.starting).toEqual([]);
  });
  it("a checkpoint's startingInputIds keep the start out of the queue", () => {
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 1, runs: 0, items: 0 }, openRequests: [],
      queuedInputs: [{ inputId: "w", text: "w", mode: "followup" as const, source: { kind: "user" as const } }, { inputId: "s", text: "s", mode: "steer" as const, source: { kind: "user" as const } }],
      startingInputIds: ["s"] };
    const s = run(withSub(), ev(line(5, "t", { type: "checkpoint", card: card("t", 1), fold })));
    const d = deriveThread(s.threads.t);
    expect(d.queued.map((q) => q.inputId)).toEqual(["w"]);
    expect(d.starting.map((q) => q.inputId)).toEqual(["s"]);
  });
});

describe("running tool items (P3-R, HostFrame item_started)", () => {
  const cmd = (id: string, status: "running" | "completed" = "running") =>
    ({ ...item("t", "r1", id, "2026-11-28T01:00:00Z", { type: "command_execution", input: "pnpm test" }), status }) as never;
  const started = (id: string, subId = "s1"): HostFrame => ({ type: "item_started", subId, threadId: "t", item: cmd(id) });
  it("keeps one running item per id (a start sent twice replaces itself) and ignores stale subscriptions", () => {
    let s = run(withSub(), started("c1"), started("c1"), started("c2"));
    expect(Object.keys(s.threads.t!.running)).toEqual(["c1", "c2"]);
    expect(apply(s, started("c3", "stale")).state).toBe(s);
  });
  it("drops a running item on its item.completed, all on run.finished and thread_reset", () => {
    let s = run(withSub(), started("c1"), started("c2"));
    s = run(s, ev(line(1, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: cmd("c1", "completed") })));
    expect(Object.keys(s.threads.t!.running)).toEqual(["c2"]);
    s = run(s, ev(line(2, "t", { type: "run.finished", runId: "r1", outcome: "completed" })));
    expect(s.threads.t!.running).toEqual({});
    s = run(s, started("c3"), { type: "thread_reset", subId: "s1", threadId: "t", reason: "epoch_changed", epoch: "e2" });
    expect(s.threads.t!.running).toEqual({});
  });
  it("a start replayed after its item.completed is ignored; needs_you keeps the rest, the run ending drops them", () => {
    let s = run(withSub(), ev(line(1, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: cmd("c1", "completed") })), started("c1"));
    expect(s.threads.t!.running).toEqual({});
    s = run({ ...s, cardsSubId: "c1" }, started("c2"), { type: "card_changed", subId: "c1", card: card("t", 2, { status: "needs_you" }) });
    expect(Object.keys(s.threads.t!.running)).toEqual(["c2"]);
    s = run(s, { type: "card_changed", subId: "c1", card: card("t", 3, { status: "running" }) });
    expect(Object.keys(s.threads.t!.running)).toEqual(["c2"]);
    s = run(s, { type: "card_changed", subId: "c1", card: card("t", 4, { status: "idle", appliedSeq: 1 }) });
    expect(s.threads.t!.running).toEqual({});
  });
});

describe("resetCount (P3-A: a reset is observable even when its replay keeps the same epoch and cursor)", () => {
  it("counts each thread_reset of the subscription, keeps the count across the reset, ignores stale ones", () => {
    const reset: HostFrame = { type: "thread_reset", subId: "s1", threadId: "t", reason: "epoch_changed", epoch: "e1" };
    let s = withSub();
    expect(s.threads.t!.resetCount).toBe(0);
    s = run(s, ev(line(1, "t", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })), reset);
    expect(s.threads.t!.resetCount).toBe(1);
    expect(s.threads.t!.lines).toEqual([]);
    // Same epoch again (a coalesced reset + replay): still visible as a new reset.
    s = run(s, ev(line(1, "t", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })), reset);
    expect(s.threads.t!.resetCount).toBe(2);
    expect(apply(s, { ...reset, subId: "stale" } as HostFrame).state).toBe(s);
  });
});

describe("fenced threads (lane C C5-3)", () => {
  it("a fenced card reads as stopped: failed, nothing waiting on the person, fenced kept; others unchanged", () => {
    const fence = { at: "2026-11-30T00:00:00Z", reason: "log_write_failed" };
    const stale = card("a", 5, { status: "needs_you", needsYou: { kind: "approval", summary: "run" } as ThreadCard["needsYou"], openAsks: 2, openResends: 1, fenced: fence } as Partial<ThreadCard>);
    const s = run(withSub(), { type: "card_changed", subId: "c1", card: stale });
    expect(s.cards.a).toMatchObject({ status: "failed", needsYou: null, fenced: fence });
    expect(s.cards.a!.openAsks).toBeUndefined();
    expect(s.cards.a!.openResends).toBeUndefined();
    const plain = card("b", 6, { status: "running" });
    expect(presentFenced(plain)).toBe(plain);
  });
  it("a fenced thread's transcript ends its open run and drops queue, starting rows, asks and live text", () => {
    let s = run(withSub(),
      ev(line(1, "2026-11-30T00:00:00Z", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })),
      ev(line(2, "2026-11-30T00:00:01Z", { type: "input.accepted", inputId: "q1", from: { kind: "user" }, mode: "followup", text: "later", clientRequestId: "c-q1" })),
      ev(line(3, "2026-11-30T00:00:02Z", { type: "request.opened", requestId: "rq", runId: "r1", itemId: null, kind: "approval", summary: "OK?" })));
    s = run(s, { type: "text_append", subId: "s1", threadId: "t", itemId: "a", offset: 0, text: "half" });
    const live = deriveThread(s.threads.t);
    expect(live.activeRunId).toBe("r1");
    expect(live.queued).toHaveLength(1);
    const d = stoppedThread(live, "2026-11-30T00:01:00Z");
    expect(d.activeRunId).toBeNull();
    expect(d.queued).toEqual([]);
    expect(d.openRequests).toEqual([]);
    expect(d.entries.some((e) => e.kind === "bot" && e.streaming)).toBe(false);
    expect(d.entries.filter((e) => e.kind === "work").every((e) => e.kind === "work" && e.finishedAt !== null)).toBe(true);
  });
});

describe("bounded command output tail (E2 goat2_host_fixes_cmdtail: text_append replace, base)", () => {
  const out = (itemId: string, offset: number, text: string, extra: Record<string, unknown> = {}): HostFrame =>
    ({ type: "text_append", subId: "s1", threadId: "t", itemId, offset, text, streamKind: "command_output", ...extra }) as HostFrame;
  it("a replace at base > 0 keeps {base, text} and asks for no resync (it used to loop on resync_item)", () => {
    const r = apply(withSub(), out("c", 70000, "tail of the output", { replace: true }));
    expect(r.outgoing).toEqual([]);
    expect(r.state.toolOutput.t!.c).toEqual({ kind: "command_output", text: "tail of the output", base: 70000 });
    // The next append continues at base + length.
    const next = apply(r.state, out("c", 70000 + "tail of the output".length, "!"));
    expect(next.outgoing).toEqual([]);
    expect(next.state.toolOutput.t!.c).toEqual({ kind: "command_output", text: "tail of the output!", base: 70000 });
  });
  it("appends at the end, adds only what is new on an overlap, ignores a repeat and resyncs on a gap", () => {
    const s = run(withSub(), out("c", 10, "abcdef", { replace: true }));
    expect(run(s, out("c", 14, "efgh")).toolOutput.t!.c).toEqual({ kind: "command_output", text: "abcdefgh", base: 10 });
    expect(apply(s, out("c", 12, "cd")).state).toBe(s);
    // An overlap with other text than held: resync.
    expect(apply(s, out("c", 12, "XYZW")).outgoing).toEqual([{ type: "resync_item", subId: "s1", itemId: "c" }]);
    // A piece wholly before the kept start (base 10) was seen and let go: nothing to do (tail review round 2 P2).
    const before = apply(s, out("c", 2, "zzzz"));
    expect(before.outgoing).toEqual([]);
    expect(before.state).toBe(s);
    const gap = apply(s, out("c", 20, "x"));
    expect(gap.outgoing).toEqual([{ type: "resync_item", subId: "s1", itemId: "c" }]);
    expect(gap.state).toBe(s);
  });
  it("keeps the last COMMAND_OUTPUT_TAIL_UTF16 units, advancing base, never splitting a surrogate pair", () => {
    const big = "x".repeat(COMMAND_OUTPUT_TAIL_UTF16 - 1) + "😀" + "y".repeat(10);
    const s = run(withSub(), out("c", 0, big));
    const kept = s.toolOutput.t!.c!;
    expect(kept.base! + kept.text.length).toBe(big.length);
    expect(kept.text.length).toBeLessThanOrEqual(COMMAND_OUTPUT_TAIL_UTF16);
    // The cut never starts with the low half of a pair.
    const first = kept.text.charCodeAt(0);
    expect(first >= 0xdc00 && first <= 0xdfff).toBe(false);
    expect(keepTail({ base: 0, text: "a😀b" }, 2)).toEqual({ base: 3, text: "b" });
    // File change output is held whole.
    const files = run(withSub(), out("f", 0, "z".repeat(COMMAND_OUTPUT_TAIL_UTF16 + 5), { streamKind: "file_change_output" }));
    expect(files.toolOutput.t!.f!.base).toBeUndefined();
  });
  it("streamed answer text: a replace sets it, an overlap adds only what is new", () => {
    const answer = (offset: number, text: string, extra: Record<string, unknown> = {}): HostFrame =>
      ({ type: "text_append", subId: "s1", threadId: "t", itemId: "m", offset, text, ...extra }) as HostFrame;
    let s = run(withSub(), answer(0, "Hello"));
    s = run(s, answer(3, "lo, world"));
    expect(s.threads.t!.streaming.m).toBe("Hello, world");
    s = run(s, answer(0, "Hello, there", { replace: true }));
    expect(s.threads.t!.streaming.m).toBe("Hello, there");
  });
});

describe("G12 streaming cleanup, offset-0 replay guard, and queue sync", () => {
  const accepted = (seq: number, id: string, text: string, mode: "followup" | "steer" = "followup", startsRun?: true) =>
    line(seq, "2026-11-30T01:00:00Z", {
      type: "input.accepted",
      inputId: id,
      from: { kind: "user" },
      mode,
      text,
      clientRequestId: "c-" + id,
      ...(startsRun ? { startsRun } : {}),
    });

  it("clears stale streaming, streamKinds, running, and toolOutput on run.finished", () => {
    let s = run(
      withSub(),
      { type: "text_append", subId: "s1", threadId: "t", itemId: "a1", offset: 0, text: "partial answer", streamKind: "assistant_text" },
      { type: "text_append", subId: "s1", threadId: "t", itemId: "r1", offset: 0, text: "thinking...", streamKind: "reasoning_text" },
      { type: "text_append", subId: "s1", threadId: "t", itemId: "c1", offset: 0, text: "stdout", streamKind: "command_output" },
    );
    expect(s.threads.t!.streaming).toEqual({ a1: "partial answer", r1: "thinking..." });
    expect(s.toolOutput.t!.c1).toBeDefined();

    s = run(s, ev(line(1, "2026-11-30T01:00:01Z", { type: "run.finished", runId: "run1", outcome: "interrupted" })));
    expect(s.threads.t!.streaming).toEqual({});
    expect(s.threads.t!.streamKinds).toEqual({});
    expect(s.threads.t!.running).toEqual({});
    // A command cut by the stop keeps its output as the row's only copy (owner P1 2026-12-01), no longer live.
    expect(s.toolOutput.t!.c1).toMatchObject({ text: "stdout", finishedRunId: "run1" });
  });

  it("clears stale streaming, streamKinds, and toolOutput when card_changed transitions to idle, queued, or failed (but keeps on needs_you)", () => {
    for (const endedStatus of ["idle", "queued", "failed"] as const) {
      let s = run(
        withSub(),
        { type: "text_append", subId: "s1", threadId: "t", itemId: "a1", offset: 0, text: "partial", streamKind: "assistant_text" },
        { type: "text_append", subId: "s1", threadId: "t", itemId: "c1", offset: 0, text: "cmd out", streamKind: "command_output" },
      );
      s = run(s, { type: "card_changed", subId: "c1", card: card("t", 2, { status: "needs_you" }) });
      expect(s.threads.t!.streaming.a1).toBe("partial");
      expect(s.toolOutput.t!.c1?.text).toBe("cmd out");

      s = run(s, { type: "card_changed", subId: "c1", card: card("t", 3, { status: endedStatus }) });
      expect(s.threads.t!.streaming).toEqual({});
      expect(s.threads.t!.streamKinds).toEqual({});
      expect(s.toolOutput.t!.c1).toMatchObject({ text: "cmd out", finishedRunId: "" });
    }
  });

  it("guards duplicate/replayed offset-0 chunks against truncating a longer stream unless replace is true", () => {
    const answer = (offset: number, text: string, extra: Record<string, unknown> = {}): HostFrame =>
      ({ type: "text_append", subId: "s1", threadId: "t", itemId: "m", offset, text, ...extra }) as HostFrame;
    let s = run(withSub(), answer(0, "Hello"), answer(5, ", world!"));
    expect(s.threads.t!.streaming.m).toBe("Hello, world!");

    // Replayed shorter prefix at offset 0 (without replace: true) must NOT truncate.
    const replayShort = apply(s, answer(0, "Hello"));
    expect(replayShort.outgoing).toEqual([]);
    expect(replayShort.state).toBe(s);
    expect(replayShort.state.threads.t!.streaming.m).toBe("Hello, world!");

    // Exact duplicate at offset 0 is a no-op.
    const replaySame = apply(s, answer(0, "Hello, world!"));
    expect(replaySame.state).toBe(s);

    // Explicit replace: true still replaces even if shorter.
    const replaced = apply(s, answer(0, "Hello", { replace: true }));
    expect(replaced.state.threads.t!.streaming.m).toBe("Hello");

    // Replayed offset-0 on toolOutput does not truncate or bump rev.
    const cmd = (offset: number, text: string): HostFrame =>
      ({ type: "text_append", subId: "s1", threadId: "t", itemId: "c", offset, text, streamKind: "command_output" });
    const tState = run(withSub(), cmd(0, "line1\n"), cmd(6, "line2\n"));
    const dupTool = apply(tState, cmd(0, "line1\n"));
    expect(dupTool.state).toBe(tState);
    expect(dupTool.state.toolOutput.t!.c).toEqual({ kind: "command_output", text: "line1\nline2\n" });

    // Late offset-0 chunk for an already-completed item is ignored.
    const done = run(
      withSub(),
      ev(line(1, "2026-11-30T01:00:00Z", {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: item("t", "r1", "done-1", "2026-11-30T01:00:00Z", { type: "assistant_message", messageId: "done-1", text: "Final", streaming: false }),
      })),
    );
    const late = apply(done, { type: "text_append", subId: "s1", threadId: "t", itemId: "done-1", offset: 0, text: "stale" });
    expect(late.state).toBe(done);
    expect(late.state.threads.t!.streaming["done-1"]).toBeUndefined();
  });

  it("reconciles refused, cancelled, and declined steer inputs in deriveThread", () => {
    // Refused input leaves both queue and starting.
    let s = run(
      withSub(),
      ev(line(1, "2026-11-30T01:00:00Z", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })),
      ev(accepted(2, "q1", "refused msg", "followup", true)),
      ev(accepted(3, "q2", "kept msg")),
      ev(line(4, "2026-11-30T01:00:01Z", { type: "input.delivered", inputId: "q1", runId: "r1", as: "turn", outcome: "refused" })),
    );
    expect(deriveThread(s.threads.t).queued.map((q) => q.inputId)).toEqual(["q2"]);
    expect(deriveThread(s.threads.t).starting).toEqual([]);

    // input.steering removes from queue while in flight; declined restores to front; cancelled accepted steer returns to end as followup.
    s = run(
      s,
      ev(accepted(5, "q3", "steer msg", "steer")),
      ev(line(6, "2026-11-30T01:00:02Z", { type: "input.steering", inputId: "q3", runId: "r1" })),
    );
    expect(deriveThread(s.threads.t).queued.map((q) => q.inputId)).toEqual(["q2"]);

    // Steer declined while pending -> back at FRONT of queue with original mode.
    s = run(s, ev(line(7, "2026-11-30T01:00:03Z", { type: "input.delivered", inputId: "q3", runId: "r1", as: "steer", outcome: "declined" })));
    expect(deriveThread(s.threads.t).queued.map((q) => [q.inputId, q.mode])).toEqual([["q3", "steer"], ["q2", "followup"]]);

    // Steer accepted, then cancelled by engine (declined) -> moves to END of queue as followup.
    s = run(
      s,
      ev(line(8, "2026-11-30T01:00:04Z", { type: "input.steering", inputId: "q3", runId: "r1" })),
      ev(line(9, "2026-11-30T01:00:05Z", { type: "input.delivered", inputId: "q3", runId: "r1", as: "steer", outcome: "accepted" })),
    );
    expect(deriveThread(s.threads.t).queued.map((q) => q.inputId)).toEqual(["q2"]);
    s = run(s, ev(line(10, "2026-11-30T01:00:06Z", { type: "input.delivered", inputId: "q3", runId: "r1", as: "steer", outcome: "declined" })));
    expect(deriveThread(s.threads.t).queued.map((q) => [q.inputId, q.mode])).toEqual([["q2", "followup"], ["q3", "followup"]]);

    // input.steer_read retires an accepted steer so a later declined does not requeue it.
    s = run(
      s,
      ev(accepted(11, "q4", "read steer", "steer")),
      ev(line(12, "2026-11-30T01:00:07Z", { type: "input.steering", inputId: "q4", runId: "r1" })),
      ev(line(13, "2026-11-30T01:00:08Z", { type: "input.delivered", inputId: "q4", runId: "r1", as: "steer", outcome: "accepted" })),
      ev(line(14, "2026-11-30T01:00:09Z", { type: "input.steer_read", inputId: "q4", runId: "r1" })),
      ev(line(15, "2026-11-30T01:00:10Z", { type: "input.delivered", inputId: "q4", runId: "r1", as: "steer", outcome: "declined" })),
    );
    expect(deriveThread(s.threads.t).queued.map((q) => [q.inputId, q.mode])).toEqual([["q2", "followup"], ["q3", "followup"]]);
  });

  it("reconciles held inputs on unknown delivery and request.resolved resend vs dropped", () => {
    // Unknown steer delivery holds input behind resend:<runId>; Resend puts it back at front of queue.
    let s = run(
      withSub(),
      ev(line(1, "2026-11-30T01:00:00Z", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })),
      ev(accepted(2, "q1", "first")),
      ev(accepted(3, "q2", "second")),
      ev(line(4, "2026-11-30T01:00:01Z", { type: "input.steering", inputId: "q1", runId: "r1" })),
      ev(line(5, "2026-11-30T01:00:02Z", { type: "input.delivered", inputId: "q1", runId: "r1", as: "steer", outcome: "unknown" })),
      ev(line(6, "2026-11-30T01:00:03Z", { type: "request.opened", requestId: "resend:r1", runId: "r1", itemId: null, kind: "resend", summary: "Resend?" })),
    );
    expect(deriveThread(s.threads.t).queued.map((q) => q.inputId)).toEqual(["q2"]);

    const resent = run(s, ev(line(7, "2026-11-30T01:00:04Z", { type: "request.resolved", requestId: "resend:r1", outcome: "resend" })));
    expect(deriveThread(resent.threads.t).queued.map((q) => q.inputId)).toEqual(["q1", "q2"]);

    const dropped = run(s, ev(line(7, "2026-11-30T01:00:04Z", { type: "request.resolved", requestId: "resend:r1", outcome: "dropped" })));
    expect(deriveThread(dropped.threads.t).queued.map((q) => q.inputId)).toEqual(["q2"]);

    // Checkpoint carrying heldInputs restores them on request.resolved resend.
    const fold = {
      activeRunId: null,
      activeRunInputIds: [],
      activeRunReachedEngine: false,
      heldInputs: [{ requestId: "resend:r0", runId: "r0", inputs: [{ inputId: "h1", text: "held msg", mode: "followup" as const, source: { kind: "user" as const } }] }],
      runningChildIds: [],
      lastRunOutcome: "unknown" as const,
      counters: { inputs: 2, runs: 1, items: 0 },
      queuedInputs: [{ inputId: "q9", text: "queued msg", mode: "followup" as const, source: { kind: "user" as const } }],
      openRequests: [{ requestId: "resend:r0", runId: "r0", itemId: null, kind: "resend" as const, summary: "Resend?" }],
    };
    const afterCp = run(
      withSub(),
      ev(line(10, "2026-11-30T01:00:10Z", { type: "checkpoint", card: card("t", 1), fold })),
      ev(line(11, "2026-11-30T01:00:11Z", { type: "request.resolved", requestId: "resend:r0", outcome: "resend" })),
    );
    expect(deriveThread(afterCp.threads.t).queued.map((q) => q.inputId)).toEqual(["h1", "q9"]);
  });

  it("matches fold.rs on resend request.opened, unknown restart settlement, non-unknown unreached run.finished, mismatched run.finished, and non-steer input.delivered", () => {
    // 1) request.opened {kind: "resend"} before run.finished {outcome: "failed"} does NOT mark activeRunReachedEngine,
    //    so activeRunInputs are held under resend:<runId> and restored on request.resolved {outcome: "resend"}.
    let s = run(
      withSub(),
      ev(accepted(1, "i1", "start msg")),
      ev(line(2, "2026-11-30T01:00:01Z", { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null })),
      ev(line(3, "2026-11-30T01:00:02Z", { type: "request.opened", requestId: "resend:r1", runId: "r1", itemId: null, kind: "resend", summary: "Start failed" })),
      ev(line(4, "2026-11-30T01:00:03Z", { type: "run.finished", runId: "r1", outcome: "failed" })),
    );
    expect(deriveThread(s.threads.t).queued).toEqual([]);
    expect(deriveThread(s.threads.t).openRequests.map((r) => r.requestId)).toEqual(["resend:r1"]);
    s = run(s, ev(line(5, "2026-11-30T01:00:04Z", { type: "request.resolved", requestId: "resend:r1", outcome: "resend" })));
    expect(deriveThread(s.threads.t).queued.map((q) => q.inputId)).toEqual(["i1"]);

    // 2) Restart settlement: run.finished {outcome: "unknown"} with no prior request.opened synthesizes resend:<runId>
    //    and holds both activeRunInputs and pendingSteers (fold.rs ensure_resend).
    const restart = run(
      withSub(),
      ev(accepted(1, "i1", "run msg")),
      ev(line(2, "2026-11-30T01:00:01Z", { type: "run.started", runId: "r2", inputIds: ["i1"], generation: 1, engineRef: null })),
      ev(accepted(3, "s1", "steer msg", "steer")),
      ev(line(4, "2026-11-30T01:00:02Z", { type: "input.steering", inputId: "s1", runId: "r2" })),
      ev(line(5, "2026-11-30T01:00:03Z", { type: "run.finished", runId: "r2", outcome: "unknown" })),
    );
    const dRestart = deriveThread(restart.threads.t);
    expect(dRestart.openRequests.map((r) => [r.requestId, r.kind])).toEqual([["resend:r2", "resend"]]);
    expect(dRestart.queued).toEqual([]);
    const afterRestartResend = run(
      restart,
      ev(line(6, "2026-11-30T01:00:04Z", { type: "request.resolved", requestId: "resend:r2", outcome: "resend" })),
    );
    expect(deriveThread(afterRestartResend.threads.t).queued.map((q) => q.inputId)).toEqual(["i1", "s1"]);

    // 3) Non-unknown run.finished before reaching engine with NO open resend request keeps activeRunInputs queued.
    const interruptedBeforeEngine = run(
      withSub(),
      ev(accepted(1, "i1", "unreached msg")),
      ev(line(2, "2026-11-30T01:00:01Z", { type: "run.started", runId: "r3", inputIds: ["i1"], generation: 1, engineRef: null })),
      ev(line(3, "2026-11-30T01:00:02Z", { type: "run.finished", runId: "r3", outcome: "interrupted" })),
    );
    expect(deriveThread(interruptedBeforeEngine.threads.t).queued.map((q) => q.inputId)).toEqual(["i1"]);

    // 4) Mismatched run.finished does not drain active run's pendingSteers, and non-steer input.delivered leaves pendingSteers intact.
    let s4 = run(
      withSub(),
      ev(line(1, "2026-11-30T01:00:00Z", { type: "run.started", runId: "r4", inputIds: [], generation: 1, engineRef: null })),
      ev(accepted(2, "st1", "pending steer", "steer")),
      ev(line(3, "2026-11-30T01:00:01Z", { type: "input.steering", inputId: "st1", runId: "r4" })),
      // Mismatched run.finished for an old run must not drain r4's pendingSteers.
      ev(line(4, "2026-11-30T01:00:02Z", { type: "run.finished", runId: "r-old", outcome: "completed" })),
      // Non-steer input.delivered (as: "turn") must not delete st1 from pendingSteers.
      ev(line(5, "2026-11-30T01:00:03Z", { type: "input.delivered", inputId: "st1", runId: "r4", as: "turn", outcome: "refused" })),
    );
    expect(deriveThread(s4.threads.t).openRequests).toEqual([]);
    // When r4 itself finishes, st1 is still in pendingSteers and moves into resend:r4.
    s4 = run(s4, ev(line(6, "2026-11-30T01:00:04Z", { type: "run.finished", runId: "r4", outcome: "completed" })));
    expect(deriveThread(s4.threads.t).openRequests.map((r) => r.requestId)).toEqual(["resend:r4"]);
    s4 = run(s4, ev(line(7, "2026-11-30T01:00:05Z", { type: "request.resolved", requestId: "resend:r4", outcome: "resend" })));
    expect(deriveThread(s4.threads.t).queued.map((q) => q.inputId)).toEqual(["st1"]);
  });
});

describe("botRows", () => {
  it("a bot whose workspace preparation failed is not working while its input waits (P5-W, cc-02 P3)", () => {
    const queued = card("tb", 1, { kind: "bot", botId: "b1", status: "queued" });
    const state = (c: ThreadCard): HostState => ({ ...emptyState(), cards: { [c.id]: c }, cardsCaughtUp: true });
    expect(botRows(state(queued))[0]!.state).toBe("working");
    const failed = { ...queued, workspace: { mode: "worktree", root: "/r", worktreePath: null, branch: null, baseRef: "HEAD", managed: true, preparation: "failed" } } as ThreadCard;
    expect(botRows(state(failed))[0]!.state).toBe("idle");
  });
});

describe("G12 web rules (lane E's review of 8a5139c)", () => {
  const runStarted = (seq: number, runId: string) => ev(line(seq, "t", { type: "run.started", runId, inputIds: [], generation: seq, engineRef: null }));
  const append = (itemId: string, offset: number, text: string, extra: Partial<HostFrame> = {}): HostFrame => ({ type: "text_append", subId: "s1", threadId: "t", itemId, offset, text, ...extra } as HostFrame);
  const completed = (seq: number, runId: string, itemId: string, body: Parameters<typeof item>[4]) =>
    ev(line(seq, "t", { type: "item.completed", runId, engineLocator: null, item: item("t", runId, itemId, "t", body) }));
  it("P1-1: once an item has item.completed, no stream frame for it makes a live entry (replace at any offset, snapshot, append), with no resync", () => {
    let s = run(withSub(), runStarted(1, "r1"), append("c", 0, "building", { streamKind: "command_output" }));
    s = run(s, completed(2, "r1", "c", { type: "command_execution", input: "make", exitCode: 0 }));
    // Kept as the finished row's copy (its line omits the output); never written again.
    expect(s.toolOutput.t!.c).toMatchObject({ text: "building", finishedRunId: "r1" });
    for (const f of [append("c", 70000, "tail", { streamKind: "command_output", replace: true }), append("c", 0, "building", { streamKind: "command_output" }), append("c", 8, "!")]) {
      const r = apply(s, f);
      expect(r.state).toBe(s);
      expect(r.outgoing).toEqual([]);
    }
    // Answer text too: a replace snapshot or an append after the item's item.completed.
    s = run(s, append("a", 0, "1 2 3"), completed(3, "r1", "a", { type: "assistant_message", messageId: "m", text: "1 2 3", streaming: false }));
    expect(s.threads.t!.streaming).toEqual({});
    for (const f of [append("a", 0, "1 2 3 4", { replace: true }), append("a", 5, " 4")]) {
      const r = apply(s, f);
      expect(r.state).toBe(s);
      expect(r.outgoing).toEqual([]);
    }
  });
  it("P1-2: an ended card older than the newest run start leaves that run's live text and rows; one that has applied it clears them", () => {
    let s = run({ ...withSub(), cardsSubId: "c1" }, runStarted(1, "r1"), ev(line(2, "t", { type: "run.finished", runId: "r1", outcome: "completed" })), runStarted(3, "r2"),
      append("b", 0, "run 2 text"), { type: "item_started", subId: "s1", threadId: "t", item: item("t", "r2", "x", "t", { type: "command_execution", input: "ls", exitCode: null }) } as HostFrame);
    // Run 1's idle card arrives late (cards and lines travel apart): it has applied up to seq 2 only.
    s = run(s, { type: "card_changed", subId: "c1", card: card("t", 7, { status: "idle", appliedSeq: 2 }) });
    expect(s.threads.t!.streaming).toEqual({ b: "run 2 text" });
    expect(Object.keys(s.threads.t!.running)).toEqual(["x"]);
    // The card that has applied run 2's start ends it.
    s = run(s, { type: "card_changed", subId: "c1", card: card("t", 8, { status: "idle", appliedSeq: 3 }) });
    expect(s.threads.t!.streaming).toEqual({});
    expect(s.threads.t!.running).toEqual({});
  });
  it("P2: a late run.finished ends only its own run's running rows and leaves the newer run's text and tool output", () => {
    const startedItem = (runId: string, id: string): HostFrame => ({ type: "item_started", subId: "s1", threadId: "t", item: item("t", runId, id, "t", { type: "command_execution", input: "ls", exitCode: null }) } as HostFrame);
    let s = run(withSub(), runStarted(1, "r1"), startedItem("r1", "old"), runStarted(3, "r2"), startedItem("r2", "new"),
      append("b", 0, "run 2 text"), append("o", 0, "out", { streamKind: "command_output" }));
    s = run(s, ev(line(2, "t", { type: "run.finished", runId: "r1", outcome: "interrupted", reason: "Stopped." })));
    expect(Object.keys(s.threads.t!.running)).toEqual(["new"]);
    expect(s.threads.t!.streaming).toEqual({ b: "run 2 text" });
    expect(s.toolOutput.t?.["o"]).toMatchObject({ text: "out" });
    s = run(s, ev(line(4, "t", { type: "run.finished", runId: "r2", outcome: "completed" })));
    expect(s.threads.t!.running).toEqual({});
    expect(s.threads.t!.streaming).toEqual({});
    expect(s.toolOutput.t!.o).toMatchObject({ text: "out", finishedRunId: "r2" });
  });
});

// Owner P1 2026-11-30: an engine reused item ids in later runs (ACP), so live frames of a new run must not be taken for the
// earlier run's finished item.
describe("item ids reused by a later run", () => {
  const X = "acp-turn-sess-1:assistant:1";
  const T = "acp-turn-sess-1:tool:1";
  const at = "2026-11-30T00:00:00Z";
  const done = (seq: number, runId: string, id: string, type: "assistant_message" | "command_execution") =>
    ev(line(seq, "t", { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at, type === "assistant_message"
      ? { type, messageId: id, text: "old", streaming: false } : { type, input: "ls", exitCode: 0, output: "old" }) }));
  const runStart = (seq: number, runId: string) => ev(line(seq, "t", { type: "run.started", runId, inputIds: [], generation: 1, engineRef: null }));
  const runEnd = (seq: number, runId: string) => ev(line(seq, "t", { type: "run.finished", runId, outcome: "completed" }));
  const before = () => run(withSub(), runStart(1, "r1"), done(2, "r1", X, "assistant_message"), done(3, "r1", T, "command_execution"), runEnd(4, "r1"), runStart(5, "r2"));

  it("keeps a new run's stream and running row for an id an earlier run completed", () => {
    const s = run(before(),
      { type: "text_append", subId: "s1", threadId: "t", itemId: X, offset: 0, text: "new answer" },
      { type: "item_started", subId: "s1", threadId: "t", item: item("t", "r2", T, at, { type: "command_execution", input: "ls 2", exitCode: null, output: null }) },
      { type: "text_append", subId: "s1", threadId: "t", itemId: T, offset: 0, text: "out 2", streamKind: "command_output" });
    expect(s.threads.t!.streaming[X]).toBe("new answer");
    expect(s.threads.t!.running[T]?.runId).toBe("r2");
    expect(s.toolOutput.t?.[T]?.text).toBe("out 2");
  });

  it("a stream is still dropped once its own (newest) run completed the item", () => {
    const s = run(before(), done(6, "r2", X, "assistant_message"), { type: "text_append", subId: "s1", threadId: "t", itemId: X, offset: 0, text: "late" });
    expect(s.threads.t!.streaming[X]).toBeUndefined();
  });

  it("a late completion of the earlier run leaves the new run's live stream and row", () => {
    const s = run(before(),
      { type: "text_append", subId: "s1", threadId: "t", itemId: X, offset: 0, text: "new answer" },
      { type: "item_started", subId: "s1", threadId: "t", item: item("t", "r2", T, at, { type: "command_execution", input: "ls 2", exitCode: null, output: null }) },
      done(6, "r1", X, "assistant_message"), done(7, "r1", T, "command_execution"));
    expect(s.threads.t!.streaming[X]).toBe("new answer");
    expect(s.threads.t!.running[T]?.runId).toBe("r2");
  });
});

// Owner P1 2026-12-01: the host kept no copy of omitted tool output, so the client keeps a finished command's live
// output until the log holds it (inline output or ItemCompleted.blob).
describe("finished tool output is kept until the log holds it", () => {
  const C = "cmd-1";
  const at = "2026-12-01T00:00:00Z";
  const runStart = (seq: number, runId: string) => ev(line(seq, "t", { type: "run.started", runId, inputIds: [], generation: 1, engineRef: null }));
  const completed = (seq: number, runId: string, extra: { output?: string; blob?: { path: string; sizeBytes: number } }) =>
    ev(line(seq, "t", { type: "item.completed", runId, engineLocator: null, ...(extra.blob ? { blob: extra.blob } : {}),
      item: { ...item("t", runId, C, at, { type: "command_execution", input: "ls", exitCode: 0, output: extra.output ?? null }), ...(extra.output === undefined ? { outputOmitted: true } : {}) } }));
  const live = (s: HostState) => s.toolOutput.t?.[C];
  const streaming = () => run(withSub(), runStart(1, "r1"), { type: "text_append", subId: "s1", threadId: "t", itemId: C, offset: 0, text: "file-a\n", streamKind: "command_output" });

  it("keeps the live output, tagged with its run, when the item finishes with its output omitted", () => {
    const s = run(streaming(), completed(2, "r1", {}));
    expect(live(s)).toMatchObject({ text: "file-a\n", finishedRunId: "r1" });
  });
  it("drops it once the line holds the output, inline or in a blob", () => {
    expect(live(run(streaming(), completed(2, "r1", { output: "file-a\n" })))).toBeUndefined();
    expect(live(run(streaming(), completed(2, "r1", { blob: { path: "blobs/cmd-1-x.txt", sizeBytes: 7 } })))).toBeUndefined();
  });
  it("keeps it past run.finished (a run stopped mid-command), and a late frame does not change it", () => {
    const s = run(streaming(), ev(line(2, "t", { type: "run.finished", runId: "r1", outcome: "interrupted" })),
      { type: "text_append", subId: "s1", threadId: "t", itemId: C, offset: 7, text: "late\n", streamKind: "command_output" });
    expect(live(s)).toMatchObject({ text: "file-a\n", finishedRunId: "r1" });
  });
  it("a later run that reuses the id streams afresh", () => {
    const s = run(streaming(), completed(2, "r1", {}), runStart(3, "r2"),
      { type: "text_append", subId: "s1", threadId: "t", itemId: C, offset: 0, text: "r2 out\n", streamKind: "command_output" });
    expect(live(s)?.text).toBe("r2 out\n");
    expect(live(s)?.finishedRunId).toBeUndefined();
  });
});

describe("bot work rows (goat2_p7_host_events S5)", () => {
  const row = (threadId: string, state: string) => ({ workKey: threadId, threadId, title: "Work " + threadId, state, since: "2026-12-05T10:00:00Z" });
  it("keeps the latest bot_work_changed rows per bot, drops them with the bot and on a full cards reset", () => {
    let s = run(withSub(), { type: "bot_work_changed", subId: "c1", botId: "b", rows: [row("w1", "working")] } as HostFrame);
    expect(s.botWork?.["b"]?.map((r) => r.state)).toEqual(["working"]);
    s = run(s, { type: "bot_work_changed", subId: "c1", botId: "b", rows: [row("w1", "no_progress"), row("w2", "queued")] } as HostFrame);
    expect(s.botWork?.["b"]?.map((r) => r.state)).toEqual(["no_progress", "queued"]);
    expect(run(s, { type: "bot_work_changed", subId: "other", botId: "b", rows: [] } as HostFrame).botWork?.["b"]).toHaveLength(2);
    s = run(s, { type: "bot_changed", subId: "c1", bot: { botId: "b" } } as unknown as HostFrame, { type: "bot_removed", subId: "c1", botId: "b" } as HostFrame);
    expect(s.botWork?.["b"]).toBeUndefined();
    s = run(s, { type: "bot_work_changed", subId: "c1", botId: "c", rows: [row("w3", "done")] } as HostFrame, { type: "cards_reset", subId: "c1" } as HostFrame);
    expect(s.botWork).toEqual({});
  });
});

describe("Slice 6 adapter invariants (Web store & cardRevisions)", () => {
  it("keeps Web cards_caught_up unconditional cursor replacement (even if delta:true is present)", () => {
    let s = withSub();
    s = run(s, {
      type: "cards_caught_up",
      subId: "c1",
      cursor: { epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m1", epoch: "r1", cardSeq: 3 }] },
    });
    const replacement = { epoch: "e1", cardSeq: 2 };
    const next = apply(s, {
      type: "cards_caught_up",
      subId: "c1",
      delta: true,
      cursor: replacement,
    } as HostFrame).state;
    expect(next.cardCursor).toBe(replacement);
    expect(next.cardCursor?.remotes).toBeUndefined();
  });

  it("preserves streamKinds reference stability on subsequent text_append deltas and keeps hasCompletedItem run-start boundary", () => {
    const runStart = (seq: number, runId: string) =>
      ev(line(seq, "t", { type: "run.started", runId, inputIds: [], generation: 1, engineRef: null }));
    const preDone = ev(
      line(1, "t", {
        type: "item.completed",
        runId: "r2",
        engineLocator: null,
        item: item("t", "r2", "cmd-pre", "2026-12-08T00:00:00Z", {
          type: "command_execution",
          input: "ls",
          exitCode: 0,
          output: "",
        }),
      }),
    );

    // Web reverse scan stops at matching run.started: an older completion before run.started does NOT suppress item_started.
    let s = run(
      withSub(),
      preDone,
      runStart(2, "r2"),
      { type: "thread_caught_up", subId: "s1", threadId: "t", cursor: { epoch: "e1", seq: 2 } },
    );
    const startedItem = item("t", "r2", "cmd-pre", "2026-12-08T00:00:01Z", {
      type: "command_execution",
      input: "ls",
      exitCode: null,
      output: null,
    });
    s = run(s, { type: "item_started", subId: "s1", threadId: "t", item: startedItem });
    expect(s.threads.t?.running["cmd-pre"]).toBe(startedItem);

    // Subsequent text_append delta reuses exact streamKinds object reference even when incoming streamKind differs.
    const d1 = apply(s, {
      type: "text_append",
      subId: "s1",
      threadId: "t",
      itemId: "m1",
      offset: 0,
      text: "hi",
      streamKind: "reasoning_text",
    }).state;
    const kindsRef = d1.threads.t?.streamKinds;
    const firstSeenRef = d1.threads.t?.firstSeen;
    expect(firstSeenRef).toBeDefined();
    const d2 = apply(d1, {
      type: "text_append",
      subId: "s1",
      threadId: "t",
      itemId: "m1",
      offset: 2,
      text: "!",
      streamKind: "assistant_text",
    }).state;
    expect(d2.threads.t?.streamKinds).toBe(kindsRef);
    expect(d2.threads.t?.streamKinds.m1).toBe("reasoning_text");
    expect(d2.threads.t?.firstSeen).toBe(firstSeenRef);
  });

  it("shares WeakMap card revisions between cardRevisions.ts and @goat2/client and preserves mutable ToolOutput contract", async () => {
    const clientRevs = await import("@goat2/client");
    const webRevs = await import("@goat2/client/card-sync");
    const storeMod = await import("./store.ts");

    const prev = { a: card("a", 1) };
    const next = { ...prev, b: card("b", 2) };
    webRevs.publishCardRevision(prev, next, new Set(["b"]));
    expect(clientRevs.changedCardKeys(prev, next)).toEqual(["b"]);
    expect(clientRevs.isPublishedReplacement(next)).toBe(true);

    // Compile-time + runtime check that Web's ToolOutput, appendStream, and keepTail return contracts remain mutable.
    const mutableOut: import("./store.ts").ToolOutput = { kind: "command_output", text: "a" };
    mutableOut.text = "b";
    mutableOut.rev = 2;
    expect(mutableOut.text).toBe("b");

    const appended = storeMod.appendStream(null, { offset: 0, text: "hello" });
    if (typeof appended === "object") {
      appended.text = "mutated";
      appended.base = 1;
      const tailed = storeMod.keepTail(appended, 4);
      tailed.text = "tail";
      tailed.base = 2;
      expect(tailed).toEqual({ base: 2, text: "tail" });
    }

    // finishToolOutput no-op preserves outer HostState reference and >64 finished outputs prune FIFO.
    let s = withSub();
    for (let i = 0; i < 66; i++) {
      s = apply(s, {
        type: "text_append",
        subId: "s1",
        threadId: "t",
        itemId: `c${i}`,
        offset: 0,
        text: `${i}`,
        streamKind: "command_output",
      }).state;
    }
    const finished = storeMod.finishToolOutput(s, "t", "r1");
    expect(Object.keys(finished.toolOutput.t ?? {})).toHaveLength(64);
    expect(finished.toolOutput.t?.c0).toBeUndefined();
    expect(finished.toolOutput.t?.c1).toBeUndefined();
    expect(finished.toolOutput.t?.c2?.finishedRunId).toBe("r1");
    expect(storeMod.finishToolOutput(finished, "t", "r2")).toBe(finished);
  });
});
