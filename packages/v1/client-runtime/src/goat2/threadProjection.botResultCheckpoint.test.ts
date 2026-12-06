// Bot threads: after goat_send_to_user(result) the run's closing words ("전송했습니다.") are chatter, never a bubble
// (threadProjectionUserNotified.ts). A checkpoint carries no results, so a thread_reset (whose replay starts at a
// checkpoint) or a trimmed log must not lose that watermark and show the closing words again.
import { describe, expect, it } from "@effect/vitest";
import type { Fold, LogLine, ThreadCard } from "@goat2/contracts-rs";

import {
  applyThreadEvents,
  applyThreadReset,
  emptyThreadState,
  MAX_IN_MEMORY_THREAD_LINES,
  projectGoat2Thread,
  type Goat2ThreadState,
} from "./threadProjection.ts";
import { goat2PostResultRunIds, goat2ResultWatermarkSeed, SEED_RANGES_KEPT } from "./threadProjectionUserNotified.ts";

const AT = "2026-12-06T00:22:00.000Z";
const TID = "t-bot";
const line = (seq: number, body: Record<string, unknown>): LogLine => ({ ...body, v: 1, seq, at: AT }) as LogLine;

const card = {
  id: TID, kind: "bot", title: "GOAT Bot", projectId: null, botId: "main", parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null, status: "running", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: AT, epoch: "ep-1", appliedSeq: 4, cardSeq: 1,
} as unknown as ThreadCard;
const fold = (inputIds: string[]): Fold => ({
  activeRunId: "run-1", activeRunStartedAt: AT, activeRunInputIds: inputIds, activeRunReachedEngine: true,
  queuedInputs: [], heldInputs: [], openRequests: [], runningChildIds: [], lastRunOutcome: null,
  counters: { runs: 1, items: 0, inputs: 1 },
});
const assistant = (id: string, ordinal: number, text: string) => ({
  id, threadId: TID, runId: "run-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal, status: "completed", title: null, startedAt: AT, completedAt: AT, updatedAt: AT,
  type: "assistant_message", messageId: "m-" + id, text, streaming: false,
});

const created = line(1, {
  type: "thread.created", kind: "bot", title: "GOAT Bot", projectId: null, botId: "main", parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
  followUpMode: "steer",
});
const accepted = (seq: number, inputId: string, text: string) =>
  line(seq, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text, clientRequestId: "k-" + inputId });
const started = line(3, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null });
const result = line(4, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." });
const chatter = (seq: number) => line(seq, { type: "item.completed", runId: "run-1", item: assistant("a-9", 9, "전송했습니다."), engineLocator: null });

const apply = (state: Goat2ThreadState, lines: LogLine[]) => applyThreadEvents(state, TID, lines);
const shownTexts = (state: Goat2ThreadState) => projectGoat2Thread(state).messages.map((message) => message.text);

describe("bot result watermark past a checkpoint", () => {
  it("keeps hiding the run's closing words after a thread_reset replays from a checkpoint", () => {
    let state = apply(emptyThreadState(TID), [created, accepted(2, "in-1", "하이"), started, result]);
    expect(shownTexts(state)).toContain("안녕하세요! GOAT입니다.");
    // The phone was away too long: the host drops the client's lines and replays from its latest checkpoint.
    state = applyThreadReset(state, { type: "thread_reset", subId: "s", threadId: TID, reason: "too_far_behind", epoch: "ep-1" });
    state = apply(state, [line(5, { type: "checkpoint", card, fold: fold(["in-1"]) }), chatter(6)]);
    expect(shownTexts(state)).not.toContain("전송했습니다.");
    expect(goat2PostResultRunIds(state.lines, state.checkpointFold, state.resultWatermarkSeed).has("run-1")).toBe(true);
  });

  it("still shows the run's words when a message was steered in after the result (it is owed its own answer)", () => {
    let state = apply(emptyThreadState(TID), [created, accepted(2, "in-1", "하이"), started, result]);
    state = applyThreadReset(state, { type: "thread_reset", subId: "s", threadId: TID, reason: "too_far_behind", epoch: "ep-1" });
    state = apply(state, [
      line(5, { type: "checkpoint", card, fold: fold(["in-1"]) }),
      accepted(6, "in-2", "하나 더"),
      line(7, { type: "input.delivered", runId: "run-1", inputId: "in-2", as: "steer", outcome: "accepted" }),
      line(8, { type: "item.completed", runId: "run-1", item: assistant("a-10", 10, "두 번째 답이에요."), engineLocator: null }),
    ]);
    expect(shownTexts(state)).toContain("두 번째 답이에요.");
  });

  it("counts a result once when the replay starts at a checkpoint before it, so a later steer's answer still shows", () => {
    const working = line(5, { type: "item.completed", runId: "run-1", item: assistant("a-5", 5, "확인하고 있어요."), engineLocator: null });
    const tail = [
      line(4, { type: "checkpoint", card, fold: fold(["in-1"]) }),
      working,
      line(6, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." }),
      accepted(7, "in-2", "하나 더"),
      line(8, { type: "input.delivered", runId: "run-1", inputId: "in-2", as: "steer", outcome: "accepted" }),
    ];
    let state = apply(emptyThreadState(TID), [created, accepted(2, "in-1", "하이"), started, ...tail]);
    state = applyThreadReset(state, { type: "thread_reset", subId: "s", threadId: TID, reason: "too_far_behind", epoch: "ep-1" });
    // The host replays from the checkpoint before the result: the result and the steer come again.
    state = apply(state, [...tail, line(9, { type: "item.completed", runId: "run-1", item: assistant("a-9", 9, "두 번째 답이에요."), engineLocator: null })]);
    const shown = shownTexts(state);
    expect(shown).toContain("확인하고 있어요.");
    expect(shown).toContain("두 번째 답이에요.");
    expect(goat2PostResultRunIds(state.lines, state.checkpointFold, state.resultWatermarkSeed).has("run-1")).toBe(false);
  });

  it("hides closing words a mid-turn replay repeats after a result, before the carried seed joins, and still shows a steer's answer", () => {
    const say = (seq: number, id: string, text: string) =>
      line(seq, { type: "item.completed", runId: "run-1", item: assistant(id, seq, text), engineLocator: null });
    const notified = (seq: number, text: string) =>
      line(seq, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text });
    // The run delivers its first result, closes its turn, then the person steers in a second message that is owed
    // its own answer; the run answers it and closes again. Every line here is inside the seed a reset carries.
    const replayed = [
      line(5, { type: "checkpoint", card, fold: fold(["in-1"]) }),
      say(6, "a-6", "전송했습니다."),
      accepted(7, "in-2", "하나 더"),
      line(8, { type: "input.delivered", runId: "run-1", inputId: "in-2", as: "steer", outcome: "accepted" }),
      say(9, "a-9", "두 번째 답이에요."),
      notified(10, "두 번째 결과예요."),
      say(11, "a-11", "Sent."),
    ];
    let state = apply(emptyThreadState(TID), [created, accepted(2, "in-1", "하이"), started, result, ...replayed]);
    // The host replays from the checkpoint after the first result: every replayed seq is <= the seed's throughSeq.
    state = applyThreadReset(state, { type: "thread_reset", subId: "s", threadId: TID, reason: "too_far_behind", epoch: "ep-1" });
    expect(state.resultWatermarkSeed?.throughSeq).toBe(11);
    state = apply(state, replayed);
    const shown = shownTexts(state);
    expect(shown).not.toContain("전송했습니다.");
    expect(shown).toContain("두 번째 답이에요.");
    expect(shown).toContain("두 번째 결과예요.");
    expect(shown).not.toContain("Sent.");
  });

  it("shows the run's words again once a message steered in after the replay is owed its answer", () => {
    const replayed = [
      line(5, { type: "checkpoint", card, fold: fold(["in-1"]) }),
      line(6, { type: "item.completed", runId: "run-1", item: assistant("a-6", 6, "전송했습니다."), engineLocator: null }),
    ];
    let state = apply(emptyThreadState(TID), [created, accepted(2, "in-1", "하이"), started, result, ...replayed]);
    state = applyThreadReset(state, { type: "thread_reset", subId: "s", threadId: TID, reason: "too_far_behind", epoch: "ep-1" });
    state = apply(state, [
      ...replayed,
      accepted(7, "in-3", "새 질문"),
      line(8, { type: "input.delivered", runId: "run-1", inputId: "in-3", as: "steer", outcome: "accepted" }),
      line(9, { type: "item.completed", runId: "run-1", item: assistant("a-9", 9, "새 질문에 답할게요."), engineLocator: null }),
    ]);
    const shown = shownTexts(state);
    expect(shown).not.toContain("전송했습니다.");
    expect(shown).toContain("새 질문에 답할게요.");
  });

  const steers = (from: number, count: number, withCheckpoints = false) => {
    const out: LogLine[] = [];
    let seq = from;
    for (let i = 0; i < count; i++) {
      out.push(accepted(seq++, "s-" + i, "more " + i));
      out.push(line(seq++, { type: "input.delivered", runId: "run-1", inputId: "s-" + i, as: "steer", outcome: "accepted" }));
      out.push(line(seq++, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "result " + i }));
      if (withCheckpoints) out.push(line(seq++, { type: "checkpoint", card, fold: fold(["in-1"]) }));
    }
    return out;
  };

  it("keeps every span a replay from the latest checkpoint can reach, however many steers the run took since", () => {
    // A checkpoint right after the first result, then nine more steer/result rounds in the same run.
    const replayed = [line(5, { type: "checkpoint", card, fold: fold(["in-1"]) }), chatter(6), ...steers(7, 9)];
    let state = apply(emptyThreadState(TID), [created, accepted(2, "in-1", "하이"), started, result, ...replayed]);
    state = applyThreadReset(state, { type: "thread_reset", subId: "s", threadId: TID, reason: "too_far_behind", epoch: "ep-1" });
    state = apply(state, replayed);
    expect(shownTexts(state)).not.toContain("전송했습니다.");
  });

  it("drops spans that ended before the latest checkpoint, so a long steered run carries a bounded seed", () => {
    const lines: LogLine[] = [created, accepted(2, "in-1", "하이"), started, result, ...steers(5, 20, true)];
    const seed = goat2ResultWatermarkSeed(undefined, null, lines)!;
    const ranges = seed.runs.find((r) => r.runId === "run-1")?.hiddenRanges ?? [];
    const lastCheckpoint = lines.filter((l) => l.type === "checkpoint").at(-1)!.seq;
    expect(ranges.every(([, end]) => end === null || end > lastCheckpoint)).toBe(true);
    expect(ranges.length).toBeLessThanOrEqual(2);
    expect(ranges.at(-1)?.[1]).toBeNull();
  });

  it("caps the spans a run without checkpoints carries", () => {
    const lines: LogLine[] = [created, accepted(2, "in-1", "하이"), started, result, ...steers(5, SEED_RANGES_KEPT + 10)];
    const seed = goat2ResultWatermarkSeed(undefined, null, lines)!;
    expect(seed.runs.find((r) => r.runId === "run-1")?.hiddenRanges?.length).toBe(SEED_RANGES_KEPT);
  });

  it("keeps hiding the closing words when the result line is trimmed out of the in-memory log", () => {
    let state = apply(emptyThreadState(TID), [created, accepted(2, "in-1", "하이"), started, result]);
    // A long tool run after the result pushes the result line out of the retained window.
    const filler: LogLine[] = [];
    for (let i = 0; i < MAX_IN_MEMORY_THREAD_LINES; i++) {
      filler.push(line(5 + i, { type: "goal.updated", goal: null }));
    }
    state = apply(state, filler);
    expect(state.lines.some((l) => l.type === "user.notified")).toBe(false);
    state = apply(state, [chatter(5 + MAX_IN_MEMORY_THREAD_LINES)]);
    expect(shownTexts(state)).not.toContain("전송했습니다.");
  });
});
