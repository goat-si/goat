import { RunId } from "@goat2/contracts";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import { V1Boundary } from "../V1Boundary";
import { TurnThreadCardsRow } from "../components/chat/TurnThreadCards";
import { TimelineRowCtx, type TimelineRowSharedState } from "../components/chat/timelineRowContext";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { HostClient } from "../host/client";
import { blankCard } from "../host/fakeHost";
import { HostProvider } from "../host/HostProvider";
import { memoryStorage } from "../host/outbox";

const raw = "**`20261215.1` 머지 진행 현황 (14건 착륙 완료)** 방금 전 **3건의 PR을 추가로 검증·머지**했습니다: - **PR #6063** (모바일 `아이린` 봇 ...";
const plain = "20261215.1 머지 진행 현황 (14건 착륙 완료) 방금 전 3건의 PR을 추가로 검증·머지했습니다: PR #6063 (모바일 아이린 봇 ...";

it.each(["light", "dark"])("shows one plain, accessible Korean thread preview in %s", async (theme) => {
  await page.viewport(1100, 360);
  const wasDark = document.documentElement.classList.contains("dark");
  document.documentElement.classList.toggle("dark", theme === "dark");
  const at = "2026-12-15T00:00:00.000Z";
  const card = { ...blankCard("child", "user", "GOAT2GOAT", at, {
    model: "test", botId: null, parent: null, cwd: "/demo",
  }), latestAnswerExcerpt: raw };
  const client = new HostClient({
    state: "open", send() {}, close() {}, onState: () => () => {}, onFrame: () => () => {},
  }, {
    outbox: memoryStorage(), demo: null,
    cache: { load: () => ({ cards: { child: card }, bots: {} }), save: () => {} },
  });
  const ctx = { activeThreadEnvironmentId: GOAT2_ENVIRONMENT_ID, onOpenThread: vi.fn() } as unknown as TimelineRowSharedState;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    flushSync(() => root.render(
      <HostProvider value={{ client, now: () => new Date(at), desktop: false, build: null }}>
        <V1Boundary className="bg-background p-6">
          <TimelineRowCtx.Provider value={ctx}>
            <TurnThreadCardsRow row={{
              kind: "thread-cards", id: "cards", createdAt: at, runId: RunId.make("run"),
              targets: [{ threadId: card.id, title: null, host: null, nodeId: null, via: "send" }],
            }} />
          </TimelineRowCtx.Provider>
        </V1Boundary>
      </HostProvider>,
    ));
    const button = host.querySelector("button")!;
    const detail = document.getElementById(button.getAttribute("aria-describedby")!)!;
    await page.screenshot({ element: host, path: `../../../.vitest/turn-preview-${theme}.png` });
    expect(detail.textContent).toBe(plain);
    expect(detail.childElementCount).toBe(0);
    expect(button.getAttribute("aria-label")).toBe("Open GOAT2GOAT, Done");
    await page.viewport(768, 360);
    expect(getComputedStyle(detail).textOverflow).toBe("ellipsis");
    expect(button.scrollWidth).toBe(button.clientWidth);
    await page.viewport(480, 360);
    expect(detail.scrollWidth).toBeGreaterThan(detail.clientWidth);
    expect(detail.scrollHeight).toBe(detail.clientHeight);
    expect(button.scrollWidth).toBe(button.clientWidth);
  } finally {
    root.unmount();
    client.close();
    host.remove();
    document.documentElement.classList.toggle("dark", wasDark);
  }
});
