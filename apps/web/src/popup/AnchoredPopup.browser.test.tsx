import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, expect, it } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "../bot-home/botHome.css";
import { RailMorePopover } from "../sidebar/RailMorePopover.tsx";
import { AnchoredPopup } from "./AnchoredPopup.tsx";
import { NewBotDialog } from "../bot-home/NewBot.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { ModelChip } from "../providers/ModelChip.tsx";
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
      const body = dialog.querySelector<HTMLElement>("[data-new-bot-body]")!;
      const footer = dialog.lastElementChild!;
      for (const height of [672, 720]) {
        await page.viewport(1024, height);
        expect(body.scrollHeight).toBeGreaterThan(body.clientHeight);
        const rect = footer.getBoundingClientRect();
        body.scrollTop = body.scrollHeight;
        expect(footer.getBoundingClientRect().top).toBe(rect.top);
        expect(trigger.getBoundingClientRect().bottom).toBeLessThanOrEqual(rect.top);
        body.scrollTop = 0;
        expect(rect.bottom).toBeLessThanOrEqual(dialog.getBoundingClientRect().bottom);
        expect(footer.querySelectorAll("[role=button]")).toHaveLength(2);
        for (const action of footer.querySelectorAll("[role=button]")) {
          const box = action.getBoundingClientRect();
          expect(action.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))).toBe(true);
        }
      }
      await page.screenshot({ element: host.querySelector<HTMLElement>("[data-new-bot]")!, path: `../../../../.vitest/new-bot-actions-${theme}.png` });
      body.scrollTop = body.scrollHeight;
      await act(async () => trigger.click());
      const popup = document.querySelector<HTMLElement>("[data-model-chip-popup]")!;
      const panel = popup.querySelector<HTMLElement>("[data-model-panel]")!;
      await Promise.all(popup.getAnimations({ subtree: true }).map((animation) => animation.finished));
      await page.screenshot({ element: host.querySelector<HTMLElement>("[data-new-bot]")!, path: `../../../../.vitest/new-bot-${theme}.png` });
      for (const [width, height] of [[1024, 720], [900, 700], [380, 320]] as const) {
        await page.viewport(width, height);
        await expect.poll(() => [window.innerWidth, window.innerHeight]).toEqual([width, height]);
        body.scrollTop = body.scrollHeight;
        await expect.poll(() => panel.getBoundingClientRect().bottom - trigger.getBoundingClientRect().top).toBe(-6);
        await expect.poll(() => panel.getBoundingClientRect().right).toBeLessThanOrEqual(width - 8);
        const { top, bottom, left, right } = panel.getBoundingClientRect();
        expect(left).toBeGreaterThanOrEqual(8);
        expect(right).toBeLessThanOrEqual(width - 8);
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

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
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

it("flips the composer effort controls down near the top edge", async () => {
  await page.viewport(768, 400);
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;top:12px;right:12px";
  document.body.append(host);
  const root = createRoot(host);
  const entries = demoProviderEntries("2026-12-01T00:00:00Z");
  const entry = entries[0]!;
  try {
    await act(async () => root.render(
      <ModelChip label="Thread" entriesOverride={entries} onChange={() => {}}
        selection={{ instanceId: entry.instanceId, model: entry.probe.models[0]!.slug }} />,
    ));
    const trigger = host.querySelector<HTMLButtonElement>("[data-model-effort]")!;
    await act(async () => trigger.click());
    const popup = document.querySelector<HTMLElement>("[data-effort-popup]")!;
    expect(popup.dataset.goat2PopupSide).toBe("bottom");
    expect(popup.getBoundingClientRect().top).toBe(trigger.getBoundingClientRect().bottom + 8);
    expect(popup.getBoundingClientRect().bottom).toBeLessThanOrEqual(392);
  } finally {
    act(() => root.unmount());
    host.remove();
  }
});

it("reconsiders the full model panel when more space becomes available above a field", async () => {
  await page.viewport(768, 400);
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;top:calc(75vh - 100px);left:20px";
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(
      <ModelChip variant="field" label="Model" entriesOverride={[]} selection={null} onChange={() => {}} />,
    ));
    await act(async () => host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!.click());
    const panel = document.querySelector<HTMLElement>("[data-model-panel]")!;
    await Promise.all(panel.getAnimations().map((animation) => animation.finished));
    await expect.poll(() => panel.offsetHeight).toBe(186);
    await page.viewport(768, 700);
    await expect.poll(() => panel.getBoundingClientRect().bottom).toBe(419);
    expect(panel.offsetHeight).toBe(360);
  } finally {
    act(() => root.unmount());
    host.remove();
  }
});

for (const height of [672, 720]) {
  it(`protects only visible popup surfaces when menus overlap the titlebar at ${height}`, async () => {
    await page.viewport(1024, height);
    const anchor = document.createElement("button");
    anchor.style.cssText = "position:fixed;bottom:12px;left:32px;width:24px;height:24px";
    document.body.append(anchor);
    const root = createRoot(document.createElement("div"));
    const anchorRef = { current: anchor };
    let clicks = 0;
    const open = () => { clicks += 1; };
    const noop = () => {};
    try {
      await act(async () => root.render(
        <AnchoredPopup anchor={anchorRef} placement={{ side: "bottom", align: "start", gap: 6 }}>
          <div data-slot="menu-popup" style={{ height }}>
            <button type="button" onClick={open}>Open folder</button>
          </div>
        </AnchoredPopup>,
      ));
      const popup = document.querySelector<HTMLElement>("[data-goat2-popup]")!;
      const region = (node: Element) => getComputedStyle(node).getPropertyValue("-webkit-app-region");
      expect(popup.dataset.goat2PopupSide).toBe("top");
      expect(popup.querySelector("button")!.getBoundingClientRect().top).toBeLessThan(40);
      expect(region(popup.parentElement!)).not.toBe("no-drag");
      expect(region(popup)).toBe("no-drag");
      expect(region(popup.firstElementChild!)).toBe("no-drag");
      await page.getByText("Open folder").click();
      expect(clicks).toBe(1);
      await act(async () => root.render(<RailMorePopover anchorRef={anchorRef} bots={[]} railBots={[]}
        onPinBot={noop} onUnpinBot={noop} onToggleDestination={noop} onMoveDestination={noop}
        onResetDestinations={noop} isCustomized={false} onClose={noop}
        destinations={[{ id: "memory", label: "Open notes", shown: false, live: true, icon: null, onOpen: open }]} />));
      const rail = document.querySelector<HTMLElement>("[data-rail-more-popover]")!;
      expect(rail.getBoundingClientRect().top).toBeLessThan(40);
      expect(region(rail)).toBe("no-drag");
      await page.getByText("Open notes").first().click();
      expect(clicks).toBe(2);
    } finally {
      act(() => root.unmount());
      anchor.remove();
    }
  });
}
