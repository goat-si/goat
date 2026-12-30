// Bot threads: after goat_send_to_user(result) the run's closing words ("전송했습니다.") are chatter, never a bubble
// (botNotifyDedup.ts). A thread_reset replays from a checkpoint, which carries no results; the view keeps what the
// dropped lines showed (botResultSeed) so Copy/Reply answers and the footer stay right after the replay (timeline
// bubbles: v1/seam/goat2/timeline/projectThread.botResultSeed.test.ts).
import { describe, expect, it } from "vitest";
import type { Fold } from "@goat2/contracts-rs";
import { botAnswers } from "../bot-home/botChatText.ts";
import { botDeliveredResultAt } from "../bot-home/BotLiveStatusFooter.tsx";
import { BOT_RESULT_SEED_RANGES_KEPT, botResultWatermarkSeed, createBotResultWatermarks } from "@goat2/client/bot-notify-dedup";
import { blankCard, item, line } from "./fakeHost.ts";
import { MAX_LIVE_THREAD_LINES } from "@goat2/client";
import { apply, emptyState, emptyThread, type HostState } from "./store.ts";
import type { HostFrame, LogLine } from "./wire.ts";

const AT = "2026-12-06T00:22:00.000Z";
const RESULT_AT = "2026-12-06T00:22:05.000Z";
const withSub = (): HostState => ({ ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } });
const run = (s: HostState, ...frames: HostFrame[]) => frames.reduce((acc, f) => apply(acc, f).state, s);
const ev = (l: LogLine): HostFrame => ({ type: "thread_event", subId: "s1", threadId: "t", line: l });
const fold: Fold = {
  activeRunId: "r-1", activeRunInputIds: ["i-1"], activeRunReachedEngine: true, queuedInputs: [], heldInputs: [],
  openRequests: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 1, runs: 1, items: 0 },
};
const card = blankCard("t", "bot", "GOAT Bot", AT, { botId: "main", parent: null, model: "m", cwd: "~" });
const head: LogLine[] = [
  line(1, AT, { type: "input.accepted", inputId: "i-1", from: { kind: "user" }, mode: "followup", text: "하이", clientRequestId: "k-1" } as never),
  line(2, AT, { type: "run.started", runId: "r-1", inputIds: ["i-1"], generation: 1, engineRef: null }),
  line(3, RESULT_AT, { type: "user.notified", runId: "r-1", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." } as never),
];
const replay: LogLine[] = [
  line(4, AT, { type: "checkpoint", card, fold }),
  line(5, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", "a-9", AT, { type: "assistant_message", messageId: "m-a-9", text: "전송했습니다.", streaming: false }) }),
];

describe("bot result watermark across a thread_reset", () => {
  it("keeps hiding the run's closing words in the answers and the footer after the checkpoint replay", () => {
    let s = run(withSub(), ...head.map(ev));
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" }, ...replay.map(ev));
    const view = s.threads.t!;
    expect(view.lines.map((l) => l.seq)).toEqual([4, 5]);
    expect(botAnswers(view.lines, view.botResultSeed).map((a) => a.text)).not.toContain("전송했습니다.");
    expect(botDeliveredResultAt(view.lines, view.botResultSeed)).toBe(RESULT_AT);
  });

  it("counts a result once when the replay starts at a checkpoint before it, so a later steer's answer still shows", () => {
    const tail: LogLine[] = [
      line(4, AT, { type: "checkpoint", card, fold }),
      line(5, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", "a-5", AT, { type: "assistant_message", messageId: "m-a-5", text: "확인하고 있어요.", streaming: false }) }),
      line(6, RESULT_AT, { type: "user.notified", runId: "r-1", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." } as never),
      line(7, AT, { type: "input.accepted", inputId: "i-2", from: { kind: "user" }, mode: "followup", text: "하나 더", clientRequestId: "k-2" } as never),
      line(8, AT, { type: "input.delivered", runId: "r-1", inputId: "i-2", as: "steer", outcome: "accepted" } as never),
    ];
    const second = line(9, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", "a-9", AT, { type: "assistant_message", messageId: "m-a-9", text: "두 번째 답이에요.", streaming: false }) });
    let s = run(withSub(), ...[...head.slice(0, 2), ...tail].map(ev));
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" }, ...[...tail, second].map(ev));
    const view = s.threads.t!;
    expect(botAnswers(view.lines, view.botResultSeed).map((a) => a.text)).toContain("두 번째 답이에요.");
    expect(botDeliveredResultAt(view.lines, view.botResultSeed)).toBeNull();
  });

  it("keeps an evicted result: a finished run's late closing words stay hidden after the live window trims it", () => {
    const quiet: Fold = { ...fold, activeRunId: null, activeRunInputIds: [] };
    const lines: LogLine[] = [...head, line(4, AT, { type: "run.finished", runId: "r-1", outcome: "completed" }), line(5, AT, { type: "checkpoint", card, fold: quiet })];
    for (let i = 0; i < MAX_LIVE_THREAD_LINES; i++) lines.push(line(6 + i, AT, { type: "goal.updated", goal: null } as never));
    const next = 6 + MAX_LIVE_THREAD_LINES;
    lines.push(
      line(next, AT, { type: "input.accepted", inputId: "i-3", from: { kind: "user" }, mode: "followup", text: "새 질문", clientRequestId: "k-3" } as never),
      line(next + 1, AT, { type: "run.started", runId: "r-2", inputIds: ["i-3"], generation: 2, engineRef: null }),
      // A late item of the finished run (its closing words) after the trim.
      line(next + 2, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", "a-9", AT, { type: "assistant_message", messageId: "m-a-9", text: "전송했습니다.", streaming: false }) }),
    );
    const view = run(withSub(), ...lines.map(ev)).threads.t!;
    expect(view.lines.some((l) => l.type === "user.notified")).toBe(false);
    expect(botAnswers(view.lines, view.botResultSeed).map((a) => a.text)).not.toContain("전송했습니다.");
  });

  it("keeps no seed for a thread whose log never had a user.notified line", () => {
    const s = run(withSub(), ev(head[0]!), ev(head[1]!), { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" });
    expect(s.threads.t!.botResultSeed).toBeUndefined();
  });

  it("P1-6: hides closing chatter when thread_reset replays lines with seq <= seed.throughSeq and direct hides() settles", () => {
    // Before reset: thread saw result(3), checkpoint(4), AND closing chatter answer(5), so seed.throughSeq === 5.
    let s = run(withSub(), ...head.map(ev), ...replay.map(ev));
    // thread_reset replays from checkpoint(4): [checkpoint(4), answer(5)] — all seq <= throughSeq (5)!
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" }, ...replay.map(ev));
    const view = s.threads.t!;
    expect(view.botResultSeed?.throughSeq).toBe(5);
    expect(view.lines.map((l) => l.seq)).toEqual([4, 5]);
    expect(createBotResultWatermarks(view.botResultSeed).hides("r-1")).toBe(true);
    expect(botAnswers(view.lines, view.botResultSeed).map((a) => a.text)).not.toContain("전송했습니다.");
    expect(botDeliveredResultAt(view.lines, view.botResultSeed)).toBe(RESULT_AT);
  });

  it("P1-6: keeps pre-result assistant_message visible when <= throughSeq replay starts before user.notified (no steer)", () => {
    const preAndPost: LogLine[] = [
      line(3, AT, { type: "checkpoint", card, fold }),
      line(4, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", "a-4", AT, { type: "assistant_message", messageId: "m-a-4", text: "확인하고 있어요.", streaming: false }) }),
      line(5, RESULT_AT, { type: "user.notified", runId: "r-1", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." } as never),
      line(6, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", "a-6", AT, { type: "assistant_message", messageId: "m-a-6", text: "전송했습니다.", streaming: false }) }),
    ];
    let s = run(withSub(), ...head.slice(0, 2).map(ev), ...preAndPost.map(ev));
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" }, ...preAndPost.map(ev));
    const view = s.threads.t!;
    const texts = botAnswers(view.lines, view.botResultSeed).map((a) => a.text);
    expect(texts).toContain("확인하고 있어요.");
    expect(texts).toContain("안녕하세요! GOAT입니다.");
    expect(texts).not.toContain("전송했습니다.");
  });
});

describe("bot result watermark: per-result seq ranges in the carried seed", () => {
  const say = (seq: number, id: string, text: string) =>
    line(seq, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", id, AT, { type: "assistant_message", messageId: "m-" + id, text, streaming: false }) });
  const notified = (seq: number, text: string) =>
    line(seq, RESULT_AT, { type: "user.notified", runId: "r-1", kind: "result", source: "session", text } as never);

  it("hides closing words a mid-turn replay repeats after a result, before the seed joins, and still shows a steer's answer", () => {
    const replayed: LogLine[] = [
      line(4, AT, { type: "checkpoint", card, fold }),
      say(5, "a-5", "전송했습니다."),
      line(6, AT, { type: "input.accepted", inputId: "i-2", from: { kind: "user" }, mode: "followup", text: "하나 더", clientRequestId: "k-2" } as never),
      line(7, AT, { type: "input.delivered", runId: "r-1", inputId: "i-2", as: "steer", outcome: "accepted" } as never),
      say(8, "a-8", "두 번째 답이에요."),
      notified(9, "두 번째 결과예요."),
      say(10, "a-10", "Sent."),
    ];
    let s = run(withSub(), ...[...head, ...replayed].map(ev));
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" }, ...replayed.map(ev));
    const view = s.threads.t!;
    expect(view.botResultSeed?.throughSeq).toBe(10);
    const texts = botAnswers(view.lines, view.botResultSeed).map((a) => a.text);
    expect(texts).not.toContain("전송했습니다.");
    expect(texts).toContain("두 번째 답이에요.");
    expect(texts).toContain("두 번째 결과예요.");
    expect(texts).not.toContain("Sent.");
  });

  const steers = (from: number, count: number, withCheckpoints = false) => {
    const out: LogLine[] = [];
    let seq = from;
    for (let i = 0; i < count; i++) {
      out.push(line(seq++, AT, { type: "input.accepted", inputId: "s-" + i, from: { kind: "user" }, mode: "followup", text: "more " + i, clientRequestId: "ks-" + i } as never));
      out.push(line(seq++, AT, { type: "input.delivered", runId: "r-1", inputId: "s-" + i, as: "steer", outcome: "accepted" } as never));
      out.push(notified(seq++, "result " + i));
      if (withCheckpoints) out.push(line(seq++, AT, { type: "checkpoint", card, fold }));
    }
    return out;
  };

  it("keeps every span a replay from the latest checkpoint can reach, however many steers the run took since", () => {
    // A checkpoint right after the first result, then nine more steer/result rounds in the same run.
    const replayed: LogLine[] = [line(4, AT, { type: "checkpoint", card, fold }), say(5, "a-5", "전송했습니다."), ...steers(6, 9)];
    let s = run(withSub(), ...[...head, ...replayed].map(ev));
    s = run(s, { type: "thread_reset", subId: "s1", threadId: "t", reason: "too_far_behind", epoch: "e" }, ...replayed.map(ev));
    const view = s.threads.t!;
    expect(botAnswers(view.lines, view.botResultSeed).map((a) => a.text)).not.toContain("전송했습니다.");
  });

  it("drops spans that ended before the latest checkpoint, so a long steered run carries a bounded seed", () => {
    const lines: LogLine[] = [...head, ...steers(4, 20, true)];
    const seed = botResultWatermarkSeed(undefined, lines)!;
    const ranges = seed.runs.find((r) => r.runId === "r-1")?.hiddenRanges ?? [];
    const lastCheckpoint = lines.filter((l) => l.type === "checkpoint").at(-1)!.seq;
    expect(ranges.every(([, end]) => end === null || end > lastCheckpoint)).toBe(true);
    expect(ranges.length).toBeLessThanOrEqual(2);
    expect(ranges.at(-1)?.[1]).toBeNull();
  });

  it("caps the spans a run without checkpoints carries", () => {
    const seed = botResultWatermarkSeed(undefined, [...head, ...steers(4, BOT_RESULT_SEED_RANGES_KEPT + 10)])!;
    expect(seed.runs.find((r) => r.runId === "r-1")?.hiddenRanges?.length).toBe(BOT_RESULT_SEED_RANGES_KEPT);
  });
});

it.each([":mark[NO_REPLY]{rank=1}", " `NO_REPLY` ", 'NO_REPLY\n::browser-complete{title="Done"}'])("the silent session notice %s leaves the next answer visible", (text) => {
  const lines = head.map((l) => l.type === "user.notified" ? { ...l, text } : l);
  expect(botDeliveredResultAt(lines)).toBeNull();
  expect(botAnswers([...lines, ...replay]).map((answer) => answer.text)).toEqual(["전송했습니다."]);
});
