// @vitest-environment jsdom
// Owner rule 2026-12-05: a sidebar group's "Show more" lasts while the group stays open and across live updates, and
// collapsing the group resets it, so opening it again shows the short list. GOAT 1 keeps it across a collapse
// (useLaunchGroups.ts:116-125 toggle leaves the session showAll set alone; Sidebar.tsx:534 toggleSettledShelf leaves
// settledTail alone, both at 916b5ccc1b2); the owner's rule wins here.
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";
import { resetLaunchGroupSession } from "../components/sidebar/useLaunchGroups.ts";
import { V1I18n } from "../i18n.tsx";
import { clearThreadSidebarScope, clearThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { resetLaunchGroupShowMore } from "./launchGroupShowMore.ts";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function card(id: string, title: string, minutesAgo: number, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/goat2",
    },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    archivedAt: null,
    updatedAt: new Date(Date.parse("2026-12-05T07:00:00.000Z") - minutesAgo * 60_000).toISOString(),
    appliedSeq: 1,
    ...patch,
  } as unknown as ThreadCard;
}

const noop = () => {};
const hostClient = () => new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });

/** The sidebar list with its Threads shelf open state held the way ThreadMode holds it. */
function Sidebar({ cards }: { readonly cards: Record<string, ThreadCard> }) {
  const [foldOpen, setFoldOpen] = useState(true);
  return createElement(ThreadSidebarList, {
    cards,
    activeThreadId: null,
    providers: null,
    projects: [],
    foldOpen,
    onFoldOpenChange: setFoldOpen,
    snoozedOpen: false,
    onSnoozedOpenChange: noop,
    onOpenThread: noop,
    onPin: noop,
    onUnpin: noop,
    onReorderPinned: async () => true,
    onRename: noop,
    onSettle: noop,
    onUnsettle: noop,
    onSnooze: noop,
    onUnsnooze: noop,
    onSetAutoSettle: noop,
    onArchive: noop,
    onRegenerateTitle: noop,
    onDelete: noop,
    onError: noop,
    onMarkThreadsRead: async () => new Set<string>(),
  });
}

let cleanup: (() => void) | null = null;

function mount(cards: Record<string, ThreadCard>) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const client = hostClient();
  const render = (next: Record<string, ThreadCard>) =>
    act(() => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>, {
            value: { client, now: () => new Date("2026-12-05T07:10:00.000Z"), desktop: false, build: null },
            children: createElement(Sidebar, { cards: next }),
          }),
        ),
      );
    });
  render(cards);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return { container, rerender: render };
}

/** How many of the titles `${prefix} 1..max` the sidebar lists. */
function listed(container: HTMLElement, prefix: string, max: number): number {
  const text = container.textContent ?? "";
  let count = 0;
  for (let i = 1; i <= max; i++) if (new RegExp(`${prefix} ${i}(?!\\d)`).test(text)) count++;
  return count;
}

async function click(element: Element | null | undefined) {
  expect(element).toBeTruthy();
  await act(async () => {
    (element as HTMLElement).click();
  });
}

beforeEach(() => {
  window.localStorage.clear();
  resetLaunchGroupSession();
  resetLaunchGroupShowMore();
  setGoat2Navigator(() => {});
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.scrollIntoView !== "function") {
    Element.prototype.scrollIntoView = () => {};
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  clearThreadSidebarSearch();
  clearThreadSidebarScope();
  resetLaunchGroupSession();
  resetLaunchGroupShowMore();
  window.localStorage.clear();
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("sidebar Show more resets when its group is collapsed", () => {
  const parent = card("p-launch", "Coordinator", 0);
  const launchedBy = {
    kind: "launch" as const,
    threadId: parent.id,
    environmentId: null,
    environmentLabel: null,
    threadTitle: parent.title,
    via: "thread_launch" as const,
  };
  const worker = (i: number) => card(`w-${i}`, `Worker ${i}`, 30 - i, { launchedBy });
  const launchCards = (count: number): Record<string, ThreadCard> => {
    const cards: Record<string, ThreadCard> = { [parent.id]: parent };
    for (let i = 1; i <= count; i++) cards[`w-${i}`] = worker(i);
    return cards;
  };
  const groupToggle = (container: HTMLElement) =>
    container.querySelector<HTMLButtonElement>('button[aria-label^="Launched threads:"]');
  const moreButton = (container: HTMLElement) =>
    [...container.querySelectorAll<HTMLButtonElement>("[data-launch-group] button")].find((b) => /^\+\d+ more$/.test(b.textContent ?? ""));

  it("a launch group opened again after a collapse lists the short list, not every launched thread", async () => {
    const { container } = mount(launchCards(8));
    await click(groupToggle(container));
    expect(listed(container, "Worker", 8)).toBe(5);
    expect(moreButton(container)?.textContent).toBe("+3 more");

    await click(moreButton(container));
    expect(listed(container, "Worker", 8)).toBe(8);
    expect(moreButton(container)).toBeUndefined();

    await click(groupToggle(container));
    expect(groupToggle(container)?.getAttribute("aria-expanded")).toBe("false");
    await click(groupToggle(container));
    expect(groupToggle(container)?.getAttribute("aria-expanded")).toBe("true");
    expect(listed(container, "Worker", 8)).toBe(5);
    expect(moreButton(container)?.textContent).toBe("+3 more");
  });

  it("a launch group shown in full stays in full when a new launched thread arrives", async () => {
    const { container, rerender } = mount(launchCards(8));
    await click(groupToggle(container));
    await click(moreButton(container));
    expect(listed(container, "Worker", 8)).toBe(8);

    rerender(launchCards(9));
    expect(groupToggle(container)?.getAttribute("aria-expanded")).toBe("true");
    expect(listed(container, "Worker", 9)).toBe(9);
    expect(moreButton(container)).toBeUndefined();
  });

  // PERF-P1-05: "+N more" on a large launch reveals the next page of finished threads, not every launched thread at
  // once (needs-you and running threads sort first and are never paged away).
  it("a large launch group pages its launched threads 50 at a time", async () => {
    const { container } = mount(launchCards(130));
    await click(groupToggle(container));
    expect(listed(container, "Worker", 130)).toBe(5);
    expect(moreButton(container)?.textContent).toBe("+50 more");

    await click(moreButton(container));
    expect(listed(container, "Worker", 130)).toBe(55);
    expect(moreButton(container)?.textContent).toBe("+50 more");
    await click(moreButton(container));
    expect(listed(container, "Worker", 130)).toBe(105);
    expect(moreButton(container)?.textContent).toBe("+25 more");
    await click(moreButton(container));
    expect(listed(container, "Worker", 130)).toBe(130);
    expect(moreButton(container)).toBeUndefined();

    await click(groupToggle(container));
    await click(groupToggle(container));
    expect(listed(container, "Worker", 130)).toBe(5);
  });

  const settledCards = (count: number): Record<string, ThreadCard> =>
    Object.fromEntries(
      Array.from({ length: count }, (_, k) => {
        const i = k + 1;
        return [`s-${i}`, card(`s-${i}`, `Settled ${i}`, 100 - i)];
      }),
    );
  const shelfToggle = (container: HTMLElement) =>
    container.querySelector<HTMLButtonElement>('[data-testid="sidebar-settled-shelf-toggle"]');
  const shelfMore = (container: HTMLElement) =>
    container.querySelector<HTMLButtonElement>('[data-sidebar-row="settled:more"]');

  it("the Threads shelf opened again after a collapse lists its first page again", async () => {
    const { container } = mount(settledCards(14));
    expect(listed(container, "Settled", 14)).toBe(10);
    expect(shelfMore(container)?.textContent).toBe("Show 4 more");

    await click(shelfMore(container));
    expect(listed(container, "Settled", 14)).toBe(14);
    expect(shelfMore(container)).toBeNull();

    await click(shelfToggle(container));
    expect(shelfToggle(container)?.getAttribute("aria-expanded")).toBe("false");
    await click(shelfToggle(container));
    expect(shelfToggle(container)?.getAttribute("aria-expanded")).toBe("true");
    expect(listed(container, "Settled", 14)).toBe(10);
    expect(shelfMore(container)?.textContent).toBe("Show 4 more");
  });

  it("the Threads shelf keeps its extra page when a new thread arrives", async () => {
    const { container, rerender } = mount(settledCards(14));
    await click(shelfMore(container));
    expect(listed(container, "Settled", 14)).toBe(14);

    rerender(settledCards(15));
    expect(shelfToggle(container)?.getAttribute("aria-expanded")).toBe("true");
    expect(listed(container, "Settled", 15)).toBe(15);
    expect(shelfMore(container)).toBeNull();
  });
});
