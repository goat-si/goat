import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { blankCard, FakeHost } from "../../../../host/fakeHost.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import {
  installOverlayScrollbars,
  SCROLL_HOVER_ATTRIBUTE,
  SCROLLING_ATTRIBUTE,
} from "../../../../shell/overlayScrollbars.ts";
import { ThreadMode } from "../../../../threads/ThreadMode.tsx";
import { DEFAULT_UI } from "../../../../ui-state/uiState.ts";
import { SIDEBAR_VIRTUALIZE_THRESHOLD } from "./ThreadSidebarVirtualList.tsx";

const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0)) fn();
});

function verticalScrollersUnder(root: Element): HTMLElement[] {
  const candidates = [root, ...root.querySelectorAll("*")];
  return candidates.filter((el): el is HTMLElement => {
    if (!(el instanceof HTMLElement)) return false;
    const overflowY = getComputedStyle(el).overflowY;
    return overflowY === "auto" || overflowY === "scroll" || overflowY === "overlay";
  });
}

function mountThreadSidebar(world: ReturnType<typeof demoWorld>, height = 420) {
  const fake = new FakeHost(world);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div");
  host.style.cssText = `width:1200px;height:${height}px;position:relative;`;
  document.body.append(host);
  const away = document.createElement("button");
  away.type = "button";
  away.textContent = "away";
  away.style.cssText = "position:fixed;right:8px;bottom:8px;z-index:99999;";
  document.body.append(away);
  const root = createRoot(host);
  const uninstall = installOverlayScrollbars(document, 120);
  cleanup.push(() => {
    uninstall();
    root.unmount();
    client.close();
    host.remove();
    away.remove();
  });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <ThreadMode
        ui={{ ...DEFAULT_UI, mode: "threads", threadId: null, sidebarOpen: true }}
        setUi={() => {}}
        rail={null}
        lights={null}
        stamp={null}
        toggleSidebar={() => {}}
        activityActive={true}
      />
    </HostProvider>,
  );
  return { host, away };
}

it("expanding a thread launch group uses one thin v1 scroller and never leaves scrollbar hover stuck at rest", async () => {
  await page.viewport(1280, 720);
  const world = demoWorld();
  const baseTime = "2026-12-07T06:00:00.000Z";
  for (const id of Object.keys(world.threads)) {
    if (id !== "t-billing") delete world.threads[id];
  }
  const parent = world.threads["t-billing"]!;
  parent.card = { ...parent.card, updatedAt: baseTime, status: "running", activeRunId: "run-parent", pinnedAt: null };
  for (let i = 1; i <= 12; i++) {
    const id = `t-launch-${i}`;
    const card = blankCard(id, "user", `Launched worker thread ${i}`, baseTime, {
      botId: null,
      parent: null,
      model: "test",
      cwd: "/demo",
    });
    world.threads[id] = {
      card: {
        ...card,
        status: i <= 4 ? "running" : "idle",
        activeRunId: i <= 4 ? `run-${i}` : null,
        launchedBy: {
          kind: "launch",
          threadId: parent.card.id,
          environmentId: null,
          environmentLabel: null,
          threadTitle: parent.card.title,
          via: "thread_launch",
        },
      },
      lines: [],
    };
  }

  const { host, away } = mountThreadSidebar(world, 420);

  await vi.waitFor(() => {
    expect(host.querySelector("[data-launch-group] > button")).not.toBeNull();
  });

  const listBoundary = host.querySelector<HTMLElement>("[data-thread-sidebar-list]")!;
  const toggle = host.querySelector<HTMLButtonElement>("[data-launch-group] > button")!;
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(toggle.textContent).toContain("12 threads");

  // Single scroll container inside [data-thread-sidebar-list] (not the [data-v1] boundary itself).
  const scrollersBefore = verticalScrollersUnder(listBoundary);
  expect(scrollersBefore).toHaveLength(1);
  const scroller = scrollersBefore[0]!;
  expect(scroller).not.toBe(listBoundary);
  expect(getComputedStyle(listBoundary).overflowY).toBe("hidden");

  // Click to expand the 12-thread group (and "+7 more") so the sidebar overflows.
  expect(scroller.scrollHeight).toBeLessThanOrEqual(scroller.clientHeight);
  await userEvent.click(toggle);
  await vi.waitFor(() => expect(toggle.getAttribute("aria-expanded")).toBe("true"));
  const showMore = [...host.querySelectorAll<HTMLButtonElement>("[data-launch-group] ul > li > button")].find((btn) =>
    /^\+\d+ more$/.test(btn.textContent?.trim() ?? ""),
  );
  expect(showMore).toBeDefined();
  await userEvent.click(showMore!);
  await expect.poll(() => scroller.scrollHeight > scroller.clientHeight).toBe(true);

  // Still exactly one vertical scroll container (no nested double scrollbars).
  expect(verticalScrollersUnder(listBoundary)).toEqual([scroller]);
  // Uses v1's 6px ::-webkit-scrollbar (scrollbar-color: auto keeps webkit rules active, gutter <= 6px, never classic 15px).
  expect(getComputedStyle(scroller).scrollbarColor).toBe("auto");
  expect(scroller.offsetWidth - scroller.clientWidth).toBeLessThanOrEqual(6);
  expect(scroller.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);

  // Leaving the sidebar clears hover immediately (scrollbar thumb returns to transparent at rest).
  await userEvent.hover(away);
  await expect.poll(() => scroller.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);
  expect(listBoundary.querySelectorAll(`[${SCROLL_HOVER_ATTRIBUTE}]`)).toHaveLength(0);

  // Hovering again shows the scrollbar, and window blur clears it even without pointerout.
  await userEvent.hover(toggle);
  await expect.poll(() => scroller.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  window.dispatchEvent(new Event("blur"));
  await expect.poll(() => scroller.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);

  // Scrolling while pointer is away marks scrolling, then clears cleanly after hideDelayMs.
  await userEvent.hover(away);
  scroller.scrollTop = 80;
  await expect.poll(() => scroller.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  await expect.poll(() => scroller.hasAttribute(SCROLLING_ATTRIBUTE), { timeout: 2000 }).toBe(false);
  expect(listBoundary.querySelectorAll(`[${SCROLL_HOVER_ATTRIBUTE}], [${SCROLLING_ATTRIBUTE}]`)).toHaveLength(0);
});

it("virtualized sidebar uses only LegendList as its vertical scroll container with zero nested scrollbars", async () => {
  await page.viewport(1280, 720);
  const world = demoWorld();
  const baseMs = Date.parse("2026-12-07T06:00:00.000Z");
  for (const id of Object.keys(world.threads)) delete world.threads[id];
  const count = SIDEBAR_VIRTUALIZE_THRESHOLD + 10;
  for (let i = 0; i < count; i++) {
    const id = `t-virt-${i}`;
    const updatedAt = new Date(baseMs - i * 1000).toISOString();
    const card = blankCard(id, "user", `Virtualized thread ${i}`, updatedAt, {
      botId: null,
      parent: null,
      model: "test",
      cwd: "/demo",
    });
    world.threads[id] = {
      card: { ...card, status: "running", activeRunId: `run-${i}` },
      lines: [],
    };
  }

  const { host, away } = mountThreadSidebar(world, 420);

  await vi.waitFor(() => {
    expect(host.querySelector('[data-goat2-thread-list-virtualized="true"]')).not.toBeNull();
  });

  const listBoundary = host.querySelector<HTMLElement>("[data-thread-sidebar-list]")!;
  expect(getComputedStyle(listBoundary).overflowY).toBe("hidden");

  const scrollers = verticalScrollersUnder(listBoundary);
  expect(scrollers).toHaveLength(1);
  const scroller = scrollers[0]!;
  expect(scroller).not.toBe(listBoundary);
  expect(getComputedStyle(scroller).scrollbarColor).toBe("auto");
  expect(scroller.offsetWidth - scroller.clientWidth).toBeLessThanOrEqual(6);

  await userEvent.hover(scroller);
  await expect.poll(() => scroller.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  expect(listBoundary.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);

  await userEvent.hover(away);
  await expect.poll(() => scroller.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);
});
