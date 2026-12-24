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

it("has every answer in every language", async () => {
  for (const locale of SUPPORTED_WEB_LOCALES.filter((name) => name !== "en")) {
    await loadWebLocale(locale);
    for (const answer of ["Approved", "Approved for this session", "Always allowed", "Declined", "Dismissed", "Resent", "Dropped", "Answered", "Closed", "Answered: x"]) {
      expect(localizeAskAnswer(answer, locale), locale + " " + answer).not.toBe(answer);
      expect(localizeAskAnswer(answer, "en")).toBe(answer);
    }
  }
});
