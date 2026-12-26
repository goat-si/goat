// @vitest-environment jsdom
// The "Bots · N running" fold at the top of Threads (D5, S2c-web): hidden until the cards are settled and while no bot
// runs coding work, one collapsed line otherwise; its header only folds and unfolds, its rows open the coding thread.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadWorkspaceRoutes } from "../app/workspaceRoutes.tsx";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { UiStore } from "../ui-state/uiState.ts";
import { BotCodingFold } from "./BotCodingFold.tsx";
import { BOT_CODING_HOLD_MS } from "./botCodingFold.ts";
import { SHOW_BOT_CONVERSATIONS_KEY } from "../settings/bot/botThreadsVisibility.ts";
import { useBotCodingFoldKeys } from "./useBotCodingFoldKeys.ts";
import { readFileSync } from "node:fs";
import path from "node:path";

// Rules only: the file's comments name what it avoids ("no border, no gradient").
const foldCss = readFileSync(path.resolve(import.meta.dirname, "botCodingFold.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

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
    this.emit({ type: "bot_changed", subId, bot: { botId: "main", name: "GOAT", role: "main", sessionThreadId: "t-main", face: { shape: "goat", color: "zinc" } } as never });
    this.emit({ type: "bot_changed", subId, bot: { botId: "scout", name: "Scout", role: "member", sessionThreadId: "t-scout", face: { shape: "blob", color: "teal" } } as never });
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

// The bots and threads screens are route chunks (app/workspaceRoutes.tsx); main.tsx loads them before the first render.
beforeAll(() => preloadWorkspaceRoutes());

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

// The fold with its membership hook, as ThreadMode wires them (a short hold keeps these tests quick).
const TEST_HOLD_MS = 300;
function Fold(props: { activeThreadId: string | null; onOpenThread: (key: string) => void; holdMs: number }) {
  const foldKeys = useBotCodingFoldKeys(props.holdMs);
  return createElement(BotCodingFold, { activeThreadId: props.activeThreadId, foldKeys, onOpenThread: props.onOpenThread });
}

function mountFold(onOpenThread: (key: string) => void, activeThreadId: string | null = null, holdMs = TEST_HOLD_MS) {
  const transport = new StubTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => {
    root!.render(createElement(HostProvider, {
      value: { client, desktop: false, build: null, now: () => new Date("2026-12-01T02:00:00Z") },
      children: createElement(Fold, { activeThreadId, onOpenThread, holdMs }),
    }));
  });
  return transport;
}

// The client publishes cards to React on CARD_PUBLISH_MS (150ms): emit, then let the publish timer and frames pass.
async function emitted(emit: () => void) {
  await act(async () => {
    emit();
    // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
    await new Promise<void>((resolve) => setTimeout(resolve, 170));
    for (let i = 0; i < 2; i++) await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  });
}

const fold = () => host!.querySelector<HTMLElement>("[data-bot-coding-fold]");
const header = () => fold()?.querySelector<HTMLButtonElement>("[data-bot-coding-fold-toggle]") ?? null;
const rows = () => [...(fold()?.querySelectorAll<HTMLButtonElement>("[data-bot-coding-fold-row]") ?? [])];
const rowText = (row: HTMLElement) =>
  (row.querySelector(".goat2-bot-coding-fold__title")?.textContent ?? "") + (row.querySelector(".goat2-bot-coding-fold__meta")?.textContent ?? "");
const wait = (ms: number) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });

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
    expect(fold()?.querySelectorAll("[data-bot-coding-fold-dot]")).toHaveLength(2);
    expect(header()?.getAttribute("aria-expanded")).toBe("false");
    expect(header()?.getAttribute("type")).toBe("button");
    expect(rows()).toHaveLength(0);

    act(() => header()!.click());
    expect(header()?.getAttribute("aria-expanded")).toBe("true");
    const listId = header()?.getAttribute("aria-controls");
    expect(listId ? document.getElementById(listId)?.tagName : null).toBe("UL");
    expect(rows().map(rowText)).toEqual(["Port parserScout", "Fix loginScout"]);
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

  it("drops a coding thread once its run has been over for the hold, and the whole line with the last one", async () => {
    const transport = mountFold(() => {});
    const a = coding("t-a", "Fix login");
    const b = coding("t-b", "Port parser");
    await emitted(() => transport.cards([botCard, a, b]));
    act(() => header()!.click());
    expect(rows()).toHaveLength(2);
    await emitted(() => transport.cards([finished(a)], false));
    // Still held right after the run ended.
    expect(header()?.textContent).toBe("Bots · 2 running");
    await wait(TEST_HOLD_MS + 100);
    expect(header()?.textContent).toBe("Bots · 1 running");
    expect(rows().map(rowText)).toEqual(["Port parserScout"]);
    await emitted(() => transport.cards([finished(b)], false));
    await wait(TEST_HOLD_MS + 100);
    expect(fold()).toBeNull();
  });

  it("stays put, open, through a run that clears for a moment between two turns", async () => {
    const transport = mountFold(() => {});
    const a = coding("t-a", "Fix login");
    await emitted(() => transport.cards([botCard, a]));
    act(() => header()!.click());
    const section = fold();
    expect(rows().map(rowText)).toEqual(["Fix loginScout"]);
    // Turn 1 ends, turn 2 starts a moment later.
    await emitted(() => transport.cards([finished(a)], false));
    expect(fold()).toBe(section);
    expect(header()?.getAttribute("aria-expanded")).toBe("true");
    expect(rows().map(rowText)).toEqual(["Fix loginScout"]);
    await emitted(() => transport.cards([coding("t-a", "Fix login", { activeRunId: "run-2", cardSeq: ++seq })], false));
    // Past the first hold: the thread runs again, so nothing was dropped and the line kept its node and open state.
    await wait(TEST_HOLD_MS + 100);
    expect(fold()).toBe(section);
    expect(header()?.getAttribute("aria-expanded")).toBe("true");
    expect(rows().map(rowText)).toEqual(["Fix loginScout"]);
  });

  it("stays drawn when the cards replay again after they first settled", async () => {
    const transport = mountFold(() => {});
    await emitted(() => transport.cards([botCard, coding("t-a", "Fix login")]));
    expect(fold()).not.toBeNull();
    // A reconnect resubscribes: the new subscription has not caught up yet.
    await emitted(() => transport.cards([coding("t-a", "Fix login", { cardSeq: ++seq })], false));
    expect(fold()).not.toBeNull();
  });

  it("shows the bot that dispatched each row: its face and real name, member or main", async () => {
    const transport = mountFold(() => {});
    const mainSession = card("t-main", { kind: "bot", botId: "main", title: "GOAT" });
    const mainWorker = card("t-worker", { botWorkKind: "general", parent: { threadId: "t-main", byItemId: "i1" } as ThreadCard["parent"] });
    await emitted(() => transport.cards([
      botCard, mainSession, mainWorker,
      coding("t-member", "Member work", { activeRunStartedAt: "2026-12-01T01:30:00Z" }),
      coding("t-main-code", "Main work", { launchedBy: launchedBy("t-worker"), activeRunStartedAt: "2026-12-01T01:20:00Z" }),
      // A launcher whose card this client does not hold, known by the bot's session thread.
      coding("t-unloaded", "Unloaded launcher", { launchedBy: launchedBy("t-scout"), activeRunStartedAt: "2026-12-01T01:10:00Z" }),
    ]));
    act(() => header()!.click());
    expect(rows().map(rowText)).toEqual(["Member workScout", "Main workGOAT", "Unloaded launcherScout"]);
    expect(rows().map((r) => r.getAttribute("data-bot-id"))).toEqual(["scout", "main", "scout"]);
    const faces = rows().map((r) => r.querySelector("[data-bot-coding-fold-face]"));
    expect(faces.map((f) => f?.getAttribute("data-bot-coding-fold-face"))).toEqual(["member", "main", "member"]);
    for (const face of faces) expect(face?.querySelector("svg")).not.toBeNull();
  });

  it("is a borderless native row, not a card", () => {
    const block = (selector: string) => foldCss.match(new RegExp(selector.replace(/[.]/g, "\\.") + "\\s*\\{([^}]*)\\}"))?.[1] ?? "";
    expect(foldCss.length).toBeGreaterThan(0);
    const root = block(".goat2-bot-coding-fold");
    expect(root).not.toMatch(/border|background|box-shadow/);
    expect(block(".goat2-bot-coding-fold__list")).not.toMatch(/border/);
    expect(foldCss).not.toMatch(/border-left|gradient/);
  });
});

describe("Threads with the bot coding fold", () => {
  async function mountThreads(showBotConversations: boolean) {
    if (showBotConversations) window.localStorage.setItem(SHOW_BOT_CONVERSATIONS_KEY, "1");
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
    return { store, list };
  }
  // The list draws new cards at most every 100 ms (VISIBLE_CARDS_INTERVAL_MS, v1/seam/goat2/sidebar/ThreadSidebarList.tsx;
  // not imported: that pulls the v1 tree into this project's typecheck), and the fold holds an ended run for
  // BOT_CODING_HOLD_MS: each step waits for that, bounded.
  // discipline-allow: test-fixed-sleep bounded poll for a condition (fold hold, 100 ms list draw); no fake child, nothing read after a fixed wait
  const pause = () => act(async () => { await new Promise((resolve) => setTimeout(resolve, 50)); });
  const steps = (BOT_CODING_HOLD_MS + 2000) / 50;

  it("keeps the open coding thread on screen when its run ends and out of the list while bot conversations are hidden", async () => {
    const { store, list } = await mountThreads(false);
    // Before the fix the thread moved to the list once the hold ended: it stays the bot's work (Bot Home > Tasks).
    for (let i = 0; i < steps && fold() !== null; i++) {
      expect(list()).not.toContain("Fix login");
      await pause();
    }
    expect(fold()).toBeNull();
    // A few more list draws after the fold let it go: still not listed.
    for (let i = 0; i < 6; i++) await pause();
    expect(list()).not.toContain("Fix login");
    expect(list()).toContain("My own thread");
    expect(store.get().threadId).toBe("t-code");
    expect(store.get().mode).toBe("threads");
    expect(host!.querySelector("[data-new-thread]")).toBeNull();
  });

  it("lists the coding thread once its run ends when bot conversations are shown, never in the fold and the list at once", async () => {
    const { store, list } = await mountThreads(true);
    for (let i = 0; i < steps && !list().includes("Fix login"); i++) {
      expect(Boolean(fold()) !== list().includes("Fix login")).toBe(true);
      await pause();
    }
    expect(fold()).toBeNull();
    expect(list()).toContain("Fix login");
    expect(store.get().threadId).toBe("t-code");
    expect(store.get().mode).toBe("threads");
  });
});
