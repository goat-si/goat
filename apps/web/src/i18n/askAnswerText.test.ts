// The quiet line of a request in the thread timeline: an approval has its own words, and the answered line is translated
// like the waiting one. The chosen option and the person's own words stay as they are.
import { afterEach, expect, it } from "vitest";
import { line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";
import { localizeAskAnswer } from "./askAnswerText.ts";
import { loadWebLocale, setWebLocaleForTest, SUPPORTED_WEB_LOCALES, type WebLocale } from "./index.ts";

afterEach(() => setWebLocaleForTest(null));

const at = "2026-12-25T00:00:00.000Z";
async function noticeOf(locale: WebLocale, kind: string, resolved?: Record<string, unknown>): Promise<string> {
  await loadWebLocale(locale);
  setWebLocaleForTest(locale);
  const lines: LogLine[] = [line(1, at, { type: "request.opened", requestId: "rq", runId: null, itemId: null, kind, summary: "Run the e2e suite?", options: [{ id: "yes", label: "Merge", consequence: "" }] } as never)];
  if (resolved) lines.push(line(2, at, { type: "request.resolved", requestId: "rq", ...resolved } as never));
  const notice = projectGoat2Thread({ threadId: "t", lines, streaming: {} }).visibleTurnItems.find((row) => row.item.type === "system_notice");
  return (notice?.item as { message: string }).message;
}

it("calls an approval an approval, waiting and answered", async () => {
  expect(await noticeOf("en", "approval")).toBe("Approval request: Run the e2e suite? · waiting");
  expect(await noticeOf("ko", "approval")).toBe("승인 요청: Run the e2e suite? · 대기 중");
  expect(await noticeOf("ko", "approval", { outcome: "accept" })).toBe("승인 요청: Run the e2e suite? · 승인함");
});

it("translates the answered line of a question and keeps the answer itself", async () => {
  expect(await noticeOf("en", "decision", { outcome: "decided", optionId: "yes" })).toBe("Asked: Run the e2e suite? · Answered: Merge");
  expect(await noticeOf("ko", "decision", { outcome: "decided", optionId: "yes" })).toBe("질문: Run the e2e suite? · 답변: Merge");
  expect(await noticeOf("ko", "question", { outcome: "cancel" })).toBe("질문: Run the e2e suite? · 답하지 않고 닫음");
});

it.each([
  [{ outcome: "expired", text: "expired unanswered" }, "Expired", "만료됨"],
  [{ outcome: "withdrawn" }, "Withdrawn", "철회됨"],
  [{ outcome: "cancel" }, "Dismissed", "답하지 않고 닫음"],
  [{ outcome: "cancel", text: "the run ended" }, "Question closed", "질문 종료됨"],
  [{ outcome: "decline" }, "Declined", "거절함"],
  [{ outcome: "from_the_future" }, "Question closed", "질문 종료됨"],
])("says how a question ended without an answer: %j", async (resolved, en, ko) => {
  for (const kind of ["question", "decision"]) {
    expect(await noticeOf("en", kind, resolved)).toBe("Asked: Run the e2e suite? · " + en);
    expect(await noticeOf("ko", kind, resolved)).toBe("질문: Run the e2e suite? · " + ko);
  }
});

it("leaves an approval, a secret and a handoff as they were", async () => {
  expect(await noticeOf("en", "approval", { outcome: "expired" })).toBe("Approval request: Run the e2e suite? · Closed");
  expect(await noticeOf("en", "approval", { outcome: "cancel", text: "the run ended" })).toBe("Approval request: Run the e2e suite? · Dismissed");
  expect(await noticeOf("en", "secret", { outcome: "expired" })).toContain("expired");
  expect(await noticeOf("en", "handoff", { outcome: "cancel", text: "the run ended" })).toContain("cancelled");
});

it("shows a number as the answer and the reason as a note", async () => {
  // Question with ids: the reason stood in the place of the answer.
  const n = { outcome: "answered", answers: { n: 7 }, text: "Seven are free" };
  expect(await noticeOf("en", "question", n)).toBe("Asked: Run the e2e suite? · Answered: 7 · Note: Seven are free");
  expect(await noticeOf("ko", "question", n)).toBe("질문: Run the e2e suite? · 답변: 7 · 참고: Seven are free");
  expect(await noticeOf("ko", "question", { outcome: "answered", answers: { n: null }, text: "Nobody knows" })).toBe("질문: Run the e2e suite? · 답변함 · 참고: Nobody knows");
  expect(await noticeOf("en", "question", { outcome: "answered", answers: { ask_1: "Canary" }, text: "Canary\n- note: It is free" })).toBe("Asked: Run the e2e suite? · Answered: Canary · Note: It is free");
});

it("has every answer in every language", async () => {
  for (const locale of SUPPORTED_WEB_LOCALES.filter((name) => name !== "en")) {
    await loadWebLocale(locale);
    for (const answer of ["Approved", "Approved for this session", "Always allowed", "Declined", "Dismissed", "Resent", "Dropped", "Answered", "Closed", "Expired", "Withdrawn", "Question closed", "Answered: x", "Answered\n- note: x", "Answered: x\n- note: y"]) {
      expect(localizeAskAnswer(answer, locale), locale + " " + answer).not.toBe(answer);
      expect(localizeAskAnswer(answer, "en")).toBe(answer.replace("\n- note: ", " · Note: "));
      expect(localizeAskAnswer(answer, locale)).not.toContain("- note:");
    }
  }
});
