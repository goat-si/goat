// Bot chat: the results of the bot's workers as a person sees them in Chromium. Closed they are one line each or one line
// together, opened they hold the whole report, and a result that comes in closes nothing and moves nothing.
import { act, createElement } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotChat } from "../app/BotChat.tsx";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
vi.setConfig({ testTimeout: 60_000, expect: { poll: { timeout: 15_000 } } });

/** The timeline keeps what is open for each thread, so each test has its own. */
let opened = 0;
const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  setWebLocaleForTest(null);
  document.documentElement.classList.remove("dark");
  document.body.replaceChildren();
});

const SHA = "4c1e9a70b2d85f36c7a90e1db4f28a6530cde917";
const REPORT = `읽기 전용 검토를 마쳤습니다. 커밋 ${SHA} 기준이며 [PR #218](https://github.com/acme/photo-app/pull/218)이 main에 반영됐습니다.\n\n- 새 클론에서 전체 테스트 412개 통과\n- 병합 부모 두 개 확인\n- 남은 위험 없음\n\n\`\`\`\npnpm test\n412 passed\n\`\`\``;
const at = (seq: number) => new Date(Date.UTC(2026, 11, 26, 3, seq, 0)).toISOString();
const cut = (text: string) => { const chars = Array.from(text); return chars.length <= 240 ? text : chars.slice(0, 239).join("") + "…"; };
const said = (seq: number, text: string): LogLine[] => [
  line(seq, at(seq), { type: "run.started", runId: "r-" + seq, inputIds: [], generation: 1, engineRef: null } as never),
  line(seq + 1, at(seq), { type: "item.completed", runId: "r-" + seq, engineLocator: null, item: item("t-main", "r-" + seq, "a-" + seq, at(seq), { type: "assistant_message", messageId: "a-" + seq, text, streaming: false } as never) } as never),
  line(seq + 2, at(seq), { type: "run.finished", runId: "r-" + seq, outcome: "completed" } as never),
];
const WORDS: Record<string, string> = { completed: "완료", failed: "실패" };
const result = (seq: number, thread: string, title: string, report: string, status = "completed"): LogLine[] => [
  line(seq, at(seq), { type: "child.reported", childThreadId: thread, childRunId: "run-" + seq, status, summary: report, childCursor: { epoch: "e", seq } } as never),
  line(seq + 1, at(seq), { type: "user.notified", runId: null, kind: "result", source: "fallback", text: `${title} ${WORDS[status]}: ${cut(report)}`, work: { kind: "child", title, state: status, threadId: thread, runId: "run-" + seq } } as never),
];
/** The same as an older host wrote it: English, and only text. */
const stored = (seq: number, thread: string, title: string, report: string, status = "completed"): LogLine[] =>
  result(seq, thread, title, report, status).map((entry) => entry.type === "user.notified" ? ({ ...entry, work: undefined, text: `${title} ${status === "failed" ? "failed" : "finished"}: ${cut(report)}` }) as unknown as LogLine : entry);

const LINES = [
  ...said(1, "검토 세 건을 나눠 맡겼습니다. 끝나는 대로 정리하겠습니다."),
  ...stored(5, "thr-218", "photo-app · #218 통합 커밋 최종 독립 검토", REPORT),
  ...result(8, "thr-220", "photo-app · #220 Windows와 #221 편집기 병합 전 독립 검토", "#220에서 결함 1건을 확인했습니다. src/service.ts:346의 stopTask가 작업 이름을 잘못 넘깁니다.", "failed"),
  ...result(11, "thr-222", "photo-app · #222 모델 목록 독립 검토", "절반을 확인했습니다."),
  ...result(14, "thr-222", "photo-app · #222 모델 목록 독립 검토", "비교한 파일 38개가 모두 같습니다."),
  ...said(17, "정사각형이 아닌 이미지가 두 배로 처리되는 문제를 확인했습니다. #222 브랜치에서 고치고 다시 검증하겠습니다."),
  ...result(21, "thr-223", "photo-app · #223 번역 문구 점검", REPORT),
];

async function open({ lines = LINES, theme = "light", width = 860 }: { lines?: LogLine[]; theme?: "light" | "dark"; width?: number } = {}) {
  await page.viewport(Math.max(width, 400) + 40, 760);
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const threadId = "t-main-" + ++opened;
  const card = makeBotCard(threadId);
  const { transport, client } = connectedClient(card);
  const onOpenTask = vi.fn();
  const mounted = mountWithHost(client, createElement("div", { "data-shot": "", "data-bot-chat-column": "", style: { background: "var(--surface-well)", display: "flex", flexDirection: "column", height: "720px", width: width + "px" } },
    createElement(BotChat, { bot: botRow(card), onOpenTask, onOpenWork: vi.fn() })));
  cleanup.push(() => act(() => mounted.unmount()));
  document.documentElement.classList.toggle("dark", theme === "dark");
  await expect.poll(() => threadSubId(transport)).not.toBe("");
  const threadSub = threadSubId(transport);
  const send = (entries: readonly LogLine[]) => { for (const entry of entries) transport.emit({ type: "thread_event", subId: threadSub, threadId, line: { ...entry, seq: entry.seq + 1 } }); };
  send(lines);
  transport.emit({ type: "thread_caught_up", subId: threadSub, threadId, cursor: { epoch: "e1", seq: 99 } });
  await expect.poll(() => document.body.textContent).toContain("다시 검증하겠습니다");
  return { send, onOpenTask };
}

const rows = () => [...document.querySelectorAll<HTMLElement>('[data-timeline-row-kind="bot-work"]')];
const toggles = (scope: ParentNode = document) => [...scope.querySelectorAll<HTMLButtonElement>("[data-bot-work-tone] > button")];
/** Resolves once a position has been the same for ten frames in a row. */
async function still(position: () => number) {
  let last = position();
  for (let same = 0; same < 10;) {
    await new Promise(requestAnimationFrame);
    same = position() === last ? same + 1 : 0;
    last = position();
  }
}
async function shot(name: string) {
  await expect.poll(() => document.getAnimations().filter((animation) => animation.playState === "running" && animation.effect?.getTiming().iterations !== Infinity).length).toBe(0);
  await page.screenshot({ element: document.querySelector<HTMLElement>("[data-shot]")!, path: "../../.vitest/bot-work-" + name + ".png" });
}

it.each([[860, "light"], [390, "light"], [860, "dark"], [390, "dark"]] as const)("closes the results to one line that still says what failed (%i, %s)", async (width, theme) => {
  await open({ width, theme });
  await shot(`${width}-${theme}-collapsed`);
  await expect.poll(() => rows().length).toBe(2);
  const [group, single] = rows();
  for (const toggle of toggles()) {
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.getBoundingClientRect().height).toBeLessThanOrEqual(44);
    expect(toggle.scrollWidth).toBeLessThanOrEqual(toggle.clientWidth);
  }
  expect(group!.querySelector("[data-bot-work-title]")!.textContent).toBe("작업 결과 3개");
  expect(group!.querySelector("[data-bot-work-status]")!.textContent).toBe("1개 실패");
  expect(group!.querySelector("[data-bot-work-summary]")!.textContent).toContain("#220");
  expect(single!.querySelector("[data-bot-work-status]")!.textContent).toBe("완료");
  expect(document.body.textContent).not.toContain(SHA);
  const answer = [...document.querySelectorAll<HTMLElement>('[data-message-role="assistant"]')].find((el) => el.textContent!.includes("다시 검증하겠습니다"))!;
  expect(group!.compareDocumentPosition(answer) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(answer.compareDocumentPosition(single!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

  toggles(group!)[0]!.focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => toggles(group!).length).toBe(4);
  await shot(`${width}-${theme}-group`);
  for (const toggle of toggles(group!)) expect(toggle.scrollWidth).toBeLessThanOrEqual(toggle.clientWidth);
  toggles(group!)[1]!.focus();
  await userEvent.keyboard(" ");
  await expect.poll(() => group!.querySelector("[data-bot-work-report]")?.textContent ?? "").toContain(SHA);
  expect(group!.querySelector<HTMLAnchorElement>('a[href="https://github.com/acme/photo-app/pull/218"]')).not.toBeNull();
  await expect.poll(() => group!.querySelector("pre")?.textContent ?? "").toContain("412 passed");
  await shot(`${width}-${theme}-expanded`);
});

it("opens the work's thread and shows the earlier result of the same work", async () => {
  const { onOpenTask } = await open();
  await expect.poll(() => rows().length).toBe(2);
  toggles(rows()[0]!)[0]!.click();
  await expect.poll(() => toggles(rows()[0]!).length).toBe(4);
  toggles(rows()[0]!)[3]!.click();
  await expect.poll(() => rows()[0]!.querySelector("[data-bot-work-earlier]")?.textContent ?? "").toContain("절반을 확인했습니다.");
  rows()[0]!.querySelector<HTMLButtonElement>("[data-bot-work-open]")!.click();
  expect(onOpenTask.mock.calls[0]?.[0]).toBe("thr-222");
});

it("keeps an open report open and in place when the next result joins its row", async () => {
  const older = [60, 70, 80].flatMap((id) => said(id, "지난 기록입니다.\n\n".repeat(20)));
  const { send } = await open({ lines: [...older, ...LINES].map((entry, index) => ({ ...entry, seq: index + 1 })) });
  await expect.poll(() => rows().length).toBe(2);
  toggles(rows()[1]!)[0]!.click();
  await expect.poll(() => rows()[1]!.querySelector("[data-bot-work-report]")).not.toBeNull();
  const scroller = document.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  // The person scrolls up, so the chat stops following its end.
  const end = scroller.scrollTop;
  await expect.poll(async () => { await userEvent.wheel(scroller, { delta: { y: -90 } }); return scroller.scrollTop; }).toBeLessThan(end - 100);
  const top = () => Math.round(rows()[1]!.getBoundingClientRect().top);
  await still(top);
  const before = top();
  send(result(40, "thr-224", "photo-app · #224 설명서 점검", "문서 네 개를 고쳤습니다."));
  await expect.poll(() => rows()[1]!.querySelector("[data-bot-work-title]")!.textContent).toBe("작업 결과 2개");
  await still(top);
  expect(toggles(rows()[1]!).map((toggle) => toggle.getAttribute("aria-expanded"))).toEqual(["true", "true", "false"]);
  expect(Math.abs(top() - before)).toBeLessThanOrEqual(2);
  // The unread marks find the result inside the row.
  await expect.poll(() => document.querySelector("[data-bot-unread-pill]")).not.toBeNull();
  expect(rows()[1]!.querySelector("[data-bot-unread-divider]")).not.toBeNull();
});
