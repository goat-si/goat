// @vitest-environment jsdom
// What the app must not do while nothing asks for it (docs/design/devlog/2026-12-25-web-spin-guard.md):
// 1. walk the card map because a thread streams. The client wakes its plain listeners on every animation frame of any
//    running thread, and with thousands of cards one walk per reader and frame is the renderer's whole budget;
// 2. keep a timer or ask the host while the page is hidden.
// Runs in fast CI. The idle thread view in a real browser is ownerIdle.performance.browser.test.tsx.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import type { ThreadGroup } from "@goat2/contracts-rs";
import { loadChildThreadDetail } from "../agents/loadChildThreadDetail.ts";
import { loadNativeAgentDetail } from "../agents/loadNativeDetail.ts";
import type { AgentEntry } from "../agents/model.ts";
import { __resetCloudAccountStoreForTests, getCloudAccountHttpBridge } from "../auth/cloudAccountClient.ts";
import { useDeniedJoins } from "../auth/deniedJoinsStore.ts";
import { useWebSessionsStore, webSessionsStore } from "../auth/webSessionsStore.ts";
import { useAgentCursorModelLabel } from "../browser/agentCursorActionLabel.ts";
import { subscribeCloudSessions } from "../cloud-agents/cloudSessions.ts";
import { RemoteReportsCards } from "../components/chat/RemoteReportsCard.tsx";
import { MarkdownThreadLink } from "../components/chat/MarkdownThreadLink.tsx";
import { useThreadMachine } from "../components/chat/TurnArtifactCards.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useMemberCard } from "../features/board/index.ts";
import { useScopeMachine } from "../forge/vcsLiveWatch.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider, useCardsSelector, useOptionalCardsSelector } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { HostFrame, ThreadCard } from "../host/wire.ts";
import { useMinuteNow } from "../mux/minuteNow.ts";
import { phoneAccountAdmitsStore } from "../onboarding/phoneAccountAdmitsStore.ts";
import { phoneSignKeyBindsStore } from "../onboarding/phoneSignKeyBindsStore.ts";
import { OpenOrchestrationBoard } from "../orchestration/OrchestrationBoard.tsx";
import { useSideChatSummaries } from "../rightPanel/sideChatSummaries.ts";
import { useQuietThreadShell, useThreadShell } from "../state/entities.ts";
import { useTurnThreadCardPlace } from "../state/turnThreadCardPlace.ts";
import { TerminalLauncher } from "../terminals/TerminalLauncher.tsx";
import { LiveVoiceWorkspaceHost } from "../voice/LiveVoiceWorkspaceHost.tsx";
import { useLiveVoiceClock } from "../voice/LiveDock.tsx";
import { setLiveVoiceSnapshot, type LiveVoiceUiSnapshot } from "../voice/liveVoiceStore.ts";

// The dialog shell has its own browser tests; here it is plain elements (as in OrchestrationBoard.test.tsx).
vi.mock("../components/ui/dialog.tsx", async () => {
  const { createElement: h } = await import("react");
  const plain = (tag: string) => ({ children }: { children?: ReactNode }) => h(tag, null, children);
  return { Dialog: ({ children }: { children?: ReactNode }) => children, DialogPopup: plain("div"), DialogHeader: plain("div"), DialogTitle: plain("h2"), DialogDescription: plain("p"), DialogPanel: plain("div") };
});
// The call itself (microphone, transport) is not part of the walk over the cards.
vi.mock("../voice/LiveVoiceOrbHost.tsx", () => ({ default: () => null }));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const FRAMES = 10;
const MISSING = "thr_not_held_here";
const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

class StreamHost extends FakeHost {
  frame(frame: unknown) { this.emit(frame as HostFrame); }
}

/** Counts how often the keys of the card map are listed: every walk (for in, Object.values, spread) lists them. */
function countWalks(client: HostClient) {
  const counter = { walks: 0 };
  const real = client.getSnapshot;
  const proxies = new WeakMap<object, Record<string, ThreadCard>>();
  const snapshots = new WeakMap<object, ReturnType<typeof real>>();
  const counted = (cards: Record<string, ThreadCard>) => {
    let proxy = proxies.get(cards);
    if (!proxy) {
      proxy = new Proxy(cards, { ownKeys: (target) => { counter.walks += 1; return Reflect.ownKeys(target); } });
      proxies.set(cards, proxy);
    }
    return proxy;
  };
  client.getSnapshot = () => {
    const snapshot = real();
    let view = snapshots.get(snapshot);
    if (!view) {
      view = { ...snapshot, state: { ...snapshot.state, cards: counted(snapshot.state.cards) } };
      snapshots.set(snapshot, view);
    }
    return view;
  };
  return counter;
}

let cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function streamingClient() {
  const fake = new StreamHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => client.close());
  await vi.waitFor(() => expect(client.getSnapshot().state.cardsCaughtUp).toBe(true));
  const threadId = Object.values(client.getSnapshot().state.cards).find((card) => !card.machine)!.id;
  cleanups.push(client.watchThread(threadId));
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[threadId]?.caughtUp).toBe(true));
  let text = "";
  /** One streamed delta per animation frame. */
  const stream = async (frames = FRAMES) => {
    const subId = client.getSnapshot().state.threads[threadId]!.subId!;
    for (let i = 0; i < frames; i += 1) {
      fake.frame({ type: "text_append", subId, threadId, itemId: "idle-work-answer", offset: text.length, text: "word " });
      text += "word ";
      await act(nextFrame);
    }
  };
  const sendCard = async (card: ThreadCard) => {
    fake.frame({ type: "card_changed", subId: client.getSnapshot().state.cardsSubId, card });
    // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 170)); });
    await act(nextFrame);
  };
  return { fake, client, threadId, stream, sendCard };
}

async function mount(client: HostClient, node: ReactNode) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  cleanups.push(() => act(() => root.unmount()));
  await act(async () => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: node })));
  await act(nextFrame);
  return host;
}

/** A component that only calls one hook and shows what it answers. */
const probe = (read: () => unknown) => createElement(function Probe() { return createElement("output", null, JSON.stringify(read()) ?? "undefined"); });
const LINK = { environmentId: GOAT2_ENVIRONMENT_ID, label: "a thread", markdown: "" };
const missingRef = { environmentId: GOAT2_ENVIRONMENT_ID, threadId: ThreadId.make(MISSING) };
const group = { groupId: "tg-1", title: "Group", ownerMachine: "local", revision: 1, members: [{ threadId: MISSING, machineId: "local", role: "lead" }] } as unknown as ThreadGroup;

const READERS: ReadonlyArray<readonly [string, (client: HostClient) => ReactNode, number?]> = [
  ["a link to a thread this app does not hold", () => createElement(MarkdownThreadLink, { ...LINK, threadId: ThreadId.make(MISSING) })],
  ["a link to a conversation", () => createElement(MarkdownThreadLink, { ...LINK, threadId: ThreadId.make("conversation://0199a213-81c0-7800-8aa1-bbab2a035a53") })],
  ["a remote report", () => createElement(RemoteReportsCards, { outside: "", reports: [{ sequence: 1, threadId: MISSING, machine: "Studio", status: "completed", statusText: "completed", observedByGoat: false, body: "done" }] })],
  ["a turn's thread card on a named machine", () => probe(() => useTurnThreadCardPlace({ threadId: MISSING, host: "Studio", nodeId: null }, GOAT2_ENVIRONMENT_ID).key)],
  ["the shell of a thread without a card", () => probe(() => [useThreadShell(missingRef), useQuietThreadShell(missingRef)])],
  ["the machine of a thread without a card", (client) => probe(() => [useThreadMachine(client, MISSING), useScopeMachine(client, MISSING)])],
  ["a cursor waiting for its card", (client) => probe(() => useAgentCursorModelLabel(client, MISSING, "run"))],
  ["board members whose cards are held back", (client) => probe(() => [useMemberCard(client, MISSING)?.title, useMemberCard(client, "absent")?.title]), 1],
  ["the terminal launcher", () => createElement(TerminalLauncher, { variant: "empty", running: [], localName: "This Mac", onOpenTerminal: () => {}, onOpenLocation: () => {} } as never)],
  ["an open orchestration board", (client) => createElement(OpenOrchestrationBoard, {
    groupId: group.groupId, onOpenThread: () => {}, onError: () => {},
    client: Object.assign(Object.create(client) as HostClient, { watchThreadGroups: (cb: (feed: unknown) => void) => { cb({ supported: true, live: true, groups: [group], refusal: null }); return () => {}; } }) as never,
  })],
  ["a live call", () => {
    setLiveVoiceSnapshot({ state: "listening", sessionId: "s1", mode: "bot", activeThreadId: null, activeBotId: null } as unknown as LiveVoiceUiSnapshot);
    cleanups.push(() => setLiveVoiceSnapshot({ state: "closed", endedAtMs: null } as unknown as LiveVoiceUiSnapshot));
    return createElement(LiveVoiceWorkspaceHost, { activeThreadId: null, activeBotId: null, activeBotName: null, workspaceBlocked: false });
  }],
];

describe("while a thread streams", () => {
  it.each(READERS.map(([name, node, walks]) => ({ name, node, walks })))("$name walks no cards", async ({ node, walks }) => {
    const { client, stream, sendCard } = await streamingClient();
    const counter = countWalks(client);
    await mount(client, node(client));
    await stream(1);
    let woken = 0;
    cleanups.push(client.subscribe(() => { woken += 1; }));
    counter.walks = 0;
    await stream();
    expect(woken).toBeGreaterThanOrEqual(FRAMES);
    expect(counter.walks).toBe(0);
    // The counter sees this reader: a card that arrives is still looked at.
    const some = Object.values(client.getSnapshot().state.cards)[0]!;
    counter.walks = 0;
    await sendCard({ ...some, id: "thr_another", title: "Another", cardSeq: 1 });
    if (walks === undefined) expect(counter.walks).toBeGreaterThan(0);
    else expect(counter.walks).toBe(walks);
  });

  it("side chat summaries walk no cards, and follow their side chat", async () => {
    const { client, stream, sendCard } = await streamingClient();
    const [parent, some] = Object.values(client.getSnapshot().state.cards).filter((card) => !card.machine);
    const sideChat = { ...some!, id: "thr_side", title: "First question", sideChatOf: parent!.id, cardSeq: 1 };
    await sendCard(sideChat);
    const counter = countWalks(client);
    const host = await mount(client, probe(() => useSideChatSummaries(client, parent!.id, useCardsSelector((s) => s.state.cards, Object.is))));
    expect(host.textContent).toBe('{"thr_side":"First question"}');
    await stream(1);
    counter.walks = 0;
    await stream();
    expect(counter.walks).toBe(0);
    await sendCard({ ...sideChat, title: "Second question", cardSeq: 2 });
    expect(host.textContent).toBe('{"thr_side":"Second question"}');
  });

  it("a cards selector runs for a card and not for streamed text", async () => {
    const { client, stream, sendCard } = await streamingClient();
    const select = vi.fn((title: string | undefined) => title);
    const host = await mount(client, probe(() => [
      useCardsSelector((s) => select(s.state.cards[MISSING]?.title)),
      useOptionalCardsSelector(client, (s) => select(s.state.cards[MISSING]?.title), undefined),
      useAgentCursorModelLabel(client, MISSING, "run"),
    ]));
    select.mockClear();
    await stream();
    expect(select).not.toHaveBeenCalled();
    await sendCard(blankCard(MISSING, "user", "Now here", "2026-12-01T00:00:00Z", { botId: null, parent: null, model: "demo/active", cwd: "/" }));
    expect(host.textContent).toBe('["Now here","Now here","active"]');
  });

  it("an open agent publishes its own thread's changes only", async () => {
    const { client, fake, stream } = await streamingClient();
    const cards = Object.values(client.getSnapshot().state.cards).filter((card) => !card.machine);
    const child = cards.find((card) => client.getSnapshot().state.threads[card.id] === undefined)!.id;
    const onUpdate = vi.fn();
    const abort = new AbortController();
    cleanups.push(() => abort.abort());
    await loadChildThreadDetail(client, child, { runId: null } as AgentEntry, abort.signal, onUpdate);
    await act(nextFrame);
    onUpdate.mockClear();
    await stream();
    expect(onUpdate).not.toHaveBeenCalled();
    fake.frame({ type: "text_append", subId: client.getSnapshot().state.threads[child]!.subId, threadId: child, itemId: "child-answer", offset: 0, text: "mine" });
    await act(nextFrame);
    expect(onUpdate).toHaveBeenCalledTimes(1);
    expect(onUpdate.mock.calls[0]![0].thread.streaming).toEqual({ "child-answer": "mine" });
  });

  it("a burst of 500 card changes in one publish window wakes the card readers once", async () => {
    const { client, fake } = await streamingClient();
    const card = Object.values(client.getSnapshot().state.cards)[0]!;
    let woken = 0;
    cleanups.push(client.subscribeCards(() => { woken += 1; }));
    for (let i = 1; i <= 500; i += 1) fake.frame({ type: "card_changed", subId: client.getSnapshot().state.cardsSubId, card: { ...card, title: "t" + i, cardSeq: (card.cardSeq ?? 0) + i } });
    // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
    await new Promise((resolve) => setTimeout(resolve, 170));
    await nextFrame();
    expect(woken).toBe(1);
    expect(client.getSnapshot().state.cards[card.id]!.title).toBe("t500");
  });
});

describe("while the page is hidden", () => {
  let visibility: DocumentVisibilityState = "visible";
  const show = (next: DocumentVisibilityState) => { visibility = next; document.dispatchEvent(new Event("visibilitychange")); };
  const fetchMock = vi.fn(async () => new Response("{}", { status: 200 }));

  beforeEach(() => {
    visibility = "visible";
    vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
    vi.useFakeTimers();
    fetchMock.mockClear();
    vi.stubGlobal("fetch", fetchMock);
    window.history.replaceState(null, "", "/?host=" + encodeURIComponent("ws://127.0.0.1:1/ws"));
    cleanups.push(() => { window.history.replaceState(null, "", "/"); vi.restoreAllMocks(); });
  });

  const hook = (use: () => unknown) => () => {
    const root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root.render(probe(use)));
    return () => act(() => root.unmount());
  };
  const HTTP = { baseUrl: "http://127.0.0.1:1", token: "" };
  const POLLS: ReadonlyArray<readonly [string, () => () => void]> = [
    ["phone sign-in approvals", () => phoneAccountAdmitsStore.subscribe(() => {})],
    ["phone signing keys", () => { phoneSignKeyBindsStore.__resetForTests({ config: HTTP, fetchImpl: fetchMock }); return phoneSignKeyBindsStore.subscribe(() => {}); }],
    ["declined computers", () => {
      __resetCloudAccountStoreForTests({ config: HTTP, fetchImpl: fetchMock } as never);
      expect(getCloudAccountHttpBridge().config).not.toBeNull();
      return hook(useDeniedJoins)();
    }],
  ];

  it.each(POLLS)("%s asks nothing and asks once when it shows again", async (_name, start) => {
    cleanups.push(start());
    await act(() => vi.advanceTimersByTimeAsync(65_000));
    expect(fetchMock.mock.calls.length).toBeGreaterThan(1);
    show("hidden");
    fetchMock.mockClear();
    expect(vi.getTimerCount()).toBe(0);
    await act(() => vi.advanceTimersByTimeAsync(600_000));
    expect(fetchMock).not.toHaveBeenCalled();
    await act(async () => { show("visible"); await vi.advanceTimersByTimeAsync(0); });
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("a poll that starts on a hidden page waits for it to show", async () => {
    show("hidden");
    cleanups.push(phoneAccountAdmitsStore.subscribe(() => {}));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fetchMock).not.toHaveBeenCalled();
    show("visible");
    await vi.advanceTimersByTimeAsync(0);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  const CLOCKS: ReadonlyArray<readonly [string, () => () => void]> = [
    ["cloud sessions", () => subscribeCloudSessions({ command: async () => ({ type: "command_result", reqId: "sessions", ok: true, value: { cloudAgent: { kind: "sessions", sessions: [] } } }) }, () => {})],
    ["the minute clock", hook(useMinuteNow)],
    ["the live call clock", hook(useLiveVoiceClock)],
    ["the web session countdown", () => {
      webSessionsStore.__resetForTests({ snapshot: { phase: "ready", sessions: [{ sessionId: "s", expiresAt: 0 }] as never }, config: null });
      const stop = hook(() => useWebSessionsStore().sessions.length)();
      return () => { stop(); webSessionsStore.__resetForTests(); };
    }],
  ];
  it.each(CLOCKS)("%s holds no timer", (_name, start) => {
    cleanups.push(start());
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    show("hidden");
    expect(vi.getTimerCount()).toBe(0);
    act(() => show("visible"));
    expect(vi.getTimerCount()).toBeGreaterThan(0);
  });

  it("a running subagent's activity is not read", async () => {
    const command = vi.fn(async () => ({ ok: true, value: { turnItem: { id: "i", type: "subagent", status: "running", prompt: "Inspect", progress: "Reading", result: null, startedAt: "2026-12-01T10:00:00Z", completedAt: null } } }));
    const abort = new AbortController();
    const agent = { origin: "provider_native", itemId: "i", runId: "r", lifecycle: "running" } as AgentEntry;
    await loadNativeAgentDetail({ command: command as never }, "t", agent, abort.signal, () => {}, "unavailable");
    await vi.advanceTimersByTimeAsync(4_000);
    expect(command).toHaveBeenCalledTimes(3);
    show("hidden");
    expect(vi.getTimerCount()).toBe(0);
    show("visible");
    expect(command).toHaveBeenCalledTimes(4);
    abort.abort();
  });
});
