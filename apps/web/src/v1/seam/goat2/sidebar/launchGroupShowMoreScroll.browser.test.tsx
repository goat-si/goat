// Clicking a launch group's "+N more" (or its toggle) keeps the sidebar where the person is looking: the rows above the
// click stay on screen and the revealed children open below them. Before the fix, LegendList's size-based
// maintainVisibleContentPosition anchored on the first fully visible item below a parent whose top had scrolled out
// of view, so growing that parent by 283 rows pushed scrollTop to the bottom of the expanded list.
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { blankCard, FakeHost } from "../../../../host/fakeHost.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { ThreadMode } from "../../../../threads/ThreadMode.tsx";
import { DEFAULT_UI } from "../../../../ui-state/uiState.ts";
import { resetLaunchGroupSession } from "../../../components/sidebar/useLaunchGroups.ts";
import { LAUNCH_GROUP_PAGE_COUNT, resetLaunchGroupShowMore } from "./launchGroupShowMore.ts";
import { SIDEBAR_VIRTUALIZE_THRESHOLD } from "./ThreadSidebarVirtualList.tsx";

const CHILD_COUNT = 288;
const SHORT_LIST = 5;
/** One "+N more" adds a page (PERF-P1-05), not every launched thread. */
const AFTER_ONE_PAGE = SHORT_LIST + LAUNCH_GROUP_PAGE_COUNT;
const VIEWPORT_HEIGHT = 600;
/** Rounding slack for one layout pass; the bug moved the view by thousands of pixels. */
const STEADY_PX = 2;

const cleanup: Array<() => void> = [];
let currentScroller: HTMLElement | null = null;
beforeEach(() => {
  localStorage.removeItem("goat:sidebar:launch-groups-expanded");
  resetLaunchGroupSession();
  resetLaunchGroupShowMore();
});
afterEach(() => {
  for (const fn of cleanup.splice(0)) fn();
  currentScroller = null;
});

function launchedWorld(rootCount: number) {
  const world = demoWorld();
  for (const id of Object.keys(world.threads)) delete world.threads[id];
  const baseMs = Date.parse("2026-12-07T06:00:00.000Z");
  const root = (id: string, title: string, ageSeconds: number) => {
    const card = blankCard(id, "user", title, new Date(baseMs - ageSeconds * 1000).toISOString(), {
      botId: null,
      parent: null,
      model: "test",
      cwd: "/demo",
    });
    world.threads[id] = { card: { ...card, status: "running", activeRunId: "run-" + id, pinnedAt: null }, lines: [] };
    return world.threads[id]!.card;
  };
  const parent = root("t-parent", "Launch parent", 0);
  for (let i = 1; i < rootCount; i++) root("t-root-" + i, "Sibling thread " + i, i);
  for (let i = 1; i <= CHILD_COUNT; i++) {
    const id = "t-child-" + String(i).padStart(3, "0");
    const card = blankCard(id, "user", "Launched child " + i, new Date(baseMs - 600_000 - i * 1000).toISOString(), {
      botId: null,
      parent: null,
      model: "test",
      cwd: "/demo",
    });
    world.threads[id] = {
      card: {
        ...card,
        launchedBy: {
          kind: "launch",
          threadId: parent.id,
          environmentId: null,
          environmentLabel: null,
          threadTitle: parent.title,
          via: "thread_launch",
        },
      },
      lines: [],
    };
  }
  return world;
}

async function mountSidebar(rootCount: number) {
  await page.viewport(1280, 800);
  const fake = new FakeHost(launchedWorld(rootCount));
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div");
  host.style.cssText = "width:1200px;height:" + VIEWPORT_HEIGHT + "px;position:relative;";
  document.body.append(host);
  const root = createRoot(host);
  cleanup.push(() => {
    root.unmount();
    client.close();
    host.remove();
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
  await vi.waitFor(() => expect(host.querySelector("[data-launch-group] > button")).not.toBeNull(), { timeout: 10_000 });
  const listBoundary = host.querySelector<HTMLElement>("[data-thread-sidebar-list]")!;
  const scroller = [listBoundary, ...listBoundary.querySelectorAll("*")].find(
    (el): el is HTMLElement => el instanceof HTMLElement && ["auto", "scroll"].includes(getComputedStyle(el).overflowY),
  )!;
  expect(scroller).toBeDefined();
  currentScroller = scroller;
  expect(host.querySelector('[data-goat2-thread-list-virtualized="true"]') !== null).toBe(
    rootCount >= SIDEBAR_VIRTUALIZE_THRESHOLD,
  );
  return { host, scroller };
}

const group = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-launch-group]")!;
const toggleOf = (host: HTMLElement) => group(host).querySelector<HTMLButtonElement>(":scope > button")!;
const moreButton = (host: HTMLElement) =>
  [...group(host).querySelectorAll<HTMLButtonElement>("ul[role=group] > li > button")].find((button) =>
    /^\+\d+ more$/.test(button.textContent?.trim() ?? ""),
  ) ?? null;
const childRows = (host: HTMLElement) => [
  ...new Set(
    [...group(host).querySelectorAll<HTMLElement>("ul[role=group] [data-sidebar-row]")].map((el) =>
      el.getAttribute("data-sidebar-row"),
    ),
  ),
];
const childRow = (host: HTMLElement, index: number) => {
  const key = childRows(host)[index];
  return key ? group(host).querySelector<HTMLElement>('ul[role=group] [data-sidebar-row="' + CSS.escape(key) + '"]') : null;
};
const topIn = (scroller: HTMLElement, el: Element) =>
  el.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
const inView = (scroller: HTMLElement, el: Element) => {
  const top = topIn(scroller, el);
  return top >= -1 && top + el.getBoundingClientRect().height <= scroller.clientHeight + 1;
};

/** Waits until the list's scrollTop and content height hold still for 20 frames in a row (LegendList's measure and
 * scroll adjustment land a frame or two after a click; 20 frames outlast the 120ms scroll hold even at 120Hz), within
 * 360 frames. */
async function settle() {
  const scroller = currentScroller!;
  let last = "";
  let steady = 0;
  for (let frame = 0; frame < 360 && steady < 20; frame++) {
    await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
    const now = scroller.scrollTop + ":" + scroller.scrollHeight;
    steady = now === last ? steady + 1 : 0;
    last = now;
  }
  expect(steady).toBe(20);
}

async function scrollTo(scroller: HTMLElement, top: number) {
  scroller.scrollTop = top;
  scroller.dispatchEvent(new Event("scroll"));
  await settle();
}

async function openShortList(host: HTMLElement) {
  if (toggleOf(host).getAttribute("aria-expanded") !== "true") await userEvent.click(toggleOf(host));
  await vi.waitFor(() => expect(moreButton(host)?.textContent?.trim()).toBe("+" + Math.min(CHILD_COUNT - SHORT_LIST, LAUNCH_GROUP_PAGE_COUNT) + " more"));
  expect(childRows(host)).toHaveLength(SHORT_LIST);
  await settle();
}

/** Scrolls so the parent row's top sits above the viewport while "+N more" and the next item stay fully visible. */
async function scrollParentTopOutOfView(host: HTMLElement, scroller: HTMLElement) {
  await scrollTo(scroller, scroller.scrollTop + topIn(scroller, toggleOf(host)) + 40);
  expect(topIn(scroller, toggleOf(host))).toBeLessThan(0);
  expect(inView(scroller, moreButton(host)!)).toBe(true);
}

async function expectShowMoreKeepsPlace(
  host: HTMLElement,
  scroller: HTMLElement,
  activate: (button: HTMLButtonElement) => Promise<void> = (button) => userEvent.click(button),
) {
  const fifth = childRow(host, SHORT_LIST - 1)!;
  const fifthKey = fifth.getAttribute("data-sidebar-row")!;
  const beforeScroll = scroller.scrollTop;
  const beforeTop = topIn(scroller, fifth);
  expect(inView(scroller, fifth)).toBe(true);

  await activate(moreButton(host)!);
  await vi.waitFor(() => expect(childRows(host)).toHaveLength(AFTER_ONE_PAGE));
  await settle();

  const fifthAfter = group(host).querySelector<HTMLElement>('ul[role=group] [data-sidebar-row="' + CSS.escape(fifthKey) + '"]')!;
  expect({ scrollDelta: Math.abs(scroller.scrollTop - beforeScroll) <= STEADY_PX ? 0 : scroller.scrollTop - beforeScroll }).toEqual({ scrollDelta: 0 });
  expect(Math.abs(topIn(scroller, fifthAfter) - beforeTop)).toBeLessThanOrEqual(STEADY_PX);
  expect(inView(scroller, fifthAfter)).toBe(true);
  expect(inView(scroller, childRow(host, SHORT_LIST)!)).toBe(true);
}

it("virtualized sidebar: Enter on a focused +N more keeps the view, and arrow keys still walk the rows", async () => {
  const { host, scroller } = await mountSidebar(SIDEBAR_VIRTUALIZE_THRESHOLD + 10);
  await openShortList(host);
  await scrollParentTopOutOfView(host, scroller);
  await expectShowMoreKeepsPlace(host, scroller, async (button) => {
    button.focus();
    await userEvent.keyboard("{Enter}");
  });

  const rootRows = () =>
    [...host.querySelectorAll<HTMLElement>("[data-goat2-thread-list] [data-sidebar-row]")].filter(
      (el) => el.closest("[data-launch-group]") === null && el.getAttribute("data-sidebar-row")?.includes("t-root-"),
    );
  await scrollTo(scroller, 0);
  const first = rootRows()[0]!;
  first.focus();
  await userEvent.keyboard("{ArrowDown}");
  await vi.waitFor(() => {
    const focused = document.activeElement as HTMLElement | null;
    expect(focused?.getAttribute("data-sidebar-row")).toBe(rootRows()[1]?.getAttribute("data-sidebar-row"));
    expect(inView(scroller, focused!)).toBe(true);
  });
  await userEvent.keyboard("{End}");
  await vi.waitFor(() => {
    const focused = document.activeElement as HTMLElement | null;
    expect(focused?.closest("[data-goat2-thread-list]")).not.toBeNull();
    expect(focused?.getAttribute("data-sidebar-row")).not.toBe(first.getAttribute("data-sidebar-row"));
    expect(inView(scroller, focused!)).toBe(true);
  });
  expect(scroller.scrollTop).toBeGreaterThan(10_000);
});

for (const [label, rootCount] of [
  ["virtualized", SIDEBAR_VIRTUALIZE_THRESHOLD + 10],
  ["plain", 30],
] as const) {
  it(label + " sidebar: +N more keeps the view when the parent's top has scrolled out of view", async () => {
    const { host, scroller } = await mountSidebar(rootCount);
    await openShortList(host);
    await scrollParentTopOutOfView(host, scroller);
    await expectShowMoreKeepsPlace(host, scroller);
  });

  it(label + " sidebar: +N more keeps the view at scrollTop 0", async () => {
    const { host, scroller } = await mountSidebar(rootCount);
    await openShortList(host);
    expect(scroller.scrollTop).toBe(0);
    await expectShowMoreKeepsPlace(host, scroller);
  });

  it(label + " sidebar: collapsing and reopening a group keeps its toggle under the pointer", async () => {
    const { host, scroller } = await mountSidebar(rootCount);
    await openShortList(host);
    await userEvent.click(moreButton(host)!);
    await vi.waitFor(() => expect(childRows(host)).toHaveLength(AFTER_ONE_PAGE));
    await settle();
    // Parent's top above the viewport, toggle still visible.
    await scrollTo(scroller, scroller.scrollTop + topIn(scroller, toggleOf(host)) - 8);
    const toggleTop = topIn(scroller, toggleOf(host));
    expect(inView(scroller, toggleOf(host))).toBe(true);
    const beforeScroll = scroller.scrollTop;

    await userEvent.click(toggleOf(host));
    await vi.waitFor(() => expect(toggleOf(host).getAttribute("aria-expanded")).toBe("false"));
    await settle();
    expect(Math.abs(scroller.scrollTop - beforeScroll)).toBeLessThanOrEqual(STEADY_PX);
    expect(Math.abs(topIn(scroller, toggleOf(host)) - toggleTop)).toBeLessThanOrEqual(STEADY_PX);

    await userEvent.click(toggleOf(host));
    await vi.waitFor(() => expect(childRows(host)).toHaveLength(SHORT_LIST));
    await settle();
    expect(Math.abs(scroller.scrollTop - beforeScroll)).toBeLessThanOrEqual(STEADY_PX);
    expect(Math.abs(topIn(scroller, toggleOf(host)) - toggleTop)).toBeLessThanOrEqual(STEADY_PX);
    expect(inView(scroller, childRow(host, 0)!)).toBe(true);
  });
}

