// Host state reducer moved from apps/web/src/host/store.ts (Part 3 slice 5B): the same folds, now shared by Web and phone.
import { describe, expect, it } from "vitest";
import type { HostFrame, LogLine, ThreadCard } from "@goat2/contracts-rs";
import { apply, emptyState, emptyThread, isToolOutputFrame, type HostState } from "./hostStore.ts";
import { MAX_LIVE_THREAD_LINES, trimLiveLines } from "./liveLineWindow.ts";

const line = (seq: number, body: Record<string, unknown>): LogLine =>
  ({ v: 1, seq, at: new Date(Date.UTC(2026, 11, 1, 0, 0, seq % 60)).toISOString(), ...body }) as unknown as LogLine;
const card = (id: string, cardSeq: number, title = id): ThreadCard =>
  ({ id, kind: "bot", title, status: "idle", needsYou: null, appliedSeq: 0, cardSeq, fenced: null }) as unknown as ThreadCard;
const withSub = (): HostState => ({ ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } });
const run = (s: HostState, ...frames: HostFrame[]): HostState => frames.reduce((acc, f) => apply(acc, f).state, s);
const ev = (l: LogLine): HostFrame => ({ type: "thread_event", subId: "s1", threadId: "t", line: l });

describe("hostStore apply", () => {
  it("upserts cards by cardSeq, ignores an older card, removes and resets", () => {
    let s = run(withSub(), { type: "card_changed", subId: "c1", card: card("a", 5) }, { type: "card_changed", subId: "c1", card: card("a", 3, "stale") });
    expect(s.cards.a?.title).toBe("a");
    s = run(s, { type: "card_changed", subId: "c1", card: card("b", 6) }, { type: "card_removed", subId: "c1", threadId: "a", cardSeq: 7 });
    expect(Object.keys(s.cards)).toEqual(["b"]);
    s = run(s, { type: "cards_reset", subId: "c1", reason: "epoch_changed", epoch: "e2" });
    expect(s.cards).toEqual({});
  });

  it("drops frames from a stale card or thread subscription", () => {
    const s = run(withSub(),
      { type: "card_changed", subId: "old", card: card("a", 1) },
      { type: "thread_event", subId: "stale", threadId: "t", line: line(1, { type: "run.finished", runId: "r", outcome: "completed" }) });
    expect(s.cards).toEqual({});
    expect(s.threads.t?.lines).toEqual([]);
  });

  it("keeps the live window bounded at a checkpoint and marks older history", () => {
    const frames: HostFrame[] = [];
    for (let seq = 1; seq <= MAX_LIVE_THREAD_LINES + 20; seq += 1) {
      frames.push(ev(seq === 30 ? line(seq, { type: "checkpoint", card: card("t", 1), fold: emptyFoldOf() })
        : line(seq, { type: "run.finished", runId: "r" + seq, outcome: "completed" })));
    }
    const s = run(withSub(), ...frames);
    const view = s.threads.t!;
    expect(view.lines[0]?.seq).toBe(30);
    expect(view.hasOlder).toBe(true);
    expect(view.childHasOlder).toBe(true);
  });

  it("thread_reset clears the view and counts the reset", () => {
    const s = run(withSub(), ev(line(1, { type: "run.finished", runId: "r", outcome: "completed" })), { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" });
    expect(s.threads.t?.lines).toEqual([]);
    expect(s.threads.t?.resetCount).toBe(1);
  });

  it("treats command and file change output as tool output, and other streams only once their item holds output", () => {
    const delta = (streamKind: string) => ({ type: "text_append", subId: "s1", threadId: "t", runId: "r", itemId: "i", streamKind, offset: 0, text: "x" }) as unknown as HostFrame;
    expect(isToolOutputFrame(withSub(), delta("command_output"))).toBe(true);
    expect(isToolOutputFrame(withSub(), delta("file_change_output"))).toBe(true);
    expect(isToolOutputFrame(withSub(), delta("assistant_text"))).toBe(false);
    const held: HostState = { ...withSub(), toolOutput: { t: { i: { kind: "command_output", text: "" } } } };
    expect(isToolOutputFrame(held, delta("assistant_text"))).toBe(true);
  });
});

describe("trimLiveLines", () => {
  it("never cuts into the newest run or its accepted input", () => {
    const lines: LogLine[] = [line(1, { type: "checkpoint" })];
    lines.push(line(2, { type: "input.accepted", inputId: "i", from: { kind: "user" }, mode: "followup", text: "q", clientRequestId: "c" }));
    lines.push(line(3, { type: "run.started", runId: "r", inputIds: ["i"], generation: 1, engineRef: null }));
    for (let seq = 4; seq < MAX_LIVE_THREAD_LINES + 10; seq += 1) lines.push(line(seq, { type: "item.started" }));
    expect(trimLiveLines(lines)).toEqual({ lines, trimmed: false });
  });
});

function emptyFoldOf() {
  return { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 0, runs: 0, items: 0 }, queuedInputs: [], openRequests: [] };
}
