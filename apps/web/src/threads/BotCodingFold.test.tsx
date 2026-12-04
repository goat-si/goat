// @vitest-environment jsdom
// The "Bots · N running" fold at the top of Threads (D5, S2c-web): hidden until the cards are settled and while no bot
// runs coding work, one collapsed line otherwise; its header only folds and unfolds, its rows open the coding thread.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { UiStore } from "../ui-state/uiState.ts";
import { BotCodingFold } from "./BotCodingFold.tsx";

class StubTransport implements Transport {
  state: ConnectionState = "closed";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (frame.type === "subscribe_projects") this.emit({ type: "projects", subId: frame.subId, projects: [] });
  }
  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => { this.frameCbs.delete(cb); };
  }
  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => { this.stateCbs.delete(cb); };
  }
  open(): void {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
  close(): void {
    for (const cb of this.stateCbs) cb("closed");
  }
  cardsSubId(): string {
    const sub = [...this.sent].reverse().find((f) => f.type === "subscribe_cards");
    if (!sub || sub.type !== "subscribe_cards") throw new Error("expected subscribe_cards before cards");
    return sub.subId;
  }
  cards(cards: ReadonlyArray<ThreadCard>, caughtUp = true): void {
    const subId = this.cardsSubId();
    this.emit({ type: "bot_changed", subId, bot: { botId: "scout", name: "Scout" } as never });
    for (const card of cards) this.emit({ type: "card_changed", subId, card });
    if (caughtUp) this.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: cards.length } });
  }
}

let seq = 0;
function card(id: string, extra: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id, kind: "user", title: id, projectId: null, botId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "/tmp/w" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
    followUpMode: "steer", archivedAt: null, updatedAt: "2026-12-01T01:00:00Z", epoch: "e1", appliedSeq: 1, cardSeq: ++seq, ...extra,
  } as ThreadCard;
}
const launchedBy = (threadId: string) =>
  ({ kind: "launch", threadId, environmentId: null, environmentLabel: null, threadTitle: null }) as NonNullable<ThreadCard["launchedBy"]>;
const botCard = card("t-scout", { kind: "bot", botId: "scout", title: "Scout" });
const coding = (id: string, title: string, extra: Partial<ThreadCard> = {}) =>
  card(id, { title, botWorkKind: "coding", activeRunId: "run-" + id, activeRunStartedAt: "2026-12-01T01:00:00Z", launchedBy: launchedBy("t-scout"), status: "running", ...extra });
const finished = (c: ThreadCard): ThreadCard => {
  const { activeRunId: _run, activeRunStartedAt: _at, ...rest } = c;
  return { ...rest, status: "idle", cardSeq: ++seq } as ThreadCard;
};

let root: Root | null = null;
let host: HTMLDivElement | null = null;

beforeEach(() => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  window.localStorage.clear();
  if (!("fonts" in document)) {
    Object.defineProperty(document, "fonts", { configurable: true, value: { addEventListener() {}, removeEventListener() {}, ready: Promise.resolve() } });
  }
  if (typeof window.ResizeObserver === "undefined") {
    Object.defineProperty(window, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: (query: string) => ({ matches: false, media: query, onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false }),
    });
  }
});

afterEach(() => {
  if (root) act(() => root!.unmount());
  root = null;
  host?.remove();
  host = null;
  window.localStorage.clear();
  vi.restoreAllMocks();
});

function mountFold(onOpenThread: (key: string) => void, activeThreadId: string | null = null) {
  const transport = new StubTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => {
    root!.render(createElement(HostProvider, {
      value: { client, desktop: false, build: null, now: () => new Date("2026-12-01T02:00:00Z") },
      children: createElement(BotCodingFold, { activeThreadId, onOpenThread }),
    }));
  });
  return transport;
}

// The client publishes cards to React on animation frames (host/client.ts): emit, then let two frames pass.
async function emitted(emit: () => void) {
  await act(async () => {
    emit();
    for (let i = 0; i < 2; i++) await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  });
}

const fold = () => host!.querySelector<HTMLElement>("[data-bot-coding-fold]");
const header = () => fold()?.querySelector<HTMLButtonElement>("[data-bot-coding-fold-toggle]") ?? null;
const rows = () => [...(fold()?.querySelectorAll<HTMLButtonElement>("[data-bot-coding-fold-row]") ?? [])];

describe("BotCodingFold", () => {
  it("draws nothing before the cards are settled, nor while no bot runs coding work", async () => {
    const transport = mountFold(() => {});
    // Cards still arriving: a running coding card is there, but the count is not known yet.
    await emitted(() => transport.cards([botCard, coding("t-a", "Fix login")], false));
    expect(fold()).toBeNull();
    // Settled with general work, unclassified work and finished coding work only: still nothing.
    await emitted(() => transport.cards([
      card("t-general", { botWorkKind: "general", activeRunId: "run-g", launchedBy: launchedBy("t-scout") }),
      card("t-unclassified", { activeRunId: "run-u", launchedBy: launchedBy("t-scout"), title: "Refactor the parser" }),
      finished(coding("t-a", "Fix login")),
    ]));
    expect(fold()).toBeNull();
  });

  it("is one collapsed line whose header only folds and unfolds; a row opens its coding thread", async () => {
    const opened = vi.fn();
    const transport = mountFold(opened, "t-b");
    await emitted(() => transport.cards([botCard, coding("t-a", "Fix login"), coding("t-b", "Port parser", { activeRunStartedAt: "2026-12-01T01:30:00Z" }),
      card("t-general", { botWorkKind: "general", activeRunId: "run-g", launchedBy: launchedBy("t-scout") })]));
    expect(header()?.textContent).toBe("Bots · 2 running");
    expect(header()?.getAttribute("aria-expanded")).toBe("false");
    expect(header()?.getAttribute("type")).toBe("button");
    expect(rows()).toHaveLength(0);

    act(() => header()!.click());
    expect(header()?.getAttribute("aria-expanded")).toBe("true");
    const listId = header()?.getAttribute("aria-controls");
    expect(listId ? document.getElementById(listId)?.tagName : null).toBe("UL");
    expect(rows().map((r) => r.textContent)).toEqual(["Port parserScout", "Fix loginScout"]);
    expect(rows()[0]?.getAttribute("aria-current")).toBe("true");
    expect(rows()[1]?.hasAttribute("aria-current")).toBe(false);
    expect(opened).not.toHaveBeenCalled();

    act(() => rows()[1]!.click());
    expect(opened).toHaveBeenCalledExactlyOnceWith("t-a");

    act(() => header()!.click());
    expect(header()?.getAttribute("aria-expanded")).toBe("false");
    expect(rows()).toHaveLength(0);
    expect(opened).toHaveBeenCalledTimes(1);
  });

  it("drops a coding thread whose run ended, and the whole line with the last one", async () => {
    const transport = mountFold(() => {});
    const a = coding("t-a", "Fix login");
    const b = coding("t-b", "Port parser");
    await emitted(() => transport.cards([botCard, a, b]));
    act(() => header()!.click());
    expect(rows()).toHaveLength(2);
    await emitted(() => transport.cards([finished(a)], false));
    expect(header()?.textContent).toBe("Bots · 1 running");
    expect(rows().map((r) => r.textContent)).toEqual(["Port parserScout"]);
    await emitted(() => transport.cards([finished(b)], false));
    expect(fold()).toBeNull();
  });
});

describe("Threads with the bot coding fold", () => {
  it("keeps the open coding thread on screen when its run ends and lists it as a thread again", async () => {
    const transport = new StubTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const running = coding("t-code", "Fix login");
    transport.cards([botCard, running, card("t-user", { title: "My own thread" })]);
    const store = new UiStore({ mode: "threads", threadId: "t-code", sidebarOpen: true, threadsFoldOpen: true }, null);
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
    await act(async () => {
      root!.render(createElement(HostProvider, {
        value: { client, desktop: false, build: null, now: () => new Date("2026-12-01T02:00:00Z") },
        children: createElement(App, { ui: store, scene: null }),
      }));
      await Promise.resolve();
    });
    const list = () => host!.querySelector("[data-thread-sidebar-list]")?.textContent ?? "";
    expect(header()?.textContent).toBe("Bots · 1 running");
    expect(list()).toContain("My own thread");
    expect(list()).not.toContain("Fix login");
    expect(host.querySelector("[data-new-thread]")).toBeNull();

    await emitted(() => transport.cards([finished(running)], false));
    // The list draws new cards at most every 100 ms (VISIBLE_CARDS_INTERVAL_MS, v1/seam/goat2/sidebar/ThreadSidebarList.tsx;
    // not imported: that pulls the v1 tree into this project's typecheck): wait for it, bounded.
    for (let i = 0; i < 40 && !list().includes("Fix login"); i++) {
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 50)); });
    }
    expect(fold()).toBeNull();
    expect(store.get().threadId).toBe("t-code");
    expect(store.get().mode).toBe("threads");
    expect(host.querySelector("[data-new-thread]")).toBeNull();
    expect(list()).toContain("Fix login");
  });
});
