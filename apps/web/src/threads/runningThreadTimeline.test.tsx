// @vitest-environment jsdom
// P0 "A running thread looks finished" (docs/backlog/P0.md): the thread card and sidebar say running while the
// timeline shows the turn as finished. The timeline and the composer read the card's run state when the card is at
// least as new as the loaded log, and pending background work keeps the working row (GOAT 1 WorkingTimelineRow,
// TimelineWorkGroupRows.tsx:344; listedThreadStatus waits on background work, threadListView.ts:238 @ 916b5ccc1b2).
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, LogLine, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { ThreadMode } from "./ThreadMode.tsx";
import { BotChat } from "../App.tsx";
import type { UiState } from "../ui-state/uiState.ts";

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

const workingRow = () => [...host.querySelectorAll("span")].find((s) => /^Working( for|\.\.\.)/.test(s.textContent ?? "")) ?? null;
/** The composer's Stop for the running turn (Paper ComposerStop). */
const stopButton = () => host.querySelector<HTMLElement>('div[role="button"][aria-label="Stop"]');

describe("a running thread never looks finished (P0)", () => {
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

  it("keeps the working row while a subagent the turn started still runs, with Stop in the background-work banner", () => {
    const parent = makeCard("t-long", { status: "idle", appliedSeq: 3, children: { running: 1, total: 1 } });
    const child = makeCard("t-child", {
      title: "Review the patch",
      status: "running",
      activeRunId: "run-c",
      parent: { threadId: "t-long" },
      updatedAt: "2026-11-30T10:02:00Z",
    } as Partial<ThreadCard>);
    const { client } = openThread([parent, child], FINISHED_FIRST_TURN);

    expect(workingRow()).not.toBeNull();
    const banner = [...host.querySelectorAll("button")].find((b) => b.textContent === "Stop");
    expect(banner).toBeDefined();
    expect(stopButton()).toBeNull();
    client.close();
  });

  it("bot chat: the card running ahead of the log shows the working row and Stop, and Stop sends stop_thread", async () => {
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
    expect(workingRow()).not.toBeNull();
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
