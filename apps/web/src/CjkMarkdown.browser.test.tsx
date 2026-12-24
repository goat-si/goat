import "./app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1BotMarkdown } from "./BotMarkdown";
import { HostClient } from "./host/client";
import { demoWorld } from "./host/demoWorld";
import { FakeHost } from "./host/fakeHost";
import { HostProvider } from "./host/HostProvider";
import { memoryStorage } from "./host/outbox";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const sentence = "잠시 뒤 `.3` 올라가면 거기에 **버스트 리렌더 제거(#6011) + Labs/구코드 정리(#6015) + 멀티 봇 Pen 2 캐시(#6017) + 전수 캐시 지연 수정 + `IMG_3390~3392` 수정(#6016)**까지 한꺼번에 얹혀서 재접속·전환 반응까지 훨씬 더 빠릿해질 겁니다.";
const examples = '그때**「중요」**하다 · 한국어__(설명)__은 · ~~취소(1)~~도 · *기울임(예)*을\n\n日本語**(注)**の · 日本語_「引用」_に · 中文**（说明）**的';
const prefix = sentence.slice(0, sentence.indexOf("까지"));

for (const theme of ["light", "dark"]) {
  it(`keeps CJK emphasis as a particle arrives and the stream settles in ${theme}`, async () => {
    await page.viewport(800, 600);
    const html = document.documentElement;
    const dark = html.classList.contains("dark");
    html.classList.toggle("dark", theme === "dark");
    const host = document.createElement("div");
    host.style.cssText = "width:480px;padding:24px;background:var(--goat2-canvas)";
    document.body.append(host);
    const root = createRoot(host);
    const client = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
    const render = (text: string, streaming = true) => act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1BotMarkdown text={text} streaming={streaming} streamingId="cjk" />
        </HostProvider>,
      );
    });
    try {
      await render(prefix.slice(0, -1));
      for (const tail of ["", "까", "까지"]) {
        await render(prefix + tail);
        expect(host.querySelector("strong code")?.textContent).toBe("IMG_3390~3392");
        expect(host.textContent).not.toContain("**");
      }
      const full = sentence + "\n\n" + examples;
      await render(full);
      const paragraph = host.querySelector("p");
      await render(full, false);
      expect(host.querySelector("p")).toBe(paragraph);
      expect(paragraph?.textContent).toBe(sentence.replaceAll("**", "").replaceAll("`", ""));
      await document.fonts.ready;
      await page.screenshot({ element: host, path: `../../../.vitest/cjk-${theme}.png` });
      expect(getComputedStyle(paragraph!).wordBreak).toBe("keep-all");
      expect(getComputedStyle(host.querySelectorAll("p")[2]!).wordBreak).not.toBe("keep-all");
      expect(host.querySelector("del")?.textContent).toBe("취소(1)");
      expect(host.textContent).not.toMatch(/[*_~]{2}/);
      expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth);
      await render("긴 주소 https://example.com/" + "a_b_c(x)".repeat(25) + " `" + "a_b".repeat(80) + "`", false);
      expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth);
      await render("https://example.com/a_b_c(x) " + "長い文字列".repeat(20) + " `" + "a_b".repeat(80) + "`", false);
      expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth);
    } finally {
      act(() => root.unmount());
      host.remove();
      html.classList.toggle("dark", dark);
    }
  });
}

it("keeps Korean words whole in list items, and still wraps a long path there", async () => {
  const host = document.createElement("div");
  host.style.cssText = "width:240px";
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
  const long = "/Users/person/" + "very-long-folder-name/".repeat(8) + "report.md";
  const text = "- 손으로 쓴 필기를 옮긴 원본\n  - 안쪽 항목도 똑같이 지켜요\n- 日本語の項目\n- 경로 " + long + "\n- 코드 `" + long + "`\n\n1. 번호가 붙은 항목";
  try {
    await act(async () => root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1BotMarkdown text={text} streaming={false} streamingId="cjk-list" />
      </HostProvider>,
    ));
    const items = [...host.querySelectorAll("li")];
    expect(items.map((item) => getComputedStyle(item).wordBreak)).toEqual(["keep-all", "keep-all", "break-word", "keep-all", "keep-all", "keep-all"]);
    expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth);
    for (const item of items) expect(item.scrollWidth).toBeLessThanOrEqual(item.clientWidth + 1);
  } finally {
    act(() => root.unmount());
    host.remove();
  }
});
