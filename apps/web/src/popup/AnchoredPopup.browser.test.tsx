import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "../bot-home/botHome.css";
import { AnchoredPopup } from "./AnchoredPopup.tsx";
import { NewBotDialog } from "../bot-home/NewBot.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { ScopedProviderEntries } from "../providers/context.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

for (const theme of ["light", "dark"]) {
  it(`keeps the New Bot model picker and its last model reachable in a short window (${theme})`, async () => {
    await page.viewport(1024, 720);
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    document.documentElement.classList.toggle("dark", theme === "dark");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
    const entry = demoProviderEntries("2026-12-01T00:00:00Z")[0]!;
    const models = Array.from({ length: 24 }, (_, i) => ({
      ...entry.probe.models[0]!, slug: `model-${i}`, name: `모델 ${i + 1}`, isDefault: i === 0,
    }));
    try {
      await act(async () => root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
          <ScopedProviderEntries entries={[{ ...entry, displayName: "기본", probe: { ...entry.probe, models } }]}>
            <NewBotDialog onClose={() => {}} onCreated={() => {}} />
          </ScopedProviderEntries>
        </HostProvider>,
      ));
      await act(async () => host.querySelector<HTMLButtonElement>("[data-new-bot-more]")!.click());
      const trigger = host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!;
      const dialog = host.querySelector<HTMLElement>("[data-new-bot] [role=dialog]")!;
      dialog.scrollTop = dialog.scrollHeight;
      await act(async () => trigger.click());
      const popup = document.querySelector<HTMLElement>("[data-model-chip-popup]")!;
      const panel = popup.querySelector<HTMLElement>("[data-model-panel]")!;
      await Promise.all(popup.getAnimations({ subtree: true }).map((animation) => animation.finished));
      await page.screenshot({ element: host.querySelector<HTMLElement>("[data-new-bot]")!, path: `../../../../.vitest/new-bot-${theme}.png` });
      for (const width of [1024, 900]) {
        if (width === 900) await page.viewport(width, 700);
        const { top, bottom } = panel.getBoundingClientRect();
        expect(bottom).toBeLessThanOrEqual(window.innerHeight - 8);
        expect(top).toBeGreaterThanOrEqual(8);
        expect(bottom).toBeLessThanOrEqual(trigger.getBoundingClientRect().top);
        expect(popup.dataset.goat2PopupSide).toBe("top");
      }
      const list = panel.querySelector<HTMLElement>("[data-model-list]")!;
      expect(list.scrollHeight).toBeGreaterThan(list.clientHeight);
      list.scrollTop = list.scrollHeight;
      const last = list.querySelectorAll<HTMLButtonElement>("[data-model-row]")[models.length - 1]!;
      const rect = last.getBoundingClientRect();
      expect(document.elementFromPoint(rect.x + 2, rect.y + rect.height / 2)?.closest("[data-model-row]")).toBe(last);
      await act(async () => last.click());
      expect(trigger.textContent).toContain(models.at(-1)!.name);
    } finally {
      act(() => root.unmount());
      host.remove();
      document.documentElement.classList.remove("dark");
      setWebLocaleForTest(null);
    }
  });
}

it("repositions on content growth and scrolling, then releases the height limit on resize", async () => {
  await page.viewport(768, 400);
  const host = document.createElement("div");
  const anchor = document.createElement("button");
  anchor.style.cssText = "position:fixed;top:220px;right:0;height:30px";
  document.body.append(host, anchor);
  const root = createRoot(host);
  const anchorRef = { current: anchor };
  const render = (height: number) => act(async () => root.render(
    <AnchoredPopup anchor={anchorRef} placement={{ side: "bottom", gap: 6, align: "start" }}>
      <div style={{ width: 200, height }} />
    </AnchoredPopup>,
  ));
  try {
    await render(100);
    const popup = document.querySelector<HTMLElement>("[data-goat2-popup]")!;
    expect(popup.dataset.goat2PopupSide).toBe("bottom");
    await render(500);
    await expect.poll(() => popup.getBoundingClientRect().top).toBe(8);
    expect(popup.dataset.goat2PopupSide).toBe("top");
    expect(popup.getBoundingClientRect().right).toBe(760);
    popup.scrollTop = popup.scrollHeight;
    expect(popup.scrollTop).toBe(500 - 206);
    anchor.style.top = "40px";
    act(() => { window.dispatchEvent(new Event("scroll")); });
    expect(popup.dataset.goat2PopupSide).toBe("bottom");
    expect(popup.getBoundingClientRect().bottom).toBe(392);
    await page.viewport(768, 700);
    await expect.poll(() => popup.offsetHeight).toBe(500);
    expect(popup.scrollTop).toBe(0);
  } finally {
    act(() => root.unmount());
    host.remove();
    anchor.remove();
  }
});
