// Bot timeline bubbles across a thread_reset: the replay starts at a checkpoint, which carries no results, so the
// view's botResultSeed (host/botNotifyDedup.ts) keeps the run's closing words ("전송했습니다.") hidden, counts a
// replayed result once, and still shows the answer to a message steered in after the result.
import { describe, expect, it } from "vitest";
import type { Fold } from "@goat2/contracts-rs";
import { blankCard, item, line } from "../../../../host/fakeHost.ts";
import { apply, emptyState, emptyThread, type HostState, type ThreadView } from "../../../../host/store.ts";
import type { HostFrame, LogLine } from "../../../../host/wire.ts";
import { projectGoat2Thread } from "./projectThread.ts";

const AT = "2026-12-06T00:22:00.000Z";
const withSub = (): HostState => ({ ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } });
const run = (s: HostState, ...frames: HostFrame[]) => frames.reduce((acc, f) => apply(acc, f).state, s);
const ev = (l: LogLine): HostFrame => ({ type: "thread_event", subId: "s1", threadId: "t", line: l });
const reset: HostFrame = { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" };
const fold: Fold = {
  activeRunId: "r-1", activeRunInputIds: ["i-1"], activeRunReachedEngine: true, queuedInputs: [], heldInputs: [],
  openRequests: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 1, runs: 1, items: 0 },
};
const card = blankCard("t", "bot", "GOAT Bot", AT, { botId: "main", parent: null, model: "m", cwd: "~" });
const accepted = (seq: number, inputId: string, text: string) =>
  line(seq, AT, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text, clientRequestId: "k-" + inputId } as never);
const answer = (seq: number, id: string, text: string) =>
  line(seq, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", id, AT, { type: "assistant_message", messageId: "m-" + id, text, streaming: false }) });
const started = line(2, AT, { type: "run.started", runId: "r-1", inputIds: ["i-1"], generation: 1, engineRef: null });
const checkpoint = (seq: number) => line(seq, AT, { type: "checkpoint", card, fold });
const result = (seq: number) => line(seq, AT, { type: "user.notified", runId: "r-1", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." } as never);
const bubbles = (view: ThreadView) =>
  projectGoat2Thread({ threadId: "t", lines: view.lines, streaming: {}, isBotThread: true, botResultSeed: view.botResultSeed })
    .visibleTurnItems.filter((r) => r.item.type === "assistant_message")
    .map((r) => (r.item.type === "assistant_message" ? r.item.text : ""));

describe("bot timeline bubbles across a thread_reset", () => {
  it("keeps the closing words hidden when the replay starts after the result", () => {
    let s = run(withSub(), ...[accepted(1, "i-1", "하이"), started, result(3)].map(ev));
    s = run(s, reset, ...[checkpoint(4), answer(5, "a-9", "전송했습니다.")].map(ev));
    expect(bubbles(s.threads.t!)).not.toContain("전송했습니다.");
  });

  it("counts a replayed result once, so words before it and a later steer's answer still show", () => {
    const tail = [checkpoint(3), answer(4, "a-4", "확인하고 있어요."), result(5), accepted(6, "i-2", "하나 더"),
      line(7, AT, { type: "input.delivered", runId: "r-1", inputId: "i-2", as: "steer", outcome: "accepted" } as never)];
    let s = run(withSub(), ...[accepted(1, "i-1", "하이"), started, ...tail].map(ev));
    s = run(s, reset, ...[...tail, answer(8, "a-8", "두 번째 답이에요.")].map(ev));
    const shown = bubbles(s.threads.t!);
    expect(shown).toContain("확인하고 있어요.");
    expect(shown).toContain("두 번째 답이에요.");
  });
});
