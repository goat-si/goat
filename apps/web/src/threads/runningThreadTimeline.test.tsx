// @vitest-environment jsdom
// P0 "A running thread looks finished" (docs/backlog/P0.md): the thread card and sidebar say running while the
// timeline shows the turn as finished. The timeline and the composer read the card's run state when the card is at
// least as new as the loaded log (GOAT 1 WorkingTimelineRow, TimelineWorkGroupRows.tsx:344 @ 916b5ccc1b2).
// Owner report 2026-12-05: a finished turn left "Working..." and "Thinking" rows on an idle thread whose children kept
// sending reports. Pending background work parks the turn at idle in GOAT 1 (models.ts:252-266, threadExecution.ts:457-480
// @ 916b5ccc1b2): ChatView's isWorking reads only that phase (ChatView.tsx:1317, :1458-1464), so the timeline shows the
// last answer and the background-work banner, never a live row.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, LogLine, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { listCardsOf, ThreadMode } from "./ThreadMode.tsx";
import { BotChat } from "../app/BotChat.tsx";
import type { UiState } from "../ui-state/uiState.ts";
import { dispatchDailyShortcut } from "../ui-state/v1ShortcutsDispatch.ts";
import { clearComposerDraft, setComposerDraftText } from "../composer/composerDraftStore.ts";
const THREAD_CONTEXT_DRAG_MIME = "application/x-goat-thread-context";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(): () => void {
    return () => {};
  }
  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
  close(): void {}
}

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    title: "Long task",
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-11-30T10:00:00Z",
    epoch: "e1",
    appliedSeq: 3,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

const line = (seq: number, at: string, event: Record<string, unknown>): LogLine => ({ v: 1, seq, at, ...event }) as unknown as LogLine;

/** The first turn: asked, ran, finished (seq 1-3). */
const FINISHED_FIRST_TURN = [
  line(1, "2026-11-30T10:00:00Z", { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "steer", text: "Build it", clientRequestId: "c-1" }),
  line(2, "2026-11-30T10:00:01Z", { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
  line(3, "2026-11-30T10:01:00Z", { type: "run.finished", runId: "run-1", outcome: "completed" }),
];

const BASE_UI: UiState = {
  mode: "threads",
  threadId: "t-long",
  botId: "main",
  panelThreadId: null,
  panelOpen: false,
  pinned: [],
  railBots: [],
  readMarks: {},
  nativeAgent: null,
  sidebarOpen: false,
  threadsFoldOpen: false,
  snoozedShelfOpen: false,
  readPositions: {},
  firstSeenAnswers: {},
  hostReadState: false,
};

let host: HTMLDivElement;
let root: Root;
const saved = {
  matchMedia: window.matchMedia,
  raf: globalThis.requestAnimationFrame,
  caf: globalThis.cancelAnimationFrame,
  ro: globalThis.ResizeObserver,
};

beforeEach(() => {
  window.localStorage.clear();
  if (!Range.prototype.getBoundingClientRect) {
    Range.prototype.getBoundingClientRect = (() => new DOMRect(0, 0, 0, 0)) as unknown as Range["getBoundingClientRect"];
  }
  window.matchMedia = vi.fn().mockImplementation((q: string) => ({
    matches: false,
    media: q,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn();
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  window.matchMedia = saved.matchMedia;
  globalThis.requestAnimationFrame = saved.raf;
  globalThis.cancelAnimationFrame = saved.caf;
  globalThis.ResizeObserver = saved.ro;
  vi.restoreAllMocks();
});

function renderWithHost(client: HostClient, node: ReactNode): void {
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date("2026-11-30T10:05:00Z"), desktop: false, build: null }}>
        <ProvidersProvider port={null}>{node}</ProvidersProvider>
      </HostProvider>,
    );
  });
}

/** Opens a thread (ThreadMode's t-long by default) with these cards and log lines (the view caught up at the last line). */
function openThread(cards: ReadonlyArray<ThreadCard>, lines: ReadonlyArray<LogLine>, threadId = "t-long", screen?: ReactNode) {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  const cardsSubId = cardsSub?.type === "subscribe_cards" ? cardsSub.subId : "";
  for (const card of cards) transport.emit({ type: "card_changed", subId: cardsSubId, card });
  transport.emit({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e1", cardSeq: cards.length } });
  renderWithHost(
    client,
    screen ?? <ThreadMode ui={BASE_UI} setUi={vi.fn()} rail={null} lights={null} stamp={null} toggleSidebar={vi.fn()} />,
  );
  const threadSub = transport.sent.find((f) => f.type === "subscribe_thread" && f.threadId === threadId);
  const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";
  act(() => {
    for (const l of lines) transport.emit({ type: "thread_event", subId, threadId, line: l } as HostFrame);
    transport.emit({ type: "thread_caught_up", subId, threadId, cursor: { epoch: "e1", seq: lines.at(-1)?.seq ?? 0 } } as HostFrame);
  });
  return { transport, client };
}

it.each(["cursor", "gemini-cli"])("opens a historical %s thread without a provider entry", (provider) => {
  const base = makeCard("t-long");
  const card = { ...base, engine: { ...base.engine, providerInstanceId: provider,
    modelSelection: { instanceId: provider, model: "default" } } };
  openThread([card], FINISHED_FIRST_TURN, "t-long", <ThreadMode ui={{ ...BASE_UI, sidebarOpen: true, threadsFoldOpen: true }} setUi={vi.fn()} rail={null} lights={null} stamp={null} toggleSidebar={vi.fn()} />);
  expect(host.textContent).toContain("Long task");
  expect(listCardsOf({ "t-long": card }, BASE_UI, new Set())["t-long"]?.engine.providerInstanceId).toBe(provider);
  expect(host.querySelector('[data-chat-composer-surface="true"]')).not.toBeNull();
});

const workingRow = () => [...host.querySelectorAll("span")].find((s) => /^Working( for|\.\.\.)/.test(s.textContent ?? "")) ?? null;
/** The live "Thinking" row (brain icon + Thinking) or an in-progress reasoning row. */
const thinkingRow = () => [...host.querySelectorAll("span, div")].find((el) => el.children.length === 0 && el.textContent?.trim() === "Thinking") ?? null;
/** The composer's Stop for the running turn (ComposerPrimaryActionButton). */
const stopButton = () => host.querySelector<HTMLElement>('[data-composer-primary-action][aria-label="Stop"]');
/** The background-work banner's Stop (not the composer's). */
const bannerStop = () => [...host.querySelectorAll("button")].find((b) => b.textContent === "Stop") ?? null;

const runningChild = () =>
  makeCard("t-child", {
    title: "Review the patch",
    status: "running",
    activeRunId: "run-c",
    parent: { threadId: "t-long" },
    updatedAt: "2026-11-30T10:02:00Z",
  } as Partial<ThreadCard>);

const reasoning = (runId: string, id: string, at: string) => ({
  id, threadId: "t-long", runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal: 0, status: "running", title: null, startedAt: at, completedAt: null, updatedAt: at,
  type: "reasoning", text: "", streaming: true,
});
const answer = (seq: number, runId: string, id: string, at: string, text: string) =>
  line(seq, at, {
    type: "item.completed", runId, engineLocator: null,
    item: {
      id, threadId: "t-long", runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
      ordinal: 0, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at,
      type: "assistant_message", messageId: `m-${id}`, text, streaming: false,
    },
  });

/** Opens t-long and plays these frames in order (log lines as thread_event, live frames as they are), then catches up. */
function openThreadFrames(cards: ReadonlyArray<ThreadCard>, frames: ReadonlyArray<LogLine | Record<string, unknown>>, seq: number) {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  const cardsSubId = cardsSub?.type === "subscribe_cards" ? cardsSub.subId : "";
  for (const card of cards) transport.emit({ type: "card_changed", subId: cardsSubId, card });
  transport.emit({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e1", cardSeq: cards.length } });
  renderWithHost(client, <ThreadMode ui={BASE_UI} setUi={vi.fn()} rail={null} lights={null} stamp={null} toggleSidebar={vi.fn()} />);
  const threadSub = transport.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t-long");
  const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";
  act(() => {
    for (const f of frames) {
      const frame = "v" in f ? { type: "thread_event", line: f } : f;
      transport.emit({ ...frame, subId, threadId: "t-long" } as HostFrame);
    }
    transport.emit({ type: "thread_caught_up", subId, threadId: "t-long", cursor: { epoch: "e1", seq } } as HostFrame);
  });
  return { transport, client };
}

describe("a running thread never looks finished (P0)", () => {
  it.each(["", "/side Check this separately"])("stops the focused turn with Escape while the run feed is ahead of the card (draft %j)", async (draft) => {
    const card = makeCard("t-long", { appliedSeq: 3 });
    const run = line(4, "2026-11-30T10:04:00Z", { type: "run.started", runId: "run-escape", inputIds: [], generation: 2, engineRef: null });
    const { transport, client } = openThread([card], [...FINISHED_FIRST_TURN, run]);
    expect(stopButton()).not.toBeNull();
    const editor = host.querySelector<HTMLElement>("[data-goat2-composer-editor]")!;
    const onKeyDown = (event: KeyboardEvent) => dispatchDailyShortcut(event, {
      state: { ui: BASE_UI, cards: { "t-long": card }, rows: [], main: null, bot: null, projects: [] },
      client, setUi: vi.fn(), toggleSidebar: vi.fn(),
    });
    const escape = (isComposing = false) => editor.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true, isComposing }),
    );
    window.addEventListener("keydown", onKeyDown);
    try {
      await act(async () => {
        editor.focus();
        escape(true);
        const menu = document.createElement("div");
        menu.dataset.composerTriggerMenu = "true";
        host.append(menu);
        escape();
        menu.remove();
      });
      expect(transport.sent.filter((frame) => frame.type === "stop_thread")).toEqual([]);
      if (draft) {
        act(() => setComposerDraftText("t-long", draft));
        expect(editor.textContent).toBe(draft);
        expect(stopButton()).toBeNull();
      }
      await act(async () => { escape(); });
      expect(transport.sent.filter((frame) => frame.type === "stop_thread")).toEqual([
        expect.objectContaining({ type: "stop_thread", threadId: "t-long" }),
      ]);
    } finally {
      if (draft) act(() => clearComposerDraft("t-long"));
      window.removeEventListener("keydown", onKeyDown);
      client.close();
    }
  });

  it("shows the working row and Stop when the card says running and the log has no line of that run yet", async () => {
    const card = makeCard("t-long", {
      status: "running",
      activeRunId: "run-2",
      activeRunStartedAt: "2026-11-30T10:04:00Z",
      appliedSeq: 5,
    } as Partial<ThreadCard>);
    const { transport, client } = openThread([card], FINISHED_FIRST_TURN);

    expect(host.textContent).toContain("Build it");
    expect(workingRow()).not.toBeNull();
    expect(stopButton()).not.toBeNull();

    await act(async () => {
      stopButton()!.click();
      await Promise.resolve();
    });
    expect(transport.sent.filter((f) => f.type === "stop_thread")).toEqual([
      expect.objectContaining({ type: "stop_thread", threadId: "t-long" }),
    ]);
    client.close();
  });

  it("trusts the log when it is newer than the card: a finished run shows no working row and no Stop", () => {
    // The card still names run-1 at seq 2; the log already holds run-1's run.finished at seq 3.
    const card = makeCard("t-long", { status: "running", activeRunId: "run-1", appliedSeq: 2 } as Partial<ThreadCard>);
    const { client } = openThread([card], FINISHED_FIRST_TURN);

    expect(host.textContent).toContain("Build it");
    expect(workingRow()).toBeNull();
    expect(stopButton()).toBeNull();
    client.close();
  });

  it("an idle turn whose subagent still runs shows no working or Thinking row; Stop stays in the background-work banner", () => {
    const parent = makeCard("t-long", { status: "idle", appliedSeq: 3, children: { running: 1, total: 1 } });
    const { client } = openThread([parent, runningChild()], FINISHED_FIRST_TURN);

    expect(host.textContent).toContain("Build it");
    expect(workingRow()).toBeNull();
    expect(thinkingRow()).toBeNull();
    expect(bannerStop()).not.toBeNull();
    expect(stopButton()).toBeNull();
    client.close();
  });

  it("bot chat: the card running ahead of the log shows the live status footer and Stop, and Stop sends stop_thread", async () => {
    const card = makeCard("t-bot", {
      kind: "bot",
      botId: "main",
      title: "GOAT",
      status: "running",
      activeRunId: "run-2",
      activeRunStartedAt: "2026-11-30T10:04:00Z",
      appliedSeq: 5,
    } as Partial<ThreadCard>);
    const bot = {
      botId: "main",
      name: "GOAT",
      role: "chief",
      purpose: "",
      threadId: "t-bot",
      card,
      state: "working",
      needsYou: false,
      unread: false,
      children: { running: 0, total: 0 },
      face: { color: "black", eyeStyle: "dot", mouthStyle: "smile" },
      defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
      updatedAt: "2026-11-30T10:00:00Z",
    } as unknown as Parameters<typeof BotChat>[0]["bot"];
    const { transport, client } = openThread([card], FINISHED_FIRST_TURN, "t-bot", <BotChat bot={bot} onOpenTask={vi.fn()} />);

    expect(host.textContent).toContain("Build it");
    // Bot chat shows its running turn as the Grok-style live status footer (aa84793a675), not the timeline's "Working for" row.
    expect(host.querySelector('[data-bot-live-status="thinking"]')).not.toBeNull();
    expect(stopButton()).not.toBeNull();
    await act(async () => {
      stopButton()!.click();
      await Promise.resolve();
    });
    expect(transport.sent.filter((f) => f.type === "stop_thread")).toEqual([
      expect.objectContaining({ type: "stop_thread", threadId: "t-bot" }),
    ]);
    client.close();
  });
});

describe("a finished turn leaves no live row on an idle thread (owner report 2026-12-05)", () => {
  // Run 1 answers, a child's report wakes run 2 right after, run 2 answers; each run started a reasoning item that
  // never got its item.completed, and run 1's reasoning start reaches the client only after run 1 finished.
  const TWO_TURNS = [
    line(1, "2026-11-30T10:00:00Z", { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "steer", text: "Build it", clientRequestId: "c-1" }),
    line(2, "2026-11-30T10:00:01Z", { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
    answer(3, "run-1", "a-1", "2026-11-30T10:00:30Z", "First answer"),
    line(4, "2026-11-30T10:01:00Z", { type: "run.finished", runId: "run-1", outcome: "completed" }),
    { type: "item_started", item: reasoning("run-1", "r-1", "2026-11-30T10:00:02Z") },
    line(5, "2026-11-30T10:01:01Z", { type: "input.accepted", inputId: "in-2", from: { kind: "child", threadId: "t-child" }, mode: "followup", text: "<remote_reports>child finished step 1</remote_reports>" }),
    line(6, "2026-11-30T10:01:02Z", { type: "run.started", runId: "run-2", inputIds: ["in-2"], generation: 1, engineRef: null }),
    { type: "item_started", item: reasoning("run-2", "r-2", "2026-11-30T10:01:03Z") },
    { type: "text_append", itemId: "r-2", offset: 0, streamKind: "reasoning_text", text: "" },
    answer(7, "run-2", "a-2", "2026-11-30T10:01:20Z", "Second answer"),
    line(8, "2026-11-30T10:01:21Z", { type: "run.finished", runId: "run-2", outcome: "completed" }),
  ];

  it("after a woken second turn ends, the thread shows the last answer and no Working or Thinking row", () => {
    const parent = makeCard("t-long", { status: "idle", appliedSeq: 8 });
    const { client } = openThreadFrames([parent], TWO_TURNS, 8);

    expect(host.textContent).toContain("Second answer");
    expect(workingRow()).toBeNull();
    expect(thinkingRow()).toBeNull();
    expect(stopButton()).toBeNull();
    client.close();
  });

  it("the same, while the child that sent the report keeps running: only its banner remains", () => {
    const parent = makeCard("t-long", { status: "idle", appliedSeq: 8, children: { running: 1, total: 1 } });
    const { client } = openThreadFrames([parent, runningChild()], TWO_TURNS, 8);

    expect(host.textContent).toContain("Second answer");
    expect(workingRow()).toBeNull();
    expect(thinkingRow()).toBeNull();
    expect(bannerStop()).not.toBeNull();
    client.close();
  });

  it("a run that is still active keeps its live row", () => {
    const parent = makeCard("t-long", {
      status: "running",
      activeRunId: "run-2",
      activeRunStartedAt: "2026-11-30T10:01:02Z",
      appliedSeq: 6,
      children: { running: 1, total: 1 },
    } as Partial<ThreadCard>);
    const { client } = openThreadFrames([parent, runningChild()], TWO_TURNS.slice(0, 9), 6);

    expect(host.textContent).toContain("First answer");
    expect(workingRow()).not.toBeNull();
    expect(thinkingRow()).not.toBeNull();
    expect(stopButton()).not.toBeNull();
    client.close();
  });

  it("unifies Send and Stop into a single primary circular slot while running (empty -> Stop, draft -> Send, stopping -> Stop)", async () => {
    const runningCard = makeCard("t-long", {
      status: "running",
      activeRunId: "run-2",
      activeRunStartedAt: "2026-11-30T10:01:02Z",
      appliedSeq: 6,
    } as Partial<ThreadCard>);
    const refCard = makeCard("t-ref", { title: "Reference Thread", cardSeq: 2 });
    const { transport, client } = openThreadFrames([runningCard, refCard], TWO_TURNS.slice(0, 9), 6);

    const sendButton = () => host.querySelector<HTMLButtonElement>("[data-send]");
    const stoppingButton = () => host.querySelector<HTMLElement>('[data-composer-primary-action][aria-label="Stopping…"]');

    // 1. Running + empty draft -> Stop ONLY (never both Send and Stop)
    expect(stopButton()).not.toBeNull();
    expect(sendButton()).toBeNull();

    // 2. Running + draft content -> Send ONLY (never both Send and Stop)
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]');
    expect(surface).not.toBeNull();
    await act(async () => {
      const dt = {
        types: [THREAD_CONTEXT_DRAG_MIME],
        files: [],
        dropEffect: "",
        getData: (type: string) =>
          type === THREAD_CONTEXT_DRAG_MIME ? JSON.stringify({ threadId: "t-ref" }) : "",
      };
      const dropEvent = new Event("drop", { bubbles: true, cancelable: true });
      Object.defineProperty(dropEvent, "dataTransfer", { value: dt });
      surface!.dispatchEvent(dropEvent);
      await new Promise((resolve) => setTimeout(resolve, 25));
    });
    expect(sendButton()).not.toBeNull();
    expect(stopButton()).toBeNull();

    // 3. Running + draft content + stopping -> Stop ONLY
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    const cardsSubId = cardsSub?.type === "subscribe_cards" ? cardsSub.subId : "";
    await act(async () => {
      transport.emit({
        type: "card_changed",
        subId: cardsSubId,
        card: makeCard("t-long", {
          status: "running",
          activeRunId: "run-2",
          activeRunStartedAt: "2026-11-30T10:01:02Z",
          appliedSeq: 6,
          runStop: { runId: "run-2", requestedAt: "2026-11-30T10:01:10Z", background: false },
        } as Partial<ThreadCard>),
      });
      // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
      await new Promise((resolve) => setTimeout(resolve, 170));
    });
    expect(stoppingButton()).not.toBeNull();
    expect(sendButton()).toBeNull();

    // 4. Running + draft content + unresponsive stop -> clickable Retry Stop ONLY (never Send)
    await act(async () => {
      transport.emit({
        type: "card_changed",
        subId: cardsSubId,
        card: makeCard("t-long", {
          status: "running",
          activeRunId: "run-2",
          activeRunStartedAt: "2026-11-30T10:01:02Z",
          appliedSeq: 6,
          runStop: {
            runId: "run-2",
            requestedAt: "2026-11-30T10:01:10Z",
            unresponsiveAt: "2026-11-30T10:01:20Z",
            background: false,
          },
        } as Partial<ThreadCard>),
      });
      // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
      await new Promise((resolve) => setTimeout(resolve, 170));
    });
    const retryStop = stopButton();
    expect(retryStop).not.toBeNull();
    expect(retryStop?.getAttribute("aria-disabled")).not.toBe("true");
    expect(sendButton()).toBeNull();

    client.close();
  });

  it("never sends vcs_diff or renders a checkpoint load banner when ThreadColumn opens a running worker thread", async () => {
    const workerCard = makeCard("t-long", {
      kind: "worker",
      status: "running",
      activeRunId: "run-2",
      activeRunStartedAt: "2026-11-30T10:01:02Z",
      appliedSeq: 6,
    } as Partial<ThreadCard>);
    const { transport, client } = openThreadFrames([workerCard], FINISHED_FIRST_TURN, 3);
    await act(async () => {
      await Promise.resolve();
    });
    const vcsDiffFrames = transport.sent.filter((f) => f.type === "vcs_diff");
    expect(vcsDiffFrames).toHaveLength(0);
    expect(host.querySelector("[data-checkpoint-load-error]")).toBeNull();
    expect(host.textContent).not.toContain("Checkpoints didn't load");
    client.close();
  });
});
