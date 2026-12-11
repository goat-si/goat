// @vitest-environment jsdom
// P6-K done-condition 2: with 1,000 threads, Cmd+K shows its first results at once from the card index the app
// already holds, and opening or typing in the palette asks the host for no thread list (PRD loading boundary).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { __resetThemeStoreForTests } from "../hooks/useTheme";
import { __resetAppearancePrefsForTests } from "../hooks/useAppearancePrefs";
import { resetConfirmDialogForTests } from "../confirmDialog";
import { setGoat2HostProjects } from "../newThreadDraft";
import { clearPalettePortStateForTests } from "./palettePort";
import type { HostThreadSearcher } from "./search";
import { V1CommandPalette } from "./V1CommandPalette";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD_COUNT = 1_000;
const BASE_MS = Date.parse("2026-11-01T00:00:00.000Z");

function threadTitle(i: number): string {
  return "Thread " + String(i).padStart(4, "0");
}

function makeCards(): Record<string, ThreadCard> {
  const base = Object.values(demoWorld().threads)[0]!.card;
  const cards: Record<string, ThreadCard> = {};
  for (let i = 1; i <= THREAD_COUNT; i += 1) {
    const id = "t-" + String(i).padStart(4, "0");
    cards[id] = {
      ...base,
      id,
      kind: "user",
      botId: null,
      title: threadTitle(i),
      projectId: null,
      parent: null,
      status: "idle",
      needsYou: null,
      archivedAt: null,
      pinnedAt: undefined,
      pinOrderKey: undefined,
      settledOverride: undefined,
      snoozedUntil: undefined,
      sideChatOf: undefined,
      // Thread 1000 is the newest.
      updatedAt: new Date(BASE_MS + i * 60_000).toISOString(),
    } as unknown as ThreadCard;
  }
  return cards;
}

function setupJsdomMeasurements(): void {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  const measureHeight = (el: Element) =>
    typeof el.className === "string" && el.className.includes("overflow-x-hidden") ? 800 : 36;
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get() { return measureHeight(this); } });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 520 });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get() { return measureHeight(this); } });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 520 });
  HTMLElement.prototype.getBoundingClientRect = function () {
    const h = measureHeight(this);
    return { width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
  };
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    private cb: ResizeObserverCallback;
    constructor(cb: ResizeObserverCallback) { this.cb = cb; }
    observe(target: Element) {
      const h = measureHeight(target);
      this.cb([{
        target,
        contentRect: { width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) },
        borderBoxSize: [{ blockSize: h, inlineSize: 520 }],
        contentBoxSize: [{ blockSize: h, inlineSize: 520 }],
        devicePixelContentBoxSize: [{ blockSize: h, inlineSize: 520 }],
      } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver);
    }
    unobserve() {}
    disconnect() {}
  };
  if (!Element.prototype.scrollIntoView) Element.prototype.scrollIntoView = vi.fn();
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function optionTexts(palette: Element): string[] {
  return Array.from(palette.querySelectorAll('[role="option"]')).map((el) => el.textContent ?? "");
}

describe("Cmd+K with 1,000 threads", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    setupJsdomMeasurements();
    localStorage.clear();
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    clearPalettePortStateForTests();
    resetConfirmDialogForTests();
    setGoat2HostProjects([], null);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
    clearPalettePortStateForTests();
    resetConfirmDialogForTests();
    setGoat2HostProjects([], null);
    localStorage.clear();
    vi.restoreAllMocks();
  });

  it("shows the newest threads on open and finds any thread by title from the card index, asking the host for no thread list", async () => {
    const world = demoWorld();
    world.projects = [];
    world.threads = Object.fromEntries(Object.entries(makeCards()).map(([id, card]) => [id, { card, lines: [] }]));
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await new Promise((resolve) => setTimeout(resolve, 25));
    expect(Object.keys(client.getSnapshot().state.cards)).toHaveLength(THREAD_COUNT);

    // The body search never answers here: whatever the palette shows comes from the card index alone.
    const searcher = vi.fn<HostThreadSearcher>(() => new Promise(() => {}));

    await act(async () => {
      root.render(createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(V1CommandPalette, {
          browse: async () => ({ error: { message: "unused" } }),
          openProjectFolder: async () => ({ error: "unused" }),
          cards: () => client.getSnapshot().state.cards,
          openThread: () => {},
          openNewThread: () => {},
          openBot: () => {},
          projectsUnavailable: () => null,
          searcher,
          connected: true,
          bots: [],
        }),
      } as Parameters<typeof HostProvider>[0]));
    });

    const framesBeforeOpen = fake.received.length;
    const openedAt = performance.now();
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true }));
    });
    const openMs = performance.now() - openedAt;

    const palette = document.querySelector('[data-testid="command-palette"]')!;
    expect(palette).not.toBeNull();
    const recent = optionTexts(palette).filter((text) => text.includes("Thread "));
    // v1 RECENT_THREAD_LIMIT: a short list of the newest threads, never all 1,000 rows.
    expect(recent.length).toBeGreaterThan(0);
    expect(recent.length).toBeLessThanOrEqual(12);
    expect(recent[0]).toContain(threadTitle(1000));
    expect(recent[1]).toContain(threadTitle(999));
    expect(palette.textContent).not.toContain(threadTitle(1));
    // Generous for a loaded CI runner; the point is no wait on the host.
    expect(openMs).toBeLessThan(2_000);

    const input = palette.querySelector("input")!;
    await act(async () => { setInputValue(input, threadTitle(42)); });
    const hits = optionTexts(palette).filter((text) => text.includes(threadTitle(42)));
    expect(hits).toHaveLength(1);

    // Opening and typing sent nothing at all: no thread-list subscription, no thread reads, no extra cards request.
    const sentWhileOpen = fake.received.slice(framesBeforeOpen).map((frame) => (frame as { type: string }).type);
    expect(sentWhileOpen).toEqual([]);
  });
});

