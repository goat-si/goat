// Scenes "quote-reply" (the Reviewer bot's chat) and "quote-reply-thread" (the billing thread): an answer with emphasis, a
// link and a table to quote, and a message saved the old way, with the quote as > text above it (e2e/quote-reply.spec.ts).
import { item, line, type FakeWorld } from "./fakeHost.ts";
import type { LogLine } from "./wire.ts";

export const QUOTE_REPLY_ANSWER = [
  "찾았어. **시민회관 공연은 고전 원작을 바탕으로 새로 안무한 자체 버전이야.** [공연 안내](https://example.com/programs/1091)에 “원작의 정통성을 살린 재안무”라고 나와 있어.",
  "",
  "| | 시민회관 | 예술극장 |",
  "|---|---|---|",
  "| **안무** | 원작 재안무 | 해외 버전 |",
  "| **주인공** | 클라라 | 마리 |",
  "| **결말** | 꿈에서 깨어나 집으로 돌아와 | 결혼식을 올려 |",
].join("\n");

const quoted = (text: string) => text.split("\n").map((l) => (l ? "> " + l : ">")).join("\n");

export function withQuoteReply(w: FakeWorld): FakeWorld {
  for (const threadId of ["t-reviewer", "t-billing"]) {
    const t = w.threads[threadId];
    if (!t) continue;
    const at = (minute: number) => new Date(Date.parse(t.card.updatedAt) + minute * 60_000).toISOString();
    const input = (id: string, text: string): Parameters<typeof line>[2] =>
      ({ type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, clientRequestId: "demo-" + id });
    const answer = (runId: string, id: string, minute: number, text: string): Parameters<typeof line>[2] => ({
      type: "item.completed", runId, engineLocator: null,
      item: item(threadId, runId, id, at(minute), { type: "assistant_message", messageId: "m-" + id, text, streaming: false, phase: "final_answer" }),
    });
    const lines: LogLine[] = [
      line(0, at(1), input("in-q0", "두 공연 원작이 같아?")),
      line(0, at(1), { type: "run.started", runId: "run-q0", inputIds: ["in-q0"], generation: 1, engineRef: null }),
      line(0, at(2), answer("run-q0", "q0", 2, "네, 두 공연 모두 **같은 원작**에서 출발해. 안무와 결말이 달라.")),
      line(0, at(2), { type: "run.finished", runId: "run-q0", outcome: "completed" }),
      line(0, at(3), input("in-q1", quoted("네, 두 공연 모두 **같은 원작**에서 출발해. 안무와 결말이 달라.") + "\n\n어떻게 다른지 표로 보여줘.")),
      line(0, at(3), { type: "run.started", runId: "run-q1", inputIds: ["in-q1"], generation: 1, engineRef: null }),
      line(0, at(4), answer("run-q1", "q1", 4, QUOTE_REPLY_ANSWER)),
      line(0, at(4), { type: "run.finished", runId: "run-q1", outcome: "completed" }),
    ];
    t.lines = [...t.lines.filter((l) => l.type === "thread.created"), ...lines].map((l, n) => ({ ...l, seq: n + 1 }));
    t.card = { ...t.card, status: "idle", updatedAt: at(4), appliedSeq: t.lines.length, needsYou: null };
    delete t.card.activeRunId;
  }
  return w;
}
