// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio covers previewCardIdentity.ts, previewSessionStackStore.ts and useComputerUseSessions.ts together, where pins were lost
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { item, line } from "../host/fakeHost.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { PreviewSessionStack } from "./PreviewSessionStack.tsx";
import { ComputerUseEmergencyStopCoordinator } from "./ComputerUseEmergencyStopCoordinator.tsx";
import { collectComputerUseSessions } from "./useComputerUseSessions.ts";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { openGoat2BrowserTab } from "../previewStateStore.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useAgentBrowserSessions } from "./agentBrowserSessions.ts";
import { noteBrowserOwner, noteExplicitBrowserTakeover, reloadPersonHoldsForTests, usePersonHeldBrowserTabs } from "../browser/personHold.ts";
import { toastManager } from "../components/ui/toast";
import { resetDeviceStateStoreForTests } from "../state/device.ts";

vi.mock("../assets/assetUrls.ts", () => ({ useAssetUrls: (_env: unknown, resources: unknown[]) => resources.map(() => "https://example.test/screen.png"), useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanups: Array<() => void> = [];
beforeAll(() => ComputerUseEmergencyStopCoordinator.preload());
afterEach(() => {
  for (const fn of cleanups.reverse()) fn();
  cleanups = [];
  resetDeviceStateStoreForTests();
  vi.restoreAllMocks();
});

const AT = "2026-12-03T00:00:00.000Z";
const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
const makeCard = (id: string, extra: Record<string, unknown> = {}) =>
  ({ ...thread_card__example, id, title: "Thread", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null, ...extra }) as never;
const screenRunItem = (threadId: string, runId: string, itemId: string, at: string, targets?: ReadonlyArray<Record<string, unknown>>, extra: Record<string, unknown> = {}) =>
  item(threadId, runId, itemId, at, { type: "dynamic_tool", toolName: "goat_screen_run", ...(targets ? { outputMeta: { screenRun: { targets } } } : {}), ...extra });
const completedLine = (seq: number, at: string, runId: string, itemVal: ReturnType<typeof item>) =>
  line(seq, at, { type: "item.completed", runId, engineLocator: null, item: itemVal });
const makeDeviceState = (devices: Array<Record<string, unknown>>, sessions: Array<Record<string, unknown>>, revision = 1) => ({
  hosts: [],
  hostStatus: "ready",
  hostStatuses: {},
  devices: devices.map((d) => ({ ...d })),
  sessions,
  onboardingCompleted: true,
  agentAccessEnabled: true,
  hubBasePath: "/api/device-hub",
  revision,
});

function stubDesktopTakeover(fn = vi.fn().mockResolvedValue(undefined)) {
  const prev = (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
  (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = { preview: { setExplicitHumanTakeover: fn } };
  cleanups.push(() => { (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prev; });
  return fn;
}

function stubDeviceFetch(handler: (url: string, init?: RequestInit) => Promise<Response>, wsUrl: string) {
  const prevFetch = globalThis.fetch;
  const prevHost = window.goat2Host;
  window.goat2Host = { wsUrl, token: "bearer" };
  globalThis.fetch = vi.fn((input: RequestInfo | URL, init?: RequestInit) => handler(String(input), init)) as typeof fetch;
  cleanups.push(() => {
    globalThis.fetch = prevFetch;
    window.goat2Host = prevHost as typeof window.goat2Host & {};
  });
}

async function mountHost(
  state: ReturnType<typeof emptyState>,
  ui: ReactNode,
  opts: {
    desktop?: boolean;
    emergencyStopped?: boolean;
    command?: ReturnType<typeof vi.fn>;
    stopComputerUse?: ReturnType<typeof vi.fn>;
    resumeComputerUse?: ReturnType<typeof vi.fn>;
    removeRightPanelRefs?: Array<Parameters<ReturnType<typeof useRightPanelStore.getState>["removeThread"]>[0]>;
    closeRuntimeTabs?: string[];
    reloadHolds?: boolean;
  } = {},
) {
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: opts.emergencyStopped ?? false } };
  const listeners = new Set<() => void>();
  type OnCursor = (ev: { threadId: string; snapshot: { identity: { targetId: string; runId: string }; phase: string; label?: string } }) => void;
  const cursorListeners = new Set<OnCursor>();
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    watchThread: () => () => {},
    subscribeAgentCursor: (fn: OnCursor) => { cursorListeners.add(fn); return () => cursorListeners.delete(fn); },
    subscribeAgentCursorReset: () => () => {},
    command: opts.command ?? vi.fn().mockResolvedValue({ ok: true }),
    stopComputerUse: opts.stopComputerUse ?? vi.fn().mockResolvedValue({ ok: true }),
    resumeComputerUse: opts.resumeComputerUse ?? vi.fn().mockResolvedValue({ ok: true }),
  };
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => {
      for (const ref of opts.removeRightPanelRefs ?? []) useRightPanelStore.getState().removeThread(ref);
      root.unmount();
    });
    container.remove();
    for (const rt of opts.closeRuntimeTabs ?? []) useAgentBrowserSessions.getState().close(rt);
    if (opts.reloadHolds) reloadPersonHoldsForTests();
  });
  await act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: opts.desktop ?? false, build: null } as HostContextValue}>{ui}</HostProvider>,
  ));
  const publish = async (next: Partial<typeof snapshot>) => {
    snapshot = { ...snapshot, ...next };
    await act(async () => { for (const listener of listeners) listener(); });
  };
  const emitCursor: OnCursor = (ev) => { for (const listener of cursorListeners) listener(ev); };
  return { container, client, publish, emitCursor };
}

it("shows an agent-opened browser card without opening the panel, and removes it on close", async () => {
  const state = emptyState();
  state.cards.t = makeCard("t", { title: "Task" });
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const { container } = await mountHost(state, <PreviewSessionStack threadId="t" onOpenThread={() => {}} />, { removeRightPanelRefs: [ref] });
  await act(async () => useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t", tabId: "one", runtimeTabId: "runtime-one", url: "https://fixture.test/" }));
  expect(container.querySelector('article[aria-label="fixture.test: Working"]')).not.toBeNull();
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(false);
  await act(async () => useAgentBrowserSessions.getState().close("runtime-one"));
  expect(container.querySelector("article")).toBeNull();
});

it("renders host sessions, stops each surface without killing the thread, and takes over or resumes", async () => {
  reloadPersonHoldsForTests();
  const now = new Date().toISOString();
  const state = emptyState();
  const image = { attachmentId: "pic", mimeType: "image/png", width: 320, height: 240, byteLen: 4 };
  const tabRuntimeId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "tab-thread", null, "tab-one"]);
  for (const [id, target] of [["app-thread", { kind: "app", label: "Notes" }], ["tab-thread", { kind: "tab", label: "example.test", tabId: "tab-one" }]] as const) {
    const runId = `run-${id}`;
    state.cards[id] = makeCard(id, { title: id, activeRunId: runId });
    const call = screenRunItem(id, runId, `call-${id}`, now, [target]);
    const cell = item(id, runId, `cell-${id}`, now, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
    state.threads[id] = { ...emptyThread(id, "s-" + id), caughtUp: true, lines: [completedLine(1, now, runId, call), completedLine(2, now, runId, cell)], running: { current: screenRunItem(id, runId, "current", now, [target]) } };
  }
  const setExplicitHumanTakeover = stubDesktopTakeover();
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("tab-thread"));
  openGoat2BrowserTab(ref, "tab-one", "https://example.test/page");
  const opened = vi.fn();
  const { container, client, publish } = await mountHost(state, <PreviewSessionStack onOpenThread={opened} />, { removeRightPanelRefs: [ref], reloadHolds: true });

  const sections = [...container.querySelectorAll("article")];
  expect(sections).toHaveLength(2);
  const app = sections.find((section) => section.textContent?.includes("Notes"))!;
  const tab = sections.find((section) => section.textContent?.includes("example.test"))!;
  expect(app.querySelector("img")?.getAttribute("src")).toBe("https://example.test/screen.png");

  await act(async () => app.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(client.stopComputerUse).toHaveBeenCalledWith("Stopped by user");
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));

  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(setExplicitHumanTakeover).toHaveBeenCalledWith(tabRuntimeId, true);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[tabRuntimeId]).toBe("tab-thread");
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(false);

  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click());
  expect(setExplicitHumanTakeover).toHaveBeenLastCalledWith(tabRuntimeId, false, true);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[tabRuntimeId]).toBeUndefined();

  client.stopComputerUse.mockClear();
  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(true);
  await act(async () => useRightPanelStore.getState().close(ref));
  await act(async () => app.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());
  expect(client.stopComputerUse).toHaveBeenCalledWith("Taken over by you");
  expect(opened).not.toHaveBeenCalled();

  await publish({ computerUseState: { emergencyStopped: true } });
  expect(container.textContent).toContain("Paused, you’re in control");
  const heldTab = JSON.stringify([GOAT2_ENVIRONMENT_ID, "app-thread", null, "tab-two"]);
  await act(async () => noteExplicitBrowserTakeover("app-thread", heldTab, true));
  await act(async () => app.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click());
  expect(client.resumeComputerUse).toHaveBeenCalledOnce();
  // A browser tab the person holds in the same thread stays with the person.
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[heldTab]).toBe("app-thread");
  expect(setExplicitHumanTakeover.mock.calls.filter(([tabId]) => tabId === heldTab)).toEqual([]);
});

it("offers Resume for a held popup after its call ended and after its card expired, until the popup closes", async () => {
  reloadPersonHoldsForTests();
  const popup = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-one"]) + ":popup:1";
  const at = new Date().toISOString();
  const state = emptyState();
  state.cards.t = makeCard("t");
  // The host names the popup without the environment and the thread.
  const call = screenRunItem("t", "run", "call", at, [{ kind: "tab", label: "login.test", tabId: "tab-one:popup:1" }]);
  const view = { ...emptyThread("t", null), caughtUp: true };
  state.threads.t = { ...view, running: { call } };
  const setExplicitHumanTakeover = stubDesktopTakeover();
  const { container, publish } = await mountHost(state, <PreviewSessionStack threadId="t" onOpenThread={() => {}} />, { reloadHolds: true });
  const button = (name: string) => container.querySelector<HTMLButtonElement>('article [aria-label="' + name + '"]');
  await act(async () => button("Stop")!.click());
  expect(setExplicitHumanTakeover).toHaveBeenLastCalledWith(popup, true);

  // The pinned copy of an ended card is enough to hand the popup back. Without it a plain card takes its place.
  await act(async () => button("Pin")!.click());
  await publish({ state: { ...state, threads: { t: view } } });
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).toContain("login.test");
  expect(button("Resume")).not.toBeNull();
  await act(async () => button("Unpin")!.click());
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).not.toContain("login.test");
  await act(async () => button("Resume")!.click());
  expect(setExplicitHumanTakeover).toHaveBeenLastCalledWith(popup, false, true);
  expect(container.querySelector("article")).toBeNull();

  await act(async () => noteExplicitBrowserTakeover("t", popup, true));
  expect(button("Resume")).not.toBeNull();
  await act(async () => noteBrowserOwner({ type: "browser_tab_owner", threadId: "t", tabId: popup, owner: "person", sequence: 9, closed: true } as never));
  expect(container.querySelector("article")).toBeNull();
});

it("expires completed targets after 60 seconds, isolates runs, and preserves their latest image while another cell runs", () => {
  const state = emptyState();
  state.cards.t = makeCard("t", { activeRunId: "current" });
  const image = { attachmentId: "recent", mimeType: "image/png", width: 10, height: 10, byteLen: 10 };
  const call = screenRunItem("t", "current", "call", AT, [{ kind: "app", label: "Notes" }]);
  const cell = item("t", "current", "cell", AT, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
  state.threads.t = { ...emptyThread("t", null), lines: [completedLine(1, AT, "current", call), completedLine(2, AT, "current", cell)], running: { active: { ...call, id: "active" } } };
  const current = collectComputerUseSessions(state, [], Date.parse(AT) + 59_000);
  expect(current).toHaveLength(1);
  expect(current[0]?.imageRef?.attachmentId).toBe("recent");
  state.threads.t.running = {};
  expect(collectComputerUseSessions(state, [], Date.parse(AT) + 60_001)).toEqual([]);
  state.cards.t = makeCard("t", { activeRunId: "new-run" });
  expect(collectComputerUseSessions(state, [], Date.parse(AT) + 1)).toEqual([]);
});

it("does not guess a desktop target from an unidentified running cell", () => {
  const state = emptyState();
  state.cards.t = makeCard("t");
  state.threads.t = { ...emptyThread("t", null), lines: [], running: { call: screenRunItem("t", "run", "call", AT, undefined, { title: "Calculator 2+3" }) } };
  expect(collectComputerUseSessions(state, [], Date.parse(AT) + 1_000).map((c) => c.kind)).toEqual(["unresolved"]);
  state.threads.t.running = {};
  expect(collectComputerUseSessions(state, [], Date.parse(AT) + 2_000)).toEqual([]);
});

it("does not classify a running call from a cursor label or target id", () => {
  const state = emptyState();
  state.cards.t = makeCard("t");
  state.threads.t = { ...emptyThread("t", null), lines: [], running: { call: screenRunItem("t", "run", "call", AT, undefined, { title: "Calculator 2+3" }) } };
  expect(collectComputerUseSessions(state, [{ threadId: "t", targetId: "native-app", label: "Calculator · acting", phase: "acting", runId: "run" }], Date.parse(AT) + 1_000).map((c) => c.kind)).toEqual(["unresolved"]);
  expect(collectComputerUseSessions(state, [{ threadId: "t", targetId: "tab:tab-one", label: "example.com · acting", phase: "acting", runId: "run" }], Date.parse(AT) + 1_000).map((c) => c.kind)).toEqual(["unresolved"]);
});

it("gives a repeated target a new identity for a new run", () => {
  const state = emptyState();
  state.cards.t = makeCard("t", { activeRunId: "run-one" });
  state.threads.t = { ...emptyThread("t", null), running: { call: screenRunItem("t", "run-one", "call", new Date().toISOString()) } };
  const cursor = { threadId: "t", targetId: "native-app", label: "Calendar · acting", phase: "acting", runId: "run-one" };
  const first = collectComputerUseSessions(state, [cursor], Date.now())[0];
  state.cards.t = makeCard("t", { activeRunId: "run-two" });
  const second = collectComputerUseSessions(state, [{ ...cursor, runId: "run-two" }], Date.now())[0];
  expect(first).toBeDefined();
  expect(second).toBeDefined();
  expect(second!.id).not.toBe(first!.id);
});

it("keeps an unlabeled hung call stoppable until target metadata resolves, without desktop controls", async () => {
  const state = emptyState();
  state.cards.t = makeCard("t");
  const call = screenRunItem("t", "run", "call", AT, undefined, { title: "goat_screen_run" });
  state.threads.t = { ...emptyThread("t", "s1"), caughtUp: true, running: { call }, lines: [] };
  expect(collectComputerUseSessions(state, [{ threadId: "t", targetId: "tab:abc", phase: "acting", runId: "run" }], Date.parse(AT) + 3_600_000).map((c) => c.kind)).toEqual(["unresolved"]);

  const { container, client, publish } = await mountHost(state, <PreviewSessionStack onOpenThread={() => {}} />);
  expect(container.textContent).toContain("Screen activity");
  expect(container.textContent).not.toContain("Use Stop in the thread composer to end the turn.");
  expect(container.querySelector('[aria-label="Take over"]')).toBeNull();
  expect(container.querySelector('[aria-label="Resume"]')).toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(client.command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t" });
  expect(client.stopComputerUse).not.toHaveBeenCalled();

  state.threads.t.running = { call: { ...call, outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.test" }] } } } as never };
  await publish({ state: { ...state } });
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).toContain("example.test");
  expect(container.textContent).not.toContain("Screen activity");
  expect(container.querySelector('[aria-label="Take over"]')).not.toBeNull();

  state.threads.t.running = {};
  await publish({ state: { ...state } });
  expect(container.querySelectorAll("article")).toHaveLength(0);
});

it("suppresses duplicate unresolved fallback cards once a thread already has a resolved card, and deduplicates 4-tuple runtimeTabId browser cards", async () => {
  const at = new Date().toISOString();
  const state = emptyState();
  state.cards.t = makeCard("t");
  const browser = screenRunItem("t", "run", "browser-call", at, [{ kind: "tab", label: "example.test" }]);
  const running = screenRunItem("t", "run", "next-call", at);
  state.threads.t = { ...emptyThread("t", null), lines: [completedLine(1, at, "run", browser)], running: { "next-call": running } };
  const runtimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-uuid-1"]);
  const tNow = Date.parse(at) + 1_000;
  const collected = collectComputerUseSessions(state, [{ threadId: "t", targetId: runtimeTabId, label: "GOAT · example.test · acting", phase: "acting", runId: "run" }], tNow);
  expect(collected.map((c) => c.kind)).toEqual(["browser"]);
  expect(collected[0]?.tabId).toBe("tab-uuid-1");

  state.threads.t.lines = [];
  state.threads.t.running["second-call"] = { ...running, id: "second-call" };
  expect(collectComputerUseSessions(state, [], tNow).map((c) => c.kind)).toEqual(["unresolved"]);

  state.threads.t = { ...emptyThread("t", null), lines: [completedLine(1, at, "run", browser)], running: { "next-call": running } };
  const { container, client, emitCursor } = await mountHost(
    state,
    <>
      <ComputerUseEmergencyStopCoordinator />
      <PreviewSessionStack threadId="t" onOpenThread={() => {}} />
    </>,
    { closeRuntimeTabs: [runtimeTabId] },
  );
  await act(async () => {
    emitCursor({ threadId: "t", snapshot: { identity: { targetId: runtimeTabId, runId: "run" }, phase: "acting", label: "GOAT · example.test · acting" } });
    useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t", tabId: "tab-uuid-1", runtimeTabId, url: "https://example.test/page" });
  });
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).toContain("example.test");
  expect(container.textContent).not.toContain("Screen activity");

  await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
  expect(client.stopComputerUse).not.toHaveBeenCalled();
});

it("triggers host-wide desktop emergency stop on the panic chords (never bare Escape) via ComputerUseEmergencyStopCoordinator across threads and expanded cards, ignores completed 60s desktop cards once control ends, and stops browser via its Stop button", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  for (const [id, target] of [["app-thread", { kind: "app", label: "Notes" }], ["tab-thread", { kind: "tab", label: "example.test" }]] as const) {
    const runId = `run-${id}`;
    state.cards[id] = makeCard(id, { title: id, activeRunId: runId });
    const call = screenRunItem(id, runId, `call-${id}`, now, [target]);
    state.threads[id] = { ...emptyThread(id, null), lines: [completedLine(1, now, runId, call)], running: { current: { ...call, id: "current" } } };
  }
  state.threads["tab-thread"] = { ...state.threads["tab-thread"]!, subId: "s1", caughtUp: true };

  const { container, client, publish } = await mountHost(
    state,
    <>
      <ComputerUseEmergencyStopCoordinator />
      <PreviewSessionStack threadId="tab-thread" onOpenThread={() => {}} />
    </>,
  );
  const browserArticle = container.querySelector<HTMLElement>("article")!;
  expect(browserArticle.textContent).toContain("example.test");
  const expandBtn = browserArticle.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
  expandBtn.focus();
  const sendKey = (init: KeyboardEventInit) => act(async () => { expandBtn.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init })); });
  const bareEscape = () => sendKey({ key: "Escape" });
  const shiftEscapeChord = () => sendKey({ key: "Escape", code: "Escape", metaKey: true, shiftKey: true });
  const periodChord = () => sendKey({ key: ".", code: "Period", ctrlKey: true });

  // 1. Cross-thread non-expanded focused browser card: bare Escape stops nothing; panic chord stops desktop CUA.
  await bareEscape();
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers)).toHaveLength(0);
  await shiftEscapeChord();
  expect(client.stopComputerUse).toHaveBeenCalledTimes(1);
  expect(client.stopComputerUse).toHaveBeenCalledWith("Stopped computer use");
  expect(client.command).not.toHaveBeenCalled();
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers)).toHaveLength(0);

  // 2. Cross-thread expanded browser card: bare Escape only collapses; Cmd/Ctrl+. stops.
  client.stopComputerUse.mockClear();
  await act(async () => expandBtn.click());
  expect(browserArticle.getAttribute("data-expanded")).toBe("true");
  await bareEscape();
  expect(browserArticle.getAttribute("data-expanded")).toBe("false");
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  await periodChord();
  expect(client.stopComputerUse).toHaveBeenCalledTimes(1);
  expect(client.stopComputerUse).toHaveBeenCalledWith("Stopped computer use");
  expect(client.command).not.toHaveBeenCalled();

  // 3. Desktop call completed while browser still runs: chord stops browser-only session; Stop pauses browser only.
  reloadPersonHoldsForTests();
  client.stopComputerUse.mockClear();
  const nextThreads: typeof state.threads = { ...state.threads, "app-thread": { ...state.threads["app-thread"]!, subId: "s2", caughtUp: true, running: {} } };
  await publish({ state: { ...state, threads: nextThreads } });
  expandBtn.focus();
  await bareEscape();
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  await shiftEscapeChord();
  expect(client.stopComputerUse).toHaveBeenCalledTimes(1);
  client.stopComputerUse.mockClear();
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers)).toHaveLength(0);
  await act(async () => browserArticle.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers).length).toBeGreaterThan(0);
  expect(browserArticle.querySelector('[aria-label="Resume"]')).not.toBeNull();
  reloadPersonHoldsForTests();

  // 4. Once browser cell ends too, chord stops nothing.
  await publish({ state: { ...state, threads: { ...nextThreads, "tab-thread": { ...nextThreads["tab-thread"]!, running: {} } } } });
  expandBtn.focus();
  await shiftEscapeChord();
  await bareEscape();
  expect(client.stopComputerUse).not.toHaveBeenCalled();
});

it("hides the docked stack for an open empty right-panel launcher", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  state.cards.t = makeCard("t", { activeRunId: "r" });
  const call = screenRunItem("t", "r", "call", now, [{ kind: "app", label: "Calendar" }]);
  state.threads.t = { ...emptyThread("t", null), lines: [completedLine(1, now, "r", call)] };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const { container, publish } = await mountHost(state, <PreviewSessionStack threadId="t" onOpenThread={() => {}} />, { removeRightPanelRefs: [ref] });

  expect(container.querySelector("article")).not.toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());
  state.cards.t = makeCard("t", { activeRunId: null });
  await publish({ state: { ...state } });
  expect(container.textContent).toContain("Stopped");
  await act(async () => useRightPanelStore.getState().show(ref));
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).activeSurfaceId).toBeNull();
  expect(container.querySelector<HTMLElement>("[data-agent-screen-stack-position]")?.hidden).toBe(true);
  expect(container.querySelector("article")).not.toBeNull();
  await act(async () => useRightPanelStore.getState().close(ref));
  expect(container.querySelector<HTMLElement>("[data-agent-screen-stack-position]")?.hidden).toBe(false);
  expect(container.querySelector('[aria-label="Unpin"]')).not.toBeNull();
  expect(container.textContent).toContain("Stopped");
});

it("does not intercept Escape from an expanded browser card while hidden behind the right panel", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  state.cards.t = makeCard("t", { activeRunId: "r" });
  const call = screenRunItem("t", "r", "call", now, [{ kind: "tab", label: "example.test" }]);
  state.threads.t = { ...emptyThread("t", null), lines: [completedLine(1, now, "r", call)], running: { call } };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const { container } = await mountHost(state, <PreviewSessionStack threadId="t" onOpenThread={() => {}} />, { removeRightPanelRefs: [ref] });

  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!.click());
  expect(container.querySelector("article")?.getAttribute("data-expanded")).toBe("true");
  await act(async () => useRightPanelStore.getState().show(ref));
  const hiddenEscape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  await act(async () => { window.dispatchEvent(hiddenEscape); });
  expect(hiddenEscape.defaultPrevented).toBe(false);
  await act(async () => useRightPanelStore.getState().close(ref));
  expect(container.querySelector("article")?.getAttribute("data-expanded")).toBe("true");
  const visibleEscape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  await act(async () => { window.dispatchEvent(visibleEscape); });
  expect(visibleEscape.defaultPrevented).toBe(true);
  expect(container.querySelector("article")?.getAttribute("data-expanded")).toBe("false");
});

it("ignores remote agent browser sessions whose bare threadId collides with an active local thread", async () => {
  const state = emptyState();
  state.cards["t-shared"] = makeCard("t-shared", { title: "Local Task", activeRunId: "run-local" });
  const { container, client } = await mountHost(state, <PreviewSessionStack threadId="t-shared" onOpenThread={() => {}} />, { closeRuntimeTabs: ["runtime-remote-colliding"] });
  await act(async () => useAgentBrowserSessions.getState().open({ environmentId: "peer-remote", threadId: "t-shared", tabId: "remote-tab", runtimeTabId: "runtime-remote-colliding", url: "https://remote.test/" }));
  expect(container.querySelector("article")).toBeNull();
  expect(client.command).not.toHaveBeenCalled();
});

it("keeps multiple agent tabs on the same host separate instead of matching by hostname alone", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  state.cards.t = makeCard("t", { title: "Task" });
  const call = screenRunItem("t", "run", "call", now, [{ kind: "tab", label: "example.test" }]);
  state.threads.t = { ...emptyThread("t", null), lines: [completedLine(1, now, "run", call)], running: { call } };
  const { container } = await mountHost(state, <PreviewSessionStack threadId="t" onOpenThread={() => {}} />, { closeRuntimeTabs: ["runtime-tab-a", "runtime-tab-b"] });
  await act(async () => {
    useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t", tabId: "tab-a", runtimeTabId: "runtime-tab-a", url: "https://example.test/a" });
    useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t", tabId: "tab-b", runtimeTabId: "runtime-tab-b", url: "https://example.test/b" });
  });
  expect([...container.querySelectorAll('article[aria-label^="example.test"]')].map((article) => article.getAttribute("aria-label"))).toEqual(["example.test, Tab 1: Working", "example.test, /a: Working", "example.test, /b: Working"]);
});

it("BR-PAUSE-02: browser Take over sets sticky takeover, flips to Resume, and Resume clears takeover + resolves handoff + surfaces errors", async () => {
  reloadPersonHoldsForTests();
  const state = emptyState();
  const now = new Date().toISOString();
  state.cards.t = makeCard("t", { title: "Task" });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [line(1, now, { type: "request.opened", requestId: "ho-1", kind: "handoff", summary: "Need login", runId: "run", item: null } as never)],
  };
  const setExplicitHumanTakeover = stubDesktopTakeover(
    vi.fn().mockRejectedValueOnce(new Error("IPC channel unavailable")).mockResolvedValueOnce(undefined),
  );
  const toastSpy = vi.spyOn(toastManager, "add");
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const expectedRuntimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-takeover"]);
  const { container, client } = await mountHost(state, <PreviewSessionStack threadId="t" onOpenThread={() => {}} />, {
    desktop: true,
    removeRightPanelRefs: [ref],
    closeRuntimeTabs: [expectedRuntimeTabId],
    reloadHolds: true,
  });
  await act(async () => useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t", tabId: "tab-takeover", runtimeTabId: expectedRuntimeTabId, url: "https://example.test/form" }));

  const takeOverBtn = container.querySelector<HTMLButtonElement>('[aria-label="Take over"]');
  expect(takeOverBtn).not.toBeNull();
  await act(async () => { takeOverBtn?.click(); await flush(); });
  expect(setExplicitHumanTakeover).toHaveBeenCalledWith(expectedRuntimeTabId, true);
  expect(usePersonHeldBrowserTabs.getState().local[expectedRuntimeTabId]?.typing).toBe(true);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[expectedRuntimeTabId]).toBe("t");
  expect(toastSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "error", description: "IPC channel unavailable" }));

  const resumeBtn = container.querySelector<HTMLButtonElement>('[aria-label="Resume"]');
  expect(resumeBtn).not.toBeNull();
  await act(async () => { resumeBtn?.click(); await flush(); });
  expect(setExplicitHumanTakeover).toHaveBeenLastCalledWith(expectedRuntimeTabId, false, true);
  expect(usePersonHeldBrowserTabs.getState().local[expectedRuntimeTabId]).toBeUndefined();
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[expectedRuntimeTabId]).toBeUndefined();
  expect(client.command).toHaveBeenCalledWith({ type: "resolve_request", threadId: "t", requestId: "ho-1", outcome: "accept" });
});

it("resumes a paused physical device card via devicePhysicalResume without calling desktop resumeComputerUse, and keeps working phones active during desktop stop", async () => {
  const resumeRequests: string[] = [];
  let failResume = false;
  const deviceStatePayload = makeDeviceState(
    [
      { hostId: "local", id: "00008130-PAUSED", platform: "ios", name: "Paused iPhone", version: "iOS 27.0", booted: true, physical: true, paused: true },
      { hostId: "local", id: "00008130-WORKING", platform: "ios", name: "Working iPhone", version: "iOS 27.0", booted: true, physical: true, paused: false },
    ],
    [
      { threadId: "t-phone", hostId: "local", deviceId: "00008130-PAUSED", platform: "ios", openedAt: "2026-12-06T00:00:00Z" },
      { threadId: "t-phone", hostId: "local", deviceId: "00008130-WORKING", platform: "ios", openedAt: "2026-12-06T00:00:01Z" },
    ],
  );
  stubDeviceFetch(async (url, init) => {
    if (url.endsWith("/api/device/state")) return Response.json(deviceStatePayload);
    if (url.includes("/api/device/physical-ios/") && url.endsWith("/resume") && init?.method === "POST") {
      resumeRequests.push(url);
      if (failResume) return new Response(JSON.stringify({ message: "Device bridge disconnected" }), { status: 500, headers: { "content-type": "application/json" } });
      return Response.json({ ok: true });
    }
    return Response.json({ ok: true });
  }, "ws://127.0.0.1:49201/ws");

  const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "toast-id");
  const state = emptyState();
  state.cards["t-phone"] = makeCard("t-phone", { title: "Mobile checkout", activeRunId: "run-phone" });
  const { container, client } = await mountHost(state, <PreviewSessionStack threadId="t-phone" onOpenThread={() => {}} />, { emergencyStopped: true });

  const pausedCard = await vi.waitFor(() => {
    const found = container.querySelector<HTMLElement>('article[aria-label="Paused iPhone: Paused"]');
    expect(found).not.toBeNull();
    return found!;
  });
  const workingCard = container.querySelector<HTMLElement>('article[aria-label="Working iPhone: Working"]');
  expect(workingCard).not.toBeNull();
  expect(workingCard?.querySelector('[aria-label="Open"]')).not.toBeNull();
  expect(workingCard?.querySelector('[aria-label="Resume"]')).toBeNull();

  const resumeBtn = pausedCard.querySelector<HTMLButtonElement>('[aria-label="Resume"]');
  expect(resumeBtn).not.toBeNull();
  await act(async () => { resumeBtn?.click(); await flush(); });
  await vi.waitFor(() => {
    expect(resumeRequests).toHaveLength(1);
    expect(resumeRequests[0]).toContain("/api/device/physical-ios/00008130-PAUSED/resume");
  });
  expect(client.resumeComputerUse).not.toHaveBeenCalled();

  failResume = true;
  await act(async () => { resumeBtn?.click(); await flush(); });
  await vi.waitFor(() => {
    expect(toastSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "error", description: expect.stringContaining("Device bridge disconnected") }));
  });
  expect(client.resumeComputerUse).not.toHaveBeenCalled();
});

it("surfaces nested res.error.message when handoff_take_over fails on a browser card", async () => {
  reloadPersonHoldsForTests();
  const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "toast-err");
  const state = emptyState();
  const now = new Date().toISOString();
  state.cards["t-err"] = makeCard("t-err", { title: "Handoff error test", activeRunId: "run-err" });
  state.threads["t-err"] = {
    ...emptyThread("t-err", null),
    lines: [line(1, now, { type: "request.opened", requestId: "ho-err-1", kind: "handoff", summary: "Sign in to continue", runId: "run-err", item: null } as never)],
  };
  const command = vi.fn().mockResolvedValue({
    type: "command_result",
    reqId: "r-1",
    ok: false,
    error: { code: "failed_precondition", reason: "handoff_closed", message: "Handoff was already closed on host" },
  });
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-err"));
  const { container } = await mountHost(state, <PreviewSessionStack threadId="t-err" onOpenThread={() => {}} />, {
    command,
    removeRightPanelRefs: [ref],
    closeRuntimeTabs: ["runtime-ho-err"],
    reloadHolds: true,
  });
  await act(async () => useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t-err", tabId: "tab-ho-err", runtimeTabId: "runtime-ho-err", url: "https://login.example.test/" }));
  await act(async () => { container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')?.click(); await flush(); });
  expect(toastSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "error", description: "Handoff was already closed on host" }));
});

it("stops and resumes physical iOS, physical Android, iOS Simulator, and Android Emulator cards via device host routes without ever calling stop_thread", async () => {
  let revision = 1;
  const devices: Array<Record<string, unknown>> = [
    { hostId: "local", id: "00008130-IOS", platform: "ios", name: "Physical iPhone", version: "iOS 27.0", booted: true, physical: true, paused: false },
    { hostId: "local", id: "SIM-IOS-1", platform: "ios", name: "iPhone 18 Sim", version: "iOS 27.0", booted: true, physical: false },
    { hostId: "local", id: "R5CT1-AND", platform: "android", name: "Pixel 10", version: "Android 16", booted: true, physical: true },
    { hostId: "local", id: "emulator-5554", platform: "android", name: "Pixel Sim", version: "Android 16", booted: true, physical: false },
  ];
  const sessions = devices.map((d, idx) => ({ threadId: "t-devices", hostId: d.hostId, deviceId: d.id, platform: d.platform, openedAt: `2026-12-07T00:00:0${idx}Z` }));
  const calls: Array<{ url: string; body: unknown }> = [];
  stubDeviceFetch(async (url, init) => {
    const body = typeof init?.body === "string" && init.body ? JSON.parse(init.body) : null;
    if (url.endsWith("/api/device/state")) return Response.json(makeDeviceState(devices, sessions, revision));
    if (init?.method === "POST") {
      calls.push({ url, body });
      if (url.includes("/api/device/physical-ios/00008130-IOS/pause")) { devices[0]!.paused = true; revision += 1; return Response.json({ ok: true }); }
      if (url.includes("/api/device/physical-ios/00008130-IOS/resume")) { devices[0]!.paused = false; revision += 1; return Response.json({ ok: true }); }
      if (url.endsWith("/api/device/pause")) { const t = devices.find((d) => d.id === body?.deviceId); if (t) t.paused = true; revision += 1; return Response.json(makeDeviceState(devices, sessions, revision)); }
      if (url.endsWith("/api/device/resume")) { const t = devices.find((d) => d.id === body?.deviceId); if (t) t.paused = false; revision += 1; return Response.json(makeDeviceState(devices, sessions, revision)); }
      if (url.endsWith("/api/device/android/resume")) { const t = devices.find((d) => d.id === body?.serial); if (t) t.paused = false; revision += 1; return Response.json({ ok: true, serial: body?.serial }); }
    }
    return Response.json({ ok: true });
  }, "ws://127.0.0.1:49202/ws");

  const state = emptyState();
  state.cards["t-devices"] = makeCard("t-devices", { title: "Multi-device QA", activeRunId: "run-dev" });
  const { container, client } = await mountHost(state, <PreviewSessionStack threadId="t-devices" onOpenThread={() => {}} />);

  await vi.waitFor(() => { expect(container.querySelectorAll('article[data-card-kind="device"]')).toHaveLength(4); });

  const clickStop = async (label: string) => {
    const article = container.querySelector<HTMLElement>(`article[aria-label="${label}: Working"]`);
    expect(article).not.toBeNull();
    await act(async () => { article!.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click(); await flush(); });
  };
  await clickStop("Physical iPhone");
  await clickStop("iPhone 18 Sim");
  await clickStop("Pixel 10");

  // Focused bare Escape on Android emulator pauses nothing.
  const emuArticle = container.querySelector<HTMLElement>('article[aria-label="Pixel Sim: Working"]')!;
  const emuExpand = emuArticle.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
  emuExpand.focus();
  const pausesBeforeEscape = calls.length;
  await act(async () => { emuExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); await flush(); });
  expect(calls).toHaveLength(pausesBeforeEscape);
  expect(container.querySelector('article[aria-label="Pixel Sim: Working"]')).not.toBeNull();
  await clickStop("Pixel Sim");

  await vi.waitFor(() => { expect(container.querySelectorAll('article[aria-label$=": Paused"]')).toHaveLength(4); });
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(calls.map((c) => c.url)).toEqual(expect.arrayContaining([expect.stringContaining("/api/device/physical-ios/00008130-IOS/pause"), expect.stringContaining("/api/device/pause")]));
  expect(calls.filter((c) => c.url.endsWith("/api/device/pause")).map((c) => (c.body as { deviceId: string }).deviceId)).toEqual(["SIM-IOS-1", "R5CT1-AND", "emulator-5554"]);

  calls.length = 0;
  for (const label of ["Physical iPhone", "iPhone 18 Sim", "Pixel 10", "Pixel Sim"]) {
    const paused = container.querySelector<HTMLElement>(`article[aria-label="${label}: Paused"]`)!;
    await act(async () => { paused.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click(); await flush(); });
  }
  await vi.waitFor(() => { expect(container.querySelectorAll('article[aria-label$=": Working"]')).toHaveLength(4); });
  expect(calls.some((c) => c.url.includes("/api/device/physical-ios/00008130-IOS/resume"))).toBe(true);
  expect(calls.some((c) => c.url.endsWith("/api/device/android/resume") && (c.body as { serial: string }).serial === "R5CT1-AND")).toBe(true);
  expect(calls.filter((c) => c.url.endsWith("/api/device/resume")).map((c) => (c.body as { deviceId: string }).deviceId)).toEqual(["SIM-IOS-1", "emulator-5554"]);
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
});

it("keeps a pinned tab card on its tab while a cell works on several tabs, and names the page of each tab on a shared site", async () => {
  const now = new Date().toISOString();
  const runtimeId = (tabId: string) => JSON.stringify([GOAT2_ENVIRONMENT_ID, "t-pin", null, tabId]);
  const openTab = (tabId: string, url: string, title: string) => {
    useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t-pin", tabId, runtimeTabId: runtimeId(tabId), url, title });
  };
  const state = emptyState();
  state.cards["t-pin"] = makeCard("t-pin");
  state.threads["t-pin"] = { ...emptyThread("t-pin", "s-pin"), caughtUp: true };
  const { container, publish } = await mountHost(state, <PreviewSessionStack threadId="t-pin" onOpenThread={() => {}} />, { closeRuntimeTabs: ["a", "b", "c"].map(runtimeId) });
  const names = () => [...container.querySelectorAll("article")].map((article) => article.getAttribute("aria-label"));
  await act(async () => openTab("a", "https://www.selenium.dev/selenium/web/web-form.html", "Web form"));
  expect(names()).toEqual(["selenium.dev: Working"]);
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!.click());

  await act(async () => { openTab("b", "https://www.selenium.dev/selenium/web/inputs.html", ""); openTab("c", "https://example.com/", "Example Domain"); });
  const cell = screenRunItem("t-pin", "run", "cell", now, ["a", "b", "c"].map((tabId) => ({ kind: "tab", label: tabId === "c" ? "example.com" : "selenium.dev", tabId: runtimeId(tabId) })));
  await publish({ state: { ...state, threads: { "t-pin": { ...state.threads["t-pin"]!, lines: [completedLine(1, now, "run", cell)] } } } });
  expect(names()).toEqual(["selenium.dev, Web form: Working", "selenium.dev, /selenium/web/inputs.html: Working", "example.com: Working"]);
  const pinned = container.querySelector('article[data-expanded="true"]');
  expect(pinned?.getAttribute("aria-label")).toBe("selenium.dev, Web form: Working");
  expect(pinned?.querySelector('[aria-label="Unpin"]')).not.toBeNull();
});

it("keeps a tab card pinned or closed while a cursor names its tab and then rests", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  state.cards["t-rest"] = makeCard("t-rest");
  const call = screenRunItem("t-rest", "run", "call", now, [{ kind: "tab", label: "example.test" }]);
  state.threads["t-rest"] = { ...emptyThread("t-rest", "s-rest"), caughtUp: true, lines: [completedLine(1, now, "run", call)] };
  const { container, emitCursor } = await mountHost(state, <PreviewSessionStack threadId="t-rest" onOpenThread={() => {}} />);
  const cursor = (phase: string) => act(async () => emitCursor({ threadId: "t-rest", snapshot: { identity: { targetId: "tab:one", runId: "run" }, phase } }));
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());
  for (const phase of ["acting", "resting"]) {
    await cursor(phase);
    expect(container.querySelectorAll("article")).toHaveLength(1);
    expect(container.querySelector('[aria-label="Unpin"]')).not.toBeNull();
  }
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Close"]')!.click());
  await cursor("acting");
  expect(container.querySelector("article")).toBeNull();
});
