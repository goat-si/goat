// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BotChat } from "./app/BotChat.tsx";
import { ThreadColumn, ThreadMode } from "./threads/ThreadMode.tsx";
import { HostProvider } from "./host/HostProvider.tsx";
import { ProvidersProvider } from "./providers/context.tsx";
import { HostClient } from "./host/client.ts";
import { memoryStorage } from "./host/outbox.ts";
import type { BotRowData } from "./host/store.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "./host/wire.ts";
import { DEFAULT_UI, type UiState } from "./ui-state/uiState.ts";
import { ThreadFind } from "./timeline/ThreadFind.tsx";
import {
  closeThreadFind,
  openThreadFind,
  useThreadFindStore,
} from "./components/chat/threadFindStore.ts";
import { ExpandedImageDialog } from "./components/chat/ExpandedImageDialog.tsx";
import type { ExpandedImagePreview } from "./components/chat/ExpandedImagePreview.tsx";
import { surfaceShortcutActionForKey } from "./components/RightPanelTabs.tsx";
import { registerCommands } from "./shortcuts/dispatcher.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function keyDownEvent(
  key: string,
  options: { isComposing?: boolean; keyCode?: number; bubbles?: boolean; cancelable?: boolean } = {},
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key,
    isComposing: options.isComposing ?? false,
    bubbles: options.bubbles ?? true,
    cancelable: options.cancelable ?? true,
  });
  if (options.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: options.keyCode, configurable: true });
  }
  return event;
}

beforeEach(() => {
  document.body.innerHTML = "";
  closeThreadFind();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  closeThreadFind();
  vi.restoreAllMocks();
});

describe("W7-3b IME guards in v1/seam handlers", () => {
  it("ThreadFind ignores Escape when isComposing is true or keyCode is 229", () => {
    openThreadFind("thread-ime-1");
    render(
      createElement(
        ThreadFind,
        {
          enabled: true,
          threadKey: "thread-ime-1",
          items: [],
          hasOlder: false,
          loading: false,
          pageError: null,
          onLoadOlder: vi.fn(),
          connected: true,
        } as unknown as React.ComponentProps<typeof ThreadFind>,
        createElement("div", null, "timeline"),
      ),
    );
    expect(useThreadFindStore.getState().threadKey).toBe("thread-ime-1");

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(useThreadFindStore.getState().threadKey).toBe("thread-ime-1");

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(useThreadFindStore.getState().threadKey).toBeNull();
  });

  it("ExpandedImageDialog ignores Escape and Arrow navigation during IME composition", () => {
    const onClose = vi.fn();
    const preview: ExpandedImagePreview = {
      images: [
        { src: "https://example.com/1.png", name: "one.png" },
        { src: "https://example.com/2.png", name: "two.png" },
      ],
      index: 0,
    };
    render(createElement(ExpandedImageDialog, { preview, onClose }));
    expect(document.body.textContent).toContain("one.png");

    act(() => {
      window.dispatchEvent(keyDownEvent("ArrowRight", { isComposing: true, keyCode: 39 }));
      window.dispatchEvent(keyDownEvent("ArrowRight", { isComposing: false, keyCode: 229 }));
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(onClose).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("one.png");

    act(() => {
      window.dispatchEvent(keyDownEvent("ArrowRight", { isComposing: false, keyCode: 39 }));
    });
    expect(document.body.textContent).toContain("two.png");

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("RightPanelTabs surfaceShortcutActionForKey ignores isComposing and keyCode 229", () => {
    const actions = [{ id: "terminal", available: true, shortcut: "t" }] as const;
    const base = {
      altKey: false,
      ctrlKey: false,
      metaKey: false,
      defaultPrevented: false,
      key: "t",
    };

    expect(surfaceShortcutActionForKey(actions, { ...base, isComposing: true, keyCode: 84 })).toBeNull();
    expect(surfaceShortcutActionForKey(actions, { ...base, isComposing: false, keyCode: 229 })).toBeNull();
    expect(surfaceShortcutActionForKey(actions, { ...base, isComposing: false, keyCode: 84 })?.id).toBe(
      "terminal",
    );
  });

  it("registerCommands observer ignores IME composing and keyCode 229 events", () => {
    const observe = vi.fn();
    const unregister = registerCommands({}, { observe });
    try {
      window.dispatchEvent(keyDownEvent("PageDown", { isComposing: true, keyCode: 34 }));
      window.dispatchEvent(keyDownEvent("PageDown", { isComposing: false, keyCode: 229 }));
      expect(observe).not.toHaveBeenCalled();

      window.dispatchEvent(keyDownEvent("PageDown", { isComposing: false, keyCode: 34 }));
      expect(observe).toHaveBeenCalledTimes(1);
    } finally {
      unregister();
    }
  });
});

const THREAD_CONTEXT_DRAG_MIME = "application/x-goat-thread-context";

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();

  send(frame: ClientFrame) {
    this.sent.push(frame);
  }

  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }

  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }

  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }

  close() {}
}

function makeCard(id: string, title: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    title,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/tmp/demo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:01Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

function seedCards(transport: TestTransport, cards: readonly ThreadCard[]) {
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!cardsSub || cardsSub.type !== "subscribe_cards") return;
  for (const card of cards) {
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
  }
  transport.emit({
    type: "cards_caught_up",
    subId: cardsSub.subId,
    cursor: { epoch: "e1", cardSeq: cards.length },
  });
}

function seedQueuedInputs(transport: TestTransport, threadId: string) {
  const sub = transport.sent.find(
    (f): f is Extract<ClientFrame, { type: "subscribe_thread" }> =>
      f.type === "subscribe_thread" && f.threadId === threadId,
  );
  if (!sub) throw new Error(`Missing subscribe_thread frame for ${threadId}`);
  act(() => {
    transport.emit({
      type: "thread_event",
      subId: sub.subId,
      threadId,
      line: {
        seq: 1,
        at: "2026-12-01T00:00:01Z",
        type: "input.accepted",
        inputId: "q-1",
        from: { kind: "user" },
        mode: "followup",
        text: "First queued message",
        clientRequestId: "c-q-1",
      } as unknown as Extract<HostFrame, { type: "thread_event" }>["line"],
    });
    transport.emit({
      type: "thread_event",
      subId: sub.subId,
      threadId,
      line: {
        seq: 2,
        at: "2026-12-01T00:00:02Z",
        type: "input.accepted",
        inputId: "q-2",
        from: { kind: "user" },
        mode: "followup",
        text: "Second queued message",
        clientRequestId: "c-q-2",
      } as unknown as Extract<HostFrame, { type: "thread_event" }>["line"],
    });
    transport.emit({
      type: "thread_caught_up",
      subId: sub.subId,
      threadId,
      cursor: { epoch: "e1", seq: 2 },
    });
  });
}

function dropThreadContextChip(surface: HTMLElement, threadId: string) {
  const dt = {
    types: [THREAD_CONTEXT_DRAG_MIME],
    files: [],
    dropEffect: "",
    getData: (type: string) =>
      type === THREAD_CONTEXT_DRAG_MIME ? JSON.stringify({ threadId }) : "",
  };
  const dropEvent = new Event("drop", { bubbles: true, cancelable: true });
  Object.defineProperty(dropEvent, "dataTransfer", { value: dt });
  surface.dispatchEvent(dropEvent);
}

function mountWithHost(client: HostClient, element: ReactNode): HTMLDivElement {
  return render(
    createElement(
      HostProvider,
      {
        value: {
          client,
          desktop: false,
          build: null,
          now: () => new Date("2026-12-01T00:01:00Z"),
        },
      } as Parameters<typeof HostProvider>[0],
      createElement(ProvidersProvider, { port: null } as unknown as React.ComponentProps<typeof ProvidersProvider>, element),
    ),
  );
}

describe("U-19 CJK IME guards in App.tsx and ThreadMode.tsx + ThreadMode bell wiring", () => {
  const origMatchMedia = window.matchMedia;
  const origRAF = globalThis.requestAnimationFrame;
  const origCAF = globalThis.cancelAnimationFrame;
  const origRO = globalThis.ResizeObserver;

  beforeEach(() => {
    window.localStorage.clear();
    window.matchMedia = vi.fn((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(() => false),
    })) as unknown as typeof window.matchMedia;
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      cb(0);
      return 1;
    }) as typeof requestAnimationFrame;
    globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
    if (typeof globalThis.ResizeObserver === "undefined") {
      globalThis.ResizeObserver = class {
        observe() {}
        unobserve() {}
        disconnect() {}
      } as unknown as typeof ResizeObserver;
    }
  });

  afterEach(() => {
    window.matchMedia = origMatchMedia;
    globalThis.requestAnimationFrame = origRAF;
    globalThis.cancelAnimationFrame = origCAF;
    globalThis.ResizeObserver = origRO;
  });

  it("App.tsx (BotChat) guards btn Enter/Space, queued reorder grip ArrowUp/ArrowDown, and sendBtn Enter/Space against IME composition", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const botCard = makeCard("t-bot-ime", "GOAT", { kind: "bot", botId: "main", followUpMode: "followup" });
    const refCard = makeCard("t-ref-ime", "Reference Thread", { cardSeq: 2 });
    seedCards(transport, [botCard, refCard]);

    const bot: BotRowData = {
      botId: "main",
      name: "GOAT",
      purpose: "Chief of staff",
      role: "main",
      face: { shape: "squircle", color: "goat", goat: true },
      threadId: "t-bot-ime",
      card: botCard,
      state: "idle",
      line: "",
      updatedAt: "2026-12-01T00:00:01Z",
    };

    const host = mountWithHost(client, createElement(BotChat, { bot, onOpenTask: () => {} }));
    seedQueuedInputs(transport, "t-bot-ime");

    // 1. App.tsx `btn` helper: queue header toggle via Enter and Space
    const collapseHeader = host.querySelector<HTMLElement>('[aria-label="Collapse queued messages"]');
    expect(collapseHeader).not.toBeNull();
    if (!collapseHeader) throw new Error("Missing queue banner header");
    expect(collapseHeader.getAttribute("aria-expanded")).toBe("true");

    act(() => {
      collapseHeader.dispatchEvent(keyDownEvent("Enter", { isComposing: true, keyCode: 13 }));
      collapseHeader.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 229 }));
      collapseHeader.dispatchEvent(keyDownEvent(" ", { isComposing: true, keyCode: 32 }));
      collapseHeader.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 229 }));
    });
    expect(collapseHeader.getAttribute("aria-expanded")).toBe("true");

    // Normal Enter collapses, normal Space re-expands
    act(() => {
      collapseHeader.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 13 }));
    });
    const expandHeader = host.querySelector<HTMLElement>('[aria-label="Expand queued messages"]');
    expect(expandHeader).not.toBeNull();
    expect(expandHeader?.getAttribute("aria-expanded")).toBe("false");

    act(() => {
      expandHeader?.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 32 }));
    });
    expect(host.querySelector('[aria-label="Collapse queued messages"]')?.getAttribute("aria-expanded")).toBe("true");

    // 2. App.tsx queued reorder `grip`: ArrowUp / ArrowDown
    const grips = host.querySelectorAll<HTMLElement>('[aria-label="Reorder queued message (arrow keys)"]');
    expect(grips.length).toBe(2);
    const firstGrip = grips[0];
    const secondGrip = grips[1];
    if (!firstGrip || !secondGrip) throw new Error("Missing queued reorder grips");

    const reorderCommands = () =>
      transport.sent.filter(
        (f): f is Extract<ClientFrame, { type: "reorder_queued" }> => f.type === "reorder_queued",
      );

    act(() => {
      firstGrip.dispatchEvent(keyDownEvent("ArrowDown", { isComposing: true, keyCode: 40 }));
      firstGrip.dispatchEvent(keyDownEvent("ArrowDown", { isComposing: false, keyCode: 229 }));
      secondGrip.dispatchEvent(keyDownEvent("ArrowUp", { isComposing: true, keyCode: 38 }));
      secondGrip.dispatchEvent(keyDownEvent("ArrowUp", { isComposing: false, keyCode: 229 }));
    });
    expect(reorderCommands()).toHaveLength(0);

    act(() => {
      firstGrip.dispatchEvent(keyDownEvent("ArrowDown", { isComposing: false, keyCode: 40 }));
    });
    expect(reorderCommands()).toHaveLength(1);
    expect(reorderCommands()[0]).toMatchObject({
      type: "reorder_queued",
      threadId: "t-bot-ime",
      inputIds: ["q-2", "q-1"],
    });

    act(() => {
      secondGrip.dispatchEvent(keyDownEvent("ArrowUp", { isComposing: false, keyCode: 38 }));
    });
    expect(reorderCommands()).toHaveLength(2);
    expect(reorderCommands()[1]).toMatchObject({
      type: "reorder_queued",
      threadId: "t-bot-ime",
      inputIds: ["q-2", "q-1"],
    });

    // 3. App.tsx `sendBtn`: Enter / Space
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]');
    const sendBtn = host.querySelector<HTMLElement>("[data-send]");
    expect(surface).not.toBeNull();
    expect(sendBtn).not.toBeNull();
    if (!surface || !sendBtn) throw new Error("Missing composer surface or send button");

    const sendFrames = () =>
      transport.sent.filter(
        (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
      );

    await act(async () => {
      dropThreadContextChip(surface, "t-ref-ime");
    });

    await act(async () => {
      sendBtn.dispatchEvent(keyDownEvent("Enter", { isComposing: true, keyCode: 13 }));
      sendBtn.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 229 }));
      sendBtn.dispatchEvent(keyDownEvent(" ", { isComposing: true, keyCode: 32 }));
      sendBtn.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 229 }));
    });
    expect(sendFrames()).toHaveLength(0);

    await act(async () => {
      sendBtn.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 13 }));
    });
    expect(sendFrames()).toHaveLength(1);

    await act(async () => {
      dropThreadContextChip(surface, "t-ref-ime");
    });
    await act(async () => {
      sendBtn.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 32 }));
    });
    expect(sendFrames()).toHaveLength(2);
  });

  it("ThreadMode.tsx (ThreadColumn) guards btn Enter/Space, queued reorder grip ArrowUp/ArrowDown, and send Enter/Space against IME composition", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const cardA = makeCard("t-thread-ime", "Active Thread");
    const cardB = makeCard("t-ref-thread", "Reference Plan", { cardSeq: 2 });
    seedCards(transport, [cardA, cardB]);

    const host = mountWithHost(
      client,
      createElement(ThreadColumn, { card: cardA, onStarted: () => {} }),
    );
    seedQueuedInputs(transport, "t-thread-ime");

    // 1. ThreadMode.tsx `btn` helper: queue header toggle via Enter and Space
    const collapseHeader = host.querySelector<HTMLElement>('[aria-label="Collapse queued messages"]');
    expect(collapseHeader).not.toBeNull();
    if (!collapseHeader) throw new Error("Missing queue banner header");
    expect(collapseHeader.getAttribute("aria-expanded")).toBe("true");

    act(() => {
      collapseHeader.dispatchEvent(keyDownEvent("Enter", { isComposing: true, keyCode: 13 }));
      collapseHeader.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 229 }));
      collapseHeader.dispatchEvent(keyDownEvent(" ", { isComposing: true, keyCode: 32 }));
      collapseHeader.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 229 }));
    });
    expect(collapseHeader.getAttribute("aria-expanded")).toBe("true");

    act(() => {
      collapseHeader.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 13 }));
    });
    const expandHeader = host.querySelector<HTMLElement>('[aria-label="Expand queued messages"]');
    expect(expandHeader).not.toBeNull();
    expect(expandHeader?.getAttribute("aria-expanded")).toBe("false");

    act(() => {
      expandHeader?.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 32 }));
    });
    expect(host.querySelector('[aria-label="Collapse queued messages"]')?.getAttribute("aria-expanded")).toBe("true");

    // 2. ThreadMode.tsx queued reorder `grip`: ArrowUp / ArrowDown
    const grips = host.querySelectorAll<HTMLElement>('[aria-label="Reorder queued message (arrow keys)"]');
    expect(grips.length).toBe(2);
    const firstGrip = grips[0];
    const secondGrip = grips[1];
    if (!firstGrip || !secondGrip) throw new Error("Missing queued reorder grips");

    const reorderCommands = () =>
      transport.sent.filter(
        (f): f is Extract<ClientFrame, { type: "reorder_queued" }> => f.type === "reorder_queued",
      );

    act(() => {
      firstGrip.dispatchEvent(keyDownEvent("ArrowDown", { isComposing: true, keyCode: 40 }));
      firstGrip.dispatchEvent(keyDownEvent("ArrowDown", { isComposing: false, keyCode: 229 }));
      secondGrip.dispatchEvent(keyDownEvent("ArrowUp", { isComposing: true, keyCode: 38 }));
      secondGrip.dispatchEvent(keyDownEvent("ArrowUp", { isComposing: false, keyCode: 229 }));
    });
    expect(reorderCommands()).toHaveLength(0);

    act(() => {
      firstGrip.dispatchEvent(keyDownEvent("ArrowDown", { isComposing: false, keyCode: 40 }));
    });
    expect(reorderCommands()).toHaveLength(1);
    expect(reorderCommands()[0]).toMatchObject({
      type: "reorder_queued",
      threadId: "t-thread-ime",
      inputIds: ["q-2", "q-1"],
    });

    act(() => {
      secondGrip.dispatchEvent(keyDownEvent("ArrowUp", { isComposing: false, keyCode: 38 }));
    });
    expect(reorderCommands()).toHaveLength(2);
    expect(reorderCommands()[1]).toMatchObject({
      type: "reorder_queued",
      threadId: "t-thread-ime",
      inputIds: ["q-2", "q-1"],
    });

    // 3. ThreadMode.tsx `send` button: Enter / Space
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]');
    const sendBtn = host.querySelector<HTMLElement>("[data-send]");
    expect(surface).not.toBeNull();
    expect(sendBtn).not.toBeNull();
    if (!surface || !sendBtn) throw new Error("Missing composer surface or send button");

    const sendFrames = () =>
      transport.sent.filter(
        (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
      );

    await act(async () => {
      dropThreadContextChip(surface, "t-ref-thread");
    });

    await act(async () => {
      sendBtn.dispatchEvent(keyDownEvent("Enter", { isComposing: true, keyCode: 13 }));
      sendBtn.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 229 }));
      sendBtn.dispatchEvent(keyDownEvent(" ", { isComposing: true, keyCode: 32 }));
      sendBtn.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 229 }));
    });
    expect(sendFrames()).toHaveLength(0);

    await act(async () => {
      sendBtn.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 13 }));
    });
    expect(sendFrames()).toHaveLength(1);

    await act(async () => {
      dropThreadContextChip(surface, "t-ref-thread");
    });
    await act(async () => {
      sendBtn.dispatchEvent(keyDownEvent(" ", { isComposing: false, keyCode: 32 }));
    });
    expect(sendFrames()).toHaveLength(2);
  });

  it("ThreadMode wires SharedTitlebarControls bell to toggle Activity vs Projects sidebar view without hijacking to Inbox", async () => {
    window.localStorage.removeItem("goat2:v1-client-settings");
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeCard("t-bell-1", "Thread Bell Test");
    seedCards(transport, [card]);

    const setUi = vi.fn();
    const onToggleActivity = vi.fn();
    const baseUi: UiState = {
      ...DEFAULT_UI,
      mode: "threads",
      sidebarOpen: true,
      threadId: "t-bell-1",
    };

    // Case 1: explicit activityActive + onToggleActivity props
    let host = mountWithHost(
      client,
      createElement(ThreadMode, {
        ui: baseUi,
        setUi,
        rail: createElement("div"),
        lights: createElement("div"),
        stamp: createElement("div"),
        toggleSidebar: vi.fn(),
        bellCount: 2,
        activityActive: true,
        onToggleActivity,
      }),
    );

    expect(host.querySelector("[data-thread-sidebar-bell]")).toBeNull();
    let organizeBtn = host.querySelector<HTMLButtonElement>("[data-sidebar-organize-trigger]");
    expect(organizeBtn).not.toBeNull();
    expect(organizeBtn?.getAttribute("aria-label")).toBe("Organize sidebar");
    expect(organizeBtn?.getAttribute("aria-current")).toBeNull();
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();

    setUi.mockClear();
    await act(async () => {
      organizeBtn?.click();
      await Promise.resolve();
    });
    const groupByRow = document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]');
    expect(groupByRow).not.toBeNull();
    await act(async () => {
      groupByRow?.click();
      await Promise.resolve();
    });
    const projectOption = document.body.querySelector<HTMLButtonElement>('[data-organize-group="project"]');
    expect(projectOption).not.toBeNull();
    act(() => {
      projectOption?.click();
    });
    expect(onToggleActivity).toHaveBeenCalledTimes(1);
    expect(setUi).not.toHaveBeenCalled();

    cleanup?.();
    cleanup = null;

    // Case 2: omitted props fall back to live ClientSettings Activity <-> Projects toggle (never navigates to Inbox)
    host = mountWithHost(
      client,
      createElement(ThreadMode, {
        ui: baseUi,
        setUi,
        rail: createElement("div"),
        lights: createElement("div"),
        stamp: createElement("div"),
        toggleSidebar: vi.fn(),
        bellCount: 2,
      }),
    );

    organizeBtn = host.querySelector<HTMLButtonElement>("[data-sidebar-organize-trigger]");
    expect(organizeBtn).not.toBeNull();
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();
    expect(host.querySelector("[data-sidebar-organize-indicator]")).toBeNull();

    setUi.mockClear();
    await act(async () => {
      organizeBtn?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-section="group-by"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="project"]')?.click();
      await Promise.resolve();
    });
    expect(setUi).not.toHaveBeenCalledWith(expect.objectContaining({ mode: "inbox" }));
    expect(host.querySelector("[data-sidebar-organize-indicator]")).not.toBeNull();
    expect(host.querySelector('[data-sidebar-view="projects"]')).not.toBeNull();

    // Selecting GOAT again restores Activity view
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-organize-group="goat"]')?.click();
      await Promise.resolve();
    });
    expect(host.querySelector("[data-sidebar-organize-indicator]")).toBeNull();
    expect(host.querySelector('[data-sidebar-view="activity"]')).not.toBeNull();
  });
});
