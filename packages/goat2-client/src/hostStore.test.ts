// Host state reducer moved from apps/web/src/host/store.ts (Part 3 slice 5B): the same folds, now shared by Web and phone.
import { describe, expect, it } from "vitest";
import type { HostFrame, LogLine, ThreadCard } from "@goat2/contracts-rs";
import { apply, emptyState, emptyThread, expandFoldedTurn, isToolOutputFrame, foldedTurnsToLoad, type HostState } from "./hostStore.ts";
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

  it("preserves state.cards identity on identical same-cardSeq card_changed refreshes while clearing ended transient state and applying real changes", () => {
    const waitingCard = (): ThreadCard =>
      ({
        ...card("t", 5, "Async wait"),
        status: "idle",
        activeBackgroundProcesses: [
          {
            processId: "proc-1",
            label: "Watch ci:full 49099445368 (6deac2c68d7d) to completion",
            mode: "command",
            startedAt: "2026-12-13T10:00:00.000Z",
          },
        ],
      }) as unknown as ThreadCard;

    let s = run(withSub(), { type: "card_changed", subId: "c1", card: waitingCard() });
    const cardsBefore = s.cards;

    // Leftover ended-run transient state must still clear even when the equal same-cardSeq card keeps state.cards identical.
    const withStaleRunning: HostState = {
      ...s,
      threads: {
        ...s.threads,
        t: {
          ...s.threads.t!,
          running: { i1: { type: "command", id: "i1", command: "echo hi" } as never },
        },
      },
    };
    const cleared = apply(withStaleRunning, { type: "card_changed", subId: "c1", card: waitingCard() }).state;
    expect(cleared.cards).toBe(cardsBefore);
    expect(cleared.threads.t?.running).toEqual({});

    // Once transient state is clean, an identical same-cardSeq refresh returns the exact state reference.
    const unchanged = apply(cleared, { type: "card_changed", subId: "c1", card: waitingCard() }).state;
    expect(unchanged).toBe(cleared);
    expect(unchanged.cards).toBe(cardsBefore);

    // A genuine field change at the same cardSeq (e.g. background process cleared) must publish a new card map.
    const finishedCard = { ...waitingCard(), activeBackgroundProcesses: [] } as unknown as ThreadCard;
    const updated = apply(unchanged, { type: "card_changed", subId: "c1", card: finishedCard }).state;
    expect(updated.cards).not.toBe(cardsBefore);
    expect(updated.cards.t?.activeBackgroundProcesses).toEqual([]);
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

  it("keeps the thread's latest prompt suggestion, clears it on null and on a reset, and ignores a stale subscription", () => {
    const suggestion = { text: "Run the tests", sourceRunId: "r1", generatedAt: "2026-12-12T00:00:00Z" };
    let s = run(withSub(), { type: "prompt_suggestion", subId: "s1", threadId: "t", suggestion });
    expect(s.threads.t?.promptSuggestion).toEqual(suggestion);
    s = run(s, { type: "prompt_suggestion", subId: "stale", threadId: "t", suggestion: null });
    expect(s.threads.t?.promptSuggestion).toEqual(suggestion);
    expect(run(s, { type: "prompt_suggestion", subId: "s1", threadId: "t", suggestion: null }).threads.t?.promptSuggestion).toBeNull();
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" });
    expect(s.threads.t?.promptSuggestion).toBeNull();
  });

  it("keeps the thread's running work, replaces it whole, and drops it on an empty list, a catch-up and a reset", () => {
    const work = (revision: number, ...ids: string[]): HostFrame => ({
      type: "thread_live_work", subId: "s1", threadId: "t",
      work: { revision, total: ids.length, items: ids.map((taskId) => ({ taskId, kind: "workflow", driver: "claudeAgent", status: "running", startedAt: at, updatedAt: at })) },
    });
    const at = "2026-12-27T00:00:00Z";
    const shown = (state: HostState) => state.threads.t?.liveWork?.items.map((item) => item.taskId) ?? null;
    const s = run(withSub(), work(1, "a", "b"), work(2, "b"));
    expect(shown(s)).toEqual(["b"]);
    expect(shown(run(s, { ...work(3, "c"), subId: "stale" } as HostFrame))).toEqual(["b"]);
    expect(shown(run(s, work(3)))).toBeNull();
    // Work with an item of its own stays until that item is stored. "b" has none.
    const own: HostFrame = { ...work(3, "c"), work: { revision: 3, total: 1, items: [{ taskId: "c", itemId: "i-c", runId: "r", kind: "workflow", driver: "claudeAgent", status: "running", startedAt: at, updatedAt: at }] } } as HostFrame;
    const left = run(s, own, work(4));
    expect(left.threads.t?.endingWork?.map((item) => item.taskId)).toEqual(["c"]);
    expect(run(left, { type: "thread_caught_up", subId: "s1", threadId: "t", cursor: { epoch: "e", seq: 1 } }).threads.t?.endingWork).toBeNull();
    // Its stored item lets it go for good, also when that line later leaves the window: alone or in a batch.
    const stored = line(2, { type: "item.completed", runId: "r", item: { id: "i-c", runId: "r", type: "subagent", subagentId: "c", origin: "provider_native", driver: "claudeAgent", status: "completed", startedAt: at, updatedAt: at } });
    const note = line(3, { type: "run.finished", runId: "r", outcome: "completed" });
    expect(run(left, ev(note)).threads.t?.endingWork).toHaveLength(1);
    expect(run(left, ev(stored)).threads.t?.endingWork).toBeNull();
    expect(run(left, { type: "thread_event_batch", subId: "s1", threadId: "t", lines: [stored, note] } as unknown as HostFrame).threads.t?.endingWork).toBeNull();
    // After a reconnect the host names no work when none runs any more.
    const caughtUp: HostFrame = { type: "thread_caught_up", subId: "s1", threadId: "t", cursor: { epoch: "e", seq: 1 } };
    expect(shown(run(s, caughtUp))).toBeNull();
    expect(shown(run(s, caughtUp, work(4, "d")))).toEqual(["d"]);
    expect(shown(run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" }))).toBeNull();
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

describe("folded settled turns (Perf-R6a)", () => {
  const digest = { turnIndex: 0, runId: "r1", fromSeq: 3, toSeq: 704, omittedItems: 700, omittedBytes: 64_000, durationMs: 9_000 };
  const caughtUp = (subId: string, seq: number, extra: Record<string, unknown> = {}): HostFrame =>
    ({ type: "thread_caught_up", subId, threadId: "t", cursor: { epoch: "e1", seq }, ...extra }) as unknown as HostFrame;
  const page = (reqId: string, seqs: number[], hasMore: boolean): HostFrame =>
    ({ type: "page", reqId, threadId: "t", lines: seqs.map((seq) => line(seq, { type: "item.completed", runId: "r1", item: { type: "reasoning", id: `i${seq}` } })), hasMore }) as unknown as HostFrame;
  const folded = (): HostState => run(withSub(),
    ev(line(1, { type: "run.started", runId: "r1", inputIds: [] })), ev(line(705, { type: "run.finished", runId: "r1", outcome: "completed" })),
    caughtUp("s1", 705, { foldedTurns: [digest] }));

  it("keeps the replay's digests, keeps them across a cursor resume and drops them on a reset", () => {
    let s = folded();
    expect(s.threads.t?.foldedTurns).toEqual([digest]);
    s = run(s, caughtUp("s1", 706));
    expect(s.threads.t?.foldedTurns).toEqual([digest]);
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" });
    expect(s.threads.t?.foldedTurns).toBeUndefined();
  });

  it("expands a folded turn page by page without touching scroll-back, then forgets its digest", () => {
    const start = expandFoldedTurn(folded(), "t", "r1", "q1");
    expect(start?.frame).toEqual({ type: "read_page", reqId: "q1", threadId: "t", before: 705, limit: 500 });
    let s = start!.state;
    expect(s.threads.t?.foldPages).toEqual({ r1: { reqId: "q1", base: "q1", before: 705 } });
    // A second click while the page is out sends nothing.
    expect(expandFoldedTurn(s, "t", "r1", "q9")).toBeNull();
    const first = apply(s, page("q1", [205, 704], true));
    // The next page's id grows by its seq only: it stays short whatever the thread key or run id (reqId max 256).
    expect(first.outgoing).toEqual([{ type: "read_page", reqId: "q1:205", threadId: "t", before: 205, limit: 202 }]);
    s = first.state;
    expect(s.threads.t?.lines.map((l) => l.seq)).toEqual([1, 205, 704, 705]);
    expect(s.threads.t).toMatchObject({ hasOlder: false, pageReqId: null, loadedOlder: true, foldedTurns: [digest] });
    const last = apply(s, page("q1:205", [3, 4], true));
    expect(last.outgoing).toEqual([]);
    expect(last.state.threads.t?.lines.map((l) => l.seq)).toEqual([1, 3, 4, 205, 704, 705]);
    expect(last.state.threads.t?.foldedTurns).toBeUndefined();
    expect(last.state.threads.t?.foldPages).toBeUndefined();
    expect(last.state.threads.t?.hasOlder).toBe(false);
  });

  it("keeps a failed expansion's place so a retry reads from there", () => {
    const s = run(expandFoldedTurn(folded(), "t", "r1", "q1")!.state, { type: "error", reqId: "q1", code: "internal", message: "boom" } as unknown as HostFrame);
    expect(s.threads.t?.foldPages).toEqual({ r1: { reqId: null, base: "q1", before: 705, error: "boom" } });
    expect(s.threads.t?.pageError ?? null).toBeNull();
    expect(expandFoldedTurn(s, "t", "r1", "q2")?.frame).toMatchObject({ reqId: "q2", before: 705 });
  });

  it("ignores a turn the replay did not fold", () => {
    expect(expandFoldedTurn(folded(), "t", "r9", "q1")).toBeNull();
  });
});

describe("loading more for thread find (Perf-R6a hotfix)", () => {
  const digest = (runId: string) => ({ turnIndex: 0, runId, fromSeq: 2, toSeq: 3, omittedItems: 1, omittedBytes: 1 });
  const view = (patch: Partial<ReturnType<typeof emptyThread>>) => ({ ...emptyThread("t", "s1"), ...patch });

  it("starts every folded turn without a page in flight, newest first, failed ones included", () => {
    expect(foldedTurnsToLoad(view({}))).toEqual([]);
    expect(foldedTurnsToLoad(view({ foldedTurns: [digest("r1"), digest("r2"), digest("r3")] }))).toEqual(["r3", "r2", "r1"]);
    expect(foldedTurnsToLoad(view({
      foldedTurns: [digest("r1"), digest("r2"), digest("r3")],
      foldPages: { r1: { reqId: null, base: "q", before: 4, error: "boom" }, r3: { reqId: "q3", base: "q3", before: 4 } },
    }))).toEqual(["r2", "r1"]);
  });
});
