// Host state reducer moved from apps/web/src/host/store.ts (Part 3 slice 5B): the same folds, now shared by Web and phone.
import { describe, expect, it } from "vitest";
import type { HostFrame, LogLine, ThreadCard } from "@goat2/contracts-rs";
import { apply, emptyState, emptyThread, type HostState } from "./hostStore.ts";
import { MAX_LIVE_THREAD_LINES, trimLiveLines } from "./liveLineWindow.ts";
import { planReadOlder } from "./threadCommands.ts";

const line = (seq: number, body: Record<string, unknown>): LogLine =>
  ({ v: 1, seq, at: new Date(Date.UTC(2026, 11, 1, 0, 0, seq % 60)).toISOString(), ...body }) as unknown as LogLine;
const card = (id: string, cardSeq: number, title = id): ThreadCard =>
  ({ id, kind: "bot", title, status: "idle", needsYou: null, appliedSeq: 0, cardSeq, fenced: null }) as unknown as ThreadCard;
const withSub = (): HostState => ({ ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } });
const run = (s: HostState, ...frames: HostFrame[]): HostState => frames.reduce((acc, f) => apply(acc, f).state, s);
const ev = (l: LogLine): HostFrame => ({ type: "thread_event", subId: "s1", threadId: "t", line: l });

describe("hostStore apply", () => {
  it("keeps the last settled turn current from lines, checkpoints and catch-up", () => {
    const settled = (s: HostState) => s.threads.t?.lastSettledTurnId;
    const started = (seq: number, runId: string) => line(seq, { type: "run.started", runId, inputIds: [], generation: 1, engineRef: null });
    const finished = (seq: number, runId: string) => line(seq, { type: "run.finished", runId, outcome: "completed" });
    const checkpoint = (seq: number, fold: object) => line(seq, { type: "checkpoint", card: card("t", 1), fold });
    const caughtUp = (seq: number, extra: object = {}): HostFrame =>
      ({ type: "thread_caught_up", subId: "s1", threadId: "t", cursor: { epoch: "e", seq }, ...extra }) as HostFrame;

    let s = run(withSub(), ev(started(1, "r1")));
    expect(settled(s)).toBeUndefined();
    s = run(s, ev(finished(2, "r1")), caughtUp(2, { lastSettledTurnId: "r1" }), ev(started(3, "r2")));
    expect(settled(s)).toBe("r1");
    // A late end of an older run is not the newest settled turn.
    s = run(s, ev(finished(4, "r2")), ev(started(5, "r3")), ev(finished(6, "r1")));
    expect(settled(s)).toBe("r2");
    // An older host sends neither field: its lines still say what settled, and an old checkpoint takes nothing back.
    s = run(s, ev(checkpoint(7, {})), caughtUp(7));
    expect(settled(s)).toBe("r2");
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind" } as HostFrame);
    expect(settled(s)).toBeUndefined();
    s = run(s, ev(checkpoint(8, { lastSettledTurnId: "r3" })));
    expect(settled(s)).toBe("r3");

    // A batch gives the same answer as the single frames.
    const batch = { type: "thread_event_batch", subId: "s1", threadId: "t", lines: [checkpoint(8, { lastSettledTurnId: "r3" }), started(9, "r4"), finished(10, "r4"), started(11, "r5"), finished(12, "r3")] } as HostFrame;
    expect(settled(run(withSub(), batch))).toBe("r4");
  });

  it("closes a truncated prefix without losing a later sparse branch gap", () => {
    const thread = {
      ...emptyThread("t", "s1"),
      lines: [
        line(5, { type: "run.finished", runId: "r", outcome: "completed" }),
        line(20, { type: "branch.switched", activeHeadRunId: null, executionMode: "fresh_root" }),
      ],
      pageReqId: "p1", pageBeforeSeq: 5, hasOlder: true, childHasOlder: true,
    };
    const initial = { ...withSub(), threads: { t: thread } };
    const page = { type: "page" as const, reqId: "p1", threadId: "t", lines: [line(3, { type: "run.started", runId: "r", inputIds: [], generation: 1 })] };
    const next = (state: HostState) => planReadOlder({
      thread: state.threads.t!, threadId: "t", machine: undefined, reqId: "p2", limit: 100,
    });
    expect(next(run(initial, { ...page, hasMore: true }))).toMatchObject({ frame: { before: 3 } });
    const first = run(initial, { ...page, hasMore: false });
    expect(next(first)).toMatchObject({ frame: { before: 20 } });
    const pending = { ...first, threads: { t: { ...first.threads.t!, pageReqId: "p2", pageBeforeSeq: 20 } } };
    // Records below the internal gap are already loaded. Only skipped tags remain in the gap.
    const done = run(pending, { ...page, reqId: "p2", lines: [], hasMore: true });
    expect(done.threads.t).toMatchObject({ hasOlder: false, childHasOlder: false, pageError: null });
    expect(next(done)).toBeNull();
  });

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
