import { describe, expect, it } from "vitest";
import { item } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { projectGoat2Lines } from "../timeline/projectThread.ts";
import { deriveMessagesTimelineRows } from "../timeline/messages-timeline/deriveRows.ts";
import type { MessagesTimelineRow } from "../timeline/messages-timeline/types.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { workSummary } from "../timeline/BotWorkRow.tsx";
import { botChatRows } from "./botChatRows.ts";
import { botWorkItems, botWorkNotices, type WorkTitles } from "./botWorkNotices.ts";

const at = (seq: number) => new Date(Date.UTC(2026, 11, 26, 3, 0, seq)).toISOString();
const line = (seq: number, event: Record<string, unknown>) => ({ v: 1, seq, at: at(seq), ...event }) as unknown as LogLine;
const reported = (seq: number, child: string, summary: string, status = "completed", run = "run-" + child) =>
  line(seq, { type: "child.reported", childThreadId: child, childRunId: run, status, summary, childCursor: { epoch: "e", seq } });
const told = (seq: number, text: string, extra: Record<string, unknown> = {}) =>
  line(seq, { type: "user.notified", runId: null, kind: "result", source: "fallback", text, ...extra });
const named = (seq: number, child: string, title: string, words: string, state = "completed", run = "run-" + child) =>
  told(seq, `${title} 완료: ${words}`, { work: { kind: "child", title, state, threadId: child, runId: run } });
const said = (seq: number, text: string) =>
  line(seq, { type: "item.completed", runId: "r-" + seq, engineLocator: null, item: item("t-main", "r-" + seq, "a-" + seq, at(seq), { type: "assistant_message", messageId: "a-" + seq, text, streaming: false } as never) });

/** The bot chat's rows for a log, as the timeline derives them. */
function rowsOf(lines: LogLine[], titles?: WorkTitles): MessagesTimelineRow[] {
  const projected = projectGoat2Lines("t-main", lines, undefined, undefined, true);
  const rows = deriveMessagesTimelineRows({
    timelineEntries: deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] }),
    isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false,
  } as never);
  return botChatRows(rows, () => false, true, botWorkNotices(lines, titles));
}
/** "work(title:state, ...)" for a folded row, the words for a message. */
const shown = (rows: MessagesTimelineRow[]) => rows.flatMap((row) =>
  row.kind === "bot-work" ? ["work(" + botWorkItems(row.results).map(({ latest, earlier }) => latest.title + ":" + latest.state + (earlier.length ? "+" + earlier.length : "")).join(", ") + ")"]
    : row.kind === "message" ? [row.message.text] : []);

const SHA = "b7528d1e8805a3db66bb2d68c1b3aa9fc409cca9";
const LONG = `독립 검토 완료. 커밋 ${SHA} 기준. [PR #568](https://github.com/acme/app/pull/568)\n\n` + "세부 기록 ".repeat(120) + "끝";
const cut = (text: string) => Array.from(text).slice(0, 239).join("") + "…";

describe("bot chat work results", () => {
  it("makes one item of a work's progress and its completion", () => {
    const lines = [
      reported(1, "thr-a", "절반 끝났습니다.", "completed", "run-1"), named(2, "thr-a", "빌드 점검", "절반 끝났습니다.", "completed", "run-1"),
      reported(3, "thr-a", "모두 통과했습니다.", "completed", "run-2"), named(4, "thr-a", "빌드 점검", "모두 통과했습니다.", "completed", "run-2"),
    ];
    const rows = rowsOf(lines);
    expect(shown(rows)).toEqual(["work(빌드 점검:done+1)"]);
    const [row] = rows;
    const [only] = row?.kind === "bot-work" ? botWorkItems(row.results) : [];
    expect([only?.latest.report, only?.earlier[0]?.report]).toEqual(["모두 통과했습니다.", "절반 끝났습니다."]);
  });

  it("puts results of different works that follow each other in one row", () => {
    expect(shown(rowsOf([named(1, "thr-a", "가", "됨"), named(2, "thr-b", "나", "안 됨", "failed"), named(3, "thr-c", "다", "됨")]))).toEqual(["work(가:done, 나:failed, 다:done)"]);
  });

  it("keeps an answer between results visible and in its place", () => {
    expect(shown(rowsOf([named(1, "thr-a", "가", "됨"), named(2, "thr-b", "나", "됨"), said(3, "다시 검증하겠습니다."), named(4, "thr-c", "다", "됨"), said(5, "끝났습니다.")])))
      .toEqual(["work(가:done, 나:done)", "다시 검증하겠습니다.", "work(다:done)", "끝났습니다."]);
  });

  it("keeps the whole report of a cut line and shortens only the summary", () => {
    const lines = [reported(1, "thr-a", LONG), named(2, "thr-a", "#568 검토", cut(LONG))];
    const result = [...botWorkNotices(lines).values()][0]!;
    expect(result.report).toBe(LONG);
    expect(workSummary(result)).toBe("독립 검토 완료. 커밋 b7528d1 기준. PR #568");
  });

  it("shows no secret of a report, which the log keeps as the worker wrote it", () => {
    const secret = "ghp_" + "abcdefghijklmnopqrstuvwxyz1234567890".slice(0, 36);
    const lines = [reported(1, "thr-a", "토큰은 " + secret + " 입니다."), named(2, "thr-a", "가", "토큰은 [REDACTED] 입니다.")];
    const [result] = [...botWorkNotices(lines).values()];
    expect(result?.report).toContain("토큰은");
    expect(result?.report).not.toContain(secret);
  });

  it("folds a stored line that names no work when it repeats a report", () => {
    const lines = [reported(1, "thr-a", LONG), told(2, "ima2-gen · #568 검토 finished: " + cut(LONG)), reported(3, "thr-b", "빌드가 깨졌습니다.", "failed"), told(4, "#570 검토 failed: 빌드가 깨졌습니다.")];
    expect(shown(rowsOf(lines))).toEqual(["work(ima2-gen · #568 검토:done, #570 검토:failed)"]);
    expect([...botWorkNotices(lines).values()].map((result) => [result.threadId, result.report.length])).toEqual([["thr-a", LONG.length], ["thr-b", 10]]);
  });

  it("folds a stored line whose report is not loaded by the worker's title, and leaves any other words a message", () => {
    const line = told(2, "#568 검토 finished: 통과");
    expect(shown(rowsOf([line]))).toEqual(["#568 검토 finished: 통과"]);
    expect(shown(rowsOf([line], { "thr-a": { title: "#568 검토" } }))).toEqual(["work(#568 검토:done)"]);
    const answer = told(3, "The migration finished: all rows moved", { source: "session" });
    expect(shown(rowsOf([reported(1, "thr-a", "all rows moved"), answer]))).toEqual(["The migration finished: all rows moved"]);
  });

  it("opens no thread when two workers said the same", () => {
    const lines = [reported(1, "thr-a", "Done."), reported(2, "thr-b", "Done."), told(3, "Second finished: Done.")];
    expect([...botWorkNotices(lines).values()][0]?.threadId).toBeNull();
    expect([...botWorkNotices(lines, { "thr-b": { title: "Second" } }).values()][0]?.threadId).toBe("thr-b");
  });

  it("keeps a result that asks the person on a row of its own, and a footer that asks nothing out of the report", () => {
    const ask = "막혔습니다.\n\nNEEDS INPUT: 어느 지역에 배포할까요?";
    const lines = [reported(1, "thr-a", "됨\nNEEDS INPUT: none"), named(2, "thr-a", "가", "됨"), reported(3, "thr-b", ask), named(4, "thr-b", "나", ask), named(5, "thr-c", "다", "됨")];
    expect(shown(rowsOf(lines))).toEqual(["work(가:done)", "work(나:done)", "work(다:done)"]);
    const [first, second] = [...botWorkNotices(lines).values()];
    expect([first?.report, first?.ask, second?.ask]).toEqual(["됨", null, "어느 지역에 배포할까요?"]);
    expect(workSummary(second!)).toBe("어느 지역에 배포할까요?");
  });

  it("folds a schedule's own line and never the answer of its run", () => {
    const lines = [told(1, "Scheduled task '아침 점검' failed: run failed"), told(2, "오늘 일정은 두 개입니다.")];
    expect(shown(rowsOf(lines))).toEqual(["work(아침 점검:failed)", "오늘 일정은 두 개입니다."]);
  });

  it("groups the same after a reload as line by line", () => {
    const lines = [reported(1, "thr-a", "하나"), named(2, "thr-a", "가", "하나"), named(3, "thr-b", "나", "둘"), said(4, "확인했습니다."), named(5, "thr-a", "가", "셋")];
    let live: string[] = [];
    for (let count = 1; count <= lines.length; count++) live = shown(rowsOf(lines.slice(0, count)));
    expect(live).toEqual(shown(rowsOf(lines)));
    expect(live).toEqual(["work(가:done, 나:done)", "확인했습니다.", "work(가:done)"]);
  });

  it("shows each line as its own message while find is open", () => {
    const lines = [named(1, "thr-a", "가", "됨"), named(2, "thr-b", "나", "됨")];
    const rows = [{ kind: "message", id: "x", message: { id: "notify:1", role: "assistant" } }, { kind: "message", id: "y", message: { id: "notify:2", role: "assistant" } }];
    expect(botChatRows(rows, () => false, false, botWorkNotices(lines))).toBe(rows);
  });
});
