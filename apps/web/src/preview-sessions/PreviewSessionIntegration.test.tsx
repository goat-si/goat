// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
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
import { reloadPersonHoldsForTests, usePersonHeldBrowserTabs } from "../browser/personHold.ts";
import { toastManager } from "../components/ui/toast";
import { resetDeviceStateStoreForTests } from "../state/device.ts";

vi.mock("../assets/assetUrls.ts", () => ({ useAssetUrls: (_env: unknown, resources: unknown[]) => resources.map(() => "https://example.test/screen.png"), useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let unmount: (() => void) | undefined;
afterEach(() => { unmount?.(); unmount = undefined; resetDeviceStateStoreForTests(); vi.restoreAllMocks(); });

it("shows an agent-opened browser card without opening the panel, and removes it on close", async () => {
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Task", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const snapshot = { state, connection: "open" };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {} };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); useRightPanelStore.getState().removeThread(ref); };
  await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack threadId="t" onOpenThread={() => {}} /></HostProvider>));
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
  for (const [id, target] of [
    ["app-thread", { kind: "app", label: "Notes" }],
    ["tab-thread", { kind: "tab", label: "example.test", tabId: "tab-one" }],
  ] as const) {
    state.cards[id] = { ...thread_card__example, id, title: id, activeRunId: `run-${id}`, status: "running", archivedAt: null, fenced: null, machine: null } as never;
    const runId = `run-${id}`;
    const call = item(id, runId, `call-${id}`, now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [target] } } });
    const cell = item(id, runId, `cell-${id}`, now, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
    // Both threads are on screen (a split view): only a subscribed view follows its run.
    state.threads[id] = { ...emptyThread(id, "s-" + id), caughtUp: true, lines: [line(1, now, { type: "item.completed", runId, engineLocator: null, item: call }), line(2, now, { type: "item.completed", runId, engineLocator: null, item: cell })], running: { current: item(id, runId, "current", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [target] } } }) } };
  }
  const setExplicitHumanTakeover = vi.fn().mockResolvedValue(undefined);
  const prevDesktop = (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
  (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = {
    preview: { setExplicitHumanTakeover },
  };
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const listeners = new Set<() => void>();
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); }, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, command: vi.fn().mockResolvedValue({ ok: true }), stopComputerUse: vi.fn().mockResolvedValue({ ok: true }), resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }) };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("tab-thread"));
  openGoat2BrowserTab(ref, "tab-one", "https://example.test/page");
  const opened = vi.fn();
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    useRightPanelStore.getState().removeThread(ref);
    (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prevDesktop;
    reloadPersonHoldsForTests();
  };
  await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack onOpenThread={opened} /></HostProvider>));
  const sections = [...container.querySelectorAll("article")];
  expect(sections).toHaveLength(2);
  const app = sections.find((section) => section.textContent?.includes("Notes"))!;
  const tab = sections.find((section) => section.textContent?.includes("example.test"))!;
  expect(app.querySelector("img")?.getAttribute("src")).toBe("https://example.test/screen.png");
  // Desktop Stop stops Computer Use — never kills the chat turn.
  await act(async () => app.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(client.stopComputerUse).toHaveBeenCalledWith("Stopped by user");
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  // Browser Stop pauses browser agent control — never kills the chat turn and does not open right panel.
  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(setExplicitHumanTakeover).toHaveBeenCalledWith(tabRuntimeId, true);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[tabRuntimeId]).toBe("tab-thread");
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(false);
  // Resume browser card restores browser control cleanly.
  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click());
  expect(setExplicitHumanTakeover).toHaveBeenLastCalledWith(tabRuntimeId, false);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[tabRuntimeId]).toBeUndefined();
  // Browser Take over focuses/opens the thread's browser tab in the right panel without stopping desktop CUA.
  client.stopComputerUse.mockClear();
  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(true);
  await act(async () => useRightPanelStore.getState().close(ref));
  await act(async () => app.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());
  expect(client.stopComputerUse).toHaveBeenCalledWith("Taken over by you");
  expect(opened).not.toHaveBeenCalled();
  snapshot = { ...snapshot, computerUseState: { emergencyStopped: true } };
  await act(async () => { for (const listener of listeners) listener(); });
  expect(container.textContent).toContain("Paused, you’re in control");
  await act(async () => app.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click());
  expect(client.resumeComputerUse).toHaveBeenCalledOnce();
});


it("expires completed targets after 60 seconds, isolates runs, and preserves their latest image while another cell runs", () => {
  const state = emptyState();
  const at = "2026-12-03T00:00:00.000Z";
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "current", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const image = { attachmentId: "recent", mimeType: "image/png", width: 10, height: 10, byteLen: 10 };
  const call = item("t", "current", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes" }] } } });
  const cell = item("t", "current", "cell", at, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, at, { type: "item.completed", runId: "current", engineLocator: null, item: call }), line(2, at, { type: "item.completed", runId: "current", engineLocator: null, item: cell })], running: { active: { ...call, id: "active" } } };
  const current = collectComputerUseSessions(state, [], Date.parse(at) + 59_000);
  expect(current).toHaveLength(1);
  expect(current[0]?.imageRef?.attachmentId).toBe("recent");
  state.threads.t.running = {};
  expect(collectComputerUseSessions(state, [], Date.parse(at) + 60_001)).toEqual([]);
  state.cards.t = { ...(state.cards.t as unknown as NonNullable<typeof state.cards[string]>), activeRunId: "new-run" };
  expect(collectComputerUseSessions(state, [], Date.parse(at) + 1)).toEqual([]);
});
it("does not guess a desktop target from an unidentified running cell", () => {
  const state = emptyState();
  const at = "2026-12-03T00:00:00.000Z";
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const running = item("t", "run", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", title: "Calculator 2+3" });
  state.threads.t = { ...emptyThread("t", null), lines: [], running: { call: running } };
  const cards = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(cards.map((card) => card.kind)).toEqual(["unresolved"]);
  state.threads.t.running = {};
  expect(collectComputerUseSessions(state, [], Date.parse(at) + 2_000)).toEqual([]);
});

it("does not classify a running call from a cursor label or target id", () => {
  const state = emptyState();
  const at = "2026-12-03T00:00:00.000Z";
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const running = item("t", "run", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", title: "Calculator 2+3" });
  state.threads.t = { ...emptyThread("t", null), lines: [], running: { call: running } };
  const app = collectComputerUseSessions(state, [{ threadId: "t", targetId: "native-app", label: "Calculator · acting", phase: "acting", runId: "run" }], Date.parse(at) + 1_000);
  expect(app.map((card) => card.kind)).toEqual(["unresolved"]);
  const browser = collectComputerUseSessions(state, [{ threadId: "t", targetId: "tab:tab-one", label: "example.com · acting", phase: "acting", runId: "run" }], Date.parse(at) + 1_000);
  expect(browser.map((card) => card.kind)).toEqual(["unresolved"]);
});

it("gives a repeated target a new identity for a new run", () => {
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run-one", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  state.threads.t = { ...emptyThread("t", null), running: { call: item("t", "run-one", "call", new Date().toISOString(), { type: "dynamic_tool", toolName: "goat_screen_run" }) } };
  const cursor = { threadId: "t", targetId: "native-app", label: "Calendar · acting", phase: "acting", runId: "run-one" };
  const first = collectComputerUseSessions(state, [cursor], Date.now())[0];
  state.cards.t = { ...(state.cards.t as unknown as NonNullable<typeof state.cards[string]>), activeRunId: "run-two" };
  const second = collectComputerUseSessions(state, [{ ...cursor, runId: "run-two" }], Date.now())[0];
  expect(first).toBeDefined(); expect(second).toBeDefined(); expect(second!.id).not.toBe(first!.id);
});

it("keeps an unlabeled hung call stoppable until target metadata resolves, without desktop controls", async () => {
  const at = "2026-12-03T00:00:00.000Z";
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const call = item("t", "run", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", title: "goat_screen_run" });
  state.threads.t = { ...emptyThread("t", "s1"), caughtUp: true, running: { call }, lines: [] };
  const cursor = { threadId: "t", targetId: "tab:abc", phase: "acting", runId: "run" };
  expect(collectComputerUseSessions(state, [cursor], Date.parse(at) + 3_600_000).map(c => c.kind)).toEqual(["unresolved"]);
  const listeners = new Set<() => void>();
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); }, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, command: vi.fn().mockResolvedValue({ ok: true }), stopComputerUse: vi.fn(), resumeComputerUse: vi.fn() };
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); };
  await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack onOpenThread={() => {}} /></HostProvider>));
  expect(container.textContent).toContain("Screen activity");
  expect(container.textContent).not.toContain("Use Stop in the thread composer to end the turn.");
  expect(container.querySelector('[aria-label="Take over"]')).toBeNull();
  expect(container.querySelector('[aria-label="Resume"]')).toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(client.command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t" });
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  state.threads.t.running = { call: { ...call, outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.test" }] } } } as never };
  snapshot = { ...snapshot, state: { ...state } };
  await act(async () => { for (const listener of listeners) listener(); });
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).toContain("example.test");
  expect(container.textContent).not.toContain("Screen activity");
  expect(container.querySelector('[aria-label="Take over"]')).not.toBeNull();
  state.threads.t.running = {};
  snapshot = { ...snapshot, state: { ...state } };
  await act(async () => { for (const listener of listeners) listener(); });
  expect(container.querySelectorAll("article")).toHaveLength(0);
});


it("suppresses duplicate unresolved fallback cards once a thread already has a resolved card, and deduplicates 4-tuple runtimeTabId browser cards", async () => {
  const at = new Date().toISOString();
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const browser = item("t", "run", "browser-call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.test" }] } } });
  const running = item("t", "run", "next-call", at, { type: "dynamic_tool", toolName: "goat_screen_run" });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, at, { type: "item.completed", runId: "run", engineLocator: null, item: browser })], running: { "next-call": running } };
  const runtimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-uuid-1"]);
  const cursors = [{ threadId: "t", targetId: runtimeTabId, label: "GOAT · example.test · acting", phase: "acting", runId: "run" }];
  const collected = collectComputerUseSessions(state, cursors, Date.now());
  expect(collected.map((c) => c.kind)).toEqual(["browser"]);
  expect(collected[0]?.tabId).toBe("tab-uuid-1");

  // Two simultaneous unresolved calls on a thread with NO resolved card yet collapse to at most 1 placeholder.
  state.threads.t.lines = [];
  state.threads.t.running["second-call"] = { ...running, id: "second-call" };
  const noResolvedYet = collectComputerUseSessions(state, [], Date.now());
  expect(noResolvedYet.map((c) => c.kind)).toEqual(["unresolved"]);

  // Restore resolved browser card and mount stack + agentBrowserSessions + EmergencyStopCoordinator:
  // 4-tuple runtimeTabId cursor must merge into 1 browser card and NOT arm desktop Escape stop.
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, at, { type: "item.completed", runId: "run", engineLocator: null, item: browser })], running: { "next-call": running } };
  let onCursor: ((ev: { threadId: string; snapshot: { identity: { targetId: string; runId: string }; phase: string; label?: string } }) => void) | undefined;
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => ({ state, connection: "open", computerUseState: { emergencyStopped: false } }),
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: (fn: typeof onCursor) => { onCursor = fn; return () => { onCursor = undefined; }; },
    subscribeAgentCursorReset: () => () => {},
    command: vi.fn().mockResolvedValue({ ok: true }),
    stopComputerUse: vi.fn().mockResolvedValue({ ok: true }),
    resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }),
  };
  const snapshot = client.getSnapshot();
  client.getSnapshot = () => snapshot;
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    useAgentBrowserSessions.getState().close(runtimeTabId);
  };
  await act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
      <ComputerUseEmergencyStopCoordinator />
      <PreviewSessionStack threadId="t" onOpenThread={() => {}} />
    </HostProvider>,
  ));
  await act(async () => {
    onCursor?.({ threadId: "t", snapshot: { identity: { targetId: runtimeTabId, runId: "run" }, phase: "acting", label: "GOAT · example.test · acting" } });
    useAgentBrowserSessions.getState().open({
      environmentId: GOAT2_ENVIRONMENT_ID,
      threadId: "t",
      tabId: "tab-uuid-1",
      runtimeTabId,
      url: "https://example.test/page",
    });
  });
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).toContain("example.test");
  expect(container.textContent).not.toContain("Screen activity");

  // Pressing Escape must NOT trigger host-wide desktop stopComputerUse for a 4-tuple browser cursor.
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  });
  expect(client.stopComputerUse).not.toHaveBeenCalled();
});

it("triggers host-wide desktop emergency stop on the panic chords (never bare Escape) via ComputerUseEmergencyStopCoordinator across threads and expanded cards, ignores completed 60s desktop cards once control ends, and stops browser via its Stop button", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  for (const [id, target] of [["app-thread", { kind: "app", label: "Notes" }], ["tab-thread", { kind: "tab", label: "example.test" }]] as const) {
    state.cards[id] = { ...thread_card__example, id, title: id, activeRunId: `run-${id}`, status: "running", archivedAt: null, fenced: null, machine: null } as never;
    const runId = `run-${id}`;
    const call = item(id, runId, `call-${id}`, now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [target] } } });
    state.threads[id] = { ...emptyThread(id, null), lines: [line(1, now, { type: "item.completed", runId, engineLocator: null, item: call })], running: { current: { ...call, id: "current" } } };
  }
  // Only the thread on screen has a subscription. Nobody watches app-thread, so the host sends this client neither its cursor nor its calls.
  state.threads["tab-thread"] = { ...state.threads["tab-thread"]!, subId: "s1", caughtUp: true };
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const listeners = new Set<() => void>();
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); }, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, command: vi.fn().mockResolvedValue({ ok: true }), stopComputerUse: vi.fn().mockResolvedValue({ ok: true }), resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }) };
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); };

  // Selected thread is tab-thread (browser only visible); app-thread runs desktop automation in the background.
  await act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
      <ComputerUseEmergencyStopCoordinator />
      <PreviewSessionStack threadId="tab-thread" onOpenThread={() => {}} />
    </HostProvider>,
  ));
  const browserArticle = container.querySelector<HTMLElement>("article")!;
  expect(browserArticle.textContent).toContain("example.test");
  const expandBtn = browserArticle.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
  expandBtn.focus();
  const bareEscape = async () => act(async () => {
    expandBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  });
  const shiftEscapeChord = async () => act(async () => {
    expandBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }));
  });
  const periodChord = async () => act(async () => {
    expandBtn.dispatchEvent(new KeyboardEvent("keydown", { key: ".", code: "Period", ctrlKey: true, bubbles: true, cancelable: true }));
  });

  // 1. Cross-thread non-expanded focused browser card: bare Escape stops nothing (#4688); the panic chord
  // triggers host-wide stopComputerUse (not stop_thread) and leaves the browser card running.
  await bareEscape();
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers)).toHaveLength(0);
  await shiftEscapeChord();
  expect(client.stopComputerUse).toHaveBeenCalledTimes(1);
  expect(client.stopComputerUse).toHaveBeenCalledWith("Stopped computer use");
  expect(client.command).not.toHaveBeenCalled();
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers)).toHaveLength(0);

  // 2. Cross-thread expanded browser card while desktop is active: bare Escape only collapses; Cmd/Ctrl+. stops.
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

  // 3. The person opens app-thread beside it and its view catches up: the desktop call completed (60s preview, no cursor) while the
  // browser still runs. The chord stops the browser-only session, bare Escape stops nothing, and Stop pauses the browser (never stop_thread).
  reloadPersonHoldsForTests();
  client.stopComputerUse.mockClear();
  const nextThreads: typeof state.threads = { ...state.threads, "app-thread": { ...state.threads["app-thread"]!, subId: "s2", caughtUp: true, running: {} } };
  snapshot = { ...snapshot, state: { ...state, threads: nextThreads } };
  await act(async () => { for (const listener of listeners) listener(); });
  expandBtn.focus();
  // The browser thread still runs a screen cell: a browser-only session answers the panic chord too.
  await bareEscape(); expect(client.stopComputerUse).not.toHaveBeenCalled();
  await shiftEscapeChord(); expect(client.stopComputerUse).toHaveBeenCalledTimes(1); client.stopComputerUse.mockClear();
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers)).toHaveLength(0);
  await act(async () => browserArticle.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(client.stopComputerUse).not.toHaveBeenCalled(); expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  expect(Object.keys(usePersonHeldBrowserTabs.getState().explicitTakeovers).length).toBeGreaterThan(0);
  expect(browserArticle.querySelector('[aria-label="Resume"]')).not.toBeNull();
  reloadPersonHoldsForTests();

  // 4. Once the browser cell ends too, nothing is under agent control: the chord stops nothing.
  snapshot = { ...snapshot, state: { ...state, threads: { ...nextThreads, "tab-thread": { ...nextThreads["tab-thread"]!, running: {} } } } };
  await act(async () => { for (const listener of listeners) listener(); });
  expandBtn.focus(); await shiftEscapeChord(); await bareEscape();
  expect(client.stopComputerUse).not.toHaveBeenCalled();
});

it("hides the docked stack for an open empty right-panel launcher", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  const card = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null };
  state.cards.t = card as never;
  const call = item("t", "r", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Calendar" }] } } });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, now, { type: "item.completed", runId: "r", engineLocator: null, item: call })] };
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const listeners = new Set<() => void>();
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); }, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {} };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack threadId="t" onOpenThread={() => {}} /></HostProvider>));
    expect(container.querySelector("article")).not.toBeNull();
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());
    state.cards.t = { ...card, activeRunId: null } as never;
    snapshot = { ...snapshot, state: { ...state } };
    await act(async () => { for (const listener of listeners) listener(); });
    expect(container.textContent).toContain("Stopped");
    await act(async () => useRightPanelStore.getState().show(ref));
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).activeSurfaceId).toBeNull();
    expect(container.querySelector<HTMLElement>("[data-agent-screen-stack-position]")?.hidden).toBe(true);
    expect(container.querySelector("article")).not.toBeNull();
    await act(async () => useRightPanelStore.getState().close(ref));
    expect(container.querySelector<HTMLElement>("[data-agent-screen-stack-position]")?.hidden).toBe(false);
    expect(container.querySelector('[aria-label="Unpin"]')).not.toBeNull();
    expect(container.textContent).toContain("Stopped");
  } finally { await act(async () => { useRightPanelStore.getState().close(ref); root.unmount(); }); container.remove(); }
});

it("does not intercept Escape from an expanded browser card while hidden behind the right panel", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const call = item("t", "r", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.test" }] } } });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, now, { type: "item.completed", runId: "r", engineLocator: null, item: call })], running: { call } };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {} };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack threadId="t" onOpenThread={() => {}} /></HostProvider>));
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
  } finally { await act(async () => { useRightPanelStore.getState().close(ref); root.unmount(); }); container.remove(); }
});

it("ignores remote agent browser sessions whose bare threadId collides with an active local thread", async () => {
  const state = emptyState();
  state.cards["t-shared"] = { ...thread_card__example, id: "t-shared", title: "Local Task", activeRunId: "run-local", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, command: vi.fn().mockResolvedValue({ ok: true }) };
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    useAgentBrowserSessions.getState().close("runtime-remote-colliding");
  };
  await act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
      <PreviewSessionStack threadId="t-shared" onOpenThread={() => {}} />
    </HostProvider>,
  ));
  await act(async () => useAgentBrowserSessions.getState().open({
    environmentId: "peer-remote",
    threadId: "t-shared",
    tabId: "remote-tab",
    runtimeTabId: "runtime-remote-colliding",
    url: "https://remote.test/",
  }));
  expect(container.querySelector("article")).toBeNull();
  expect(client.command).not.toHaveBeenCalled();
});

it("keeps multiple agent tabs on the same host separate instead of matching by hostname alone", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Task", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const call = item("t", "run", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.test" }] } } });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, now, { type: "item.completed", runId: "run", engineLocator: null, item: call })], running: { call } };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {} };
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    useAgentBrowserSessions.getState().close("runtime-tab-a");
    useAgentBrowserSessions.getState().close("runtime-tab-b");
  };
  await act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
      <PreviewSessionStack threadId="t" onOpenThread={() => {}} />
    </HostProvider>,
  ));
  await act(async () => {
    useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t", tabId: "tab-a", runtimeTabId: "runtime-tab-a", url: "https://example.test/a" });
    useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t", tabId: "tab-b", runtimeTabId: "runtime-tab-b", url: "https://example.test/b" });
  });
  expect(container.querySelectorAll('article[aria-label="example.test: Working"]')).toHaveLength(3);
});

it("BR-PAUSE-02: browser Take over sets sticky takeover, flips to Resume, and Resume clears takeover + resolves handoff + surfaces errors", async () => {
  reloadPersonHoldsForTests();
  const state = emptyState();
  const now = new Date().toISOString();
  state.cards.t = { ...thread_card__example, id: "t", title: "Task", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [line(1, now, { type: "request.opened", requestId: "ho-1", kind: "handoff", summary: "Need login", runId: "run", item: null } as never)],
  };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const command = vi.fn().mockResolvedValue({ ok: true });
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    command,
  };
  const setExplicitHumanTakeover = vi
    .fn()
    .mockRejectedValueOnce(new Error("IPC channel unavailable"))
    .mockResolvedValueOnce(undefined);
  const prevDesktop = (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
  (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = {
    preview: { setExplicitHumanTakeover },
  };
  const toastSpy = vi.spyOn(toastManager, "add");
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const expectedRuntimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-takeover"]);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    useAgentBrowserSessions.getState().close(expectedRuntimeTabId);
    useRightPanelStore.getState().removeThread(ref);
    (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prevDesktop;
    reloadPersonHoldsForTests();
  };

  await act(async () =>
    root.render(
      <HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null } as HostContextValue}>
        <PreviewSessionStack threadId="t" onOpenThread={() => {}} />
      </HostProvider>,
    ),
  );
  await act(async () =>
    useAgentBrowserSessions.getState().open({
      environmentId: GOAT2_ENVIRONMENT_ID,
      threadId: "t",
      tabId: "tab-takeover",
      runtimeTabId: expectedRuntimeTabId,
      url: "https://example.test/form",
    }),
  );

  // 1. Take over sets sticky takeover, marks local+explicit hold, and surfaces IPC errors.
  const takeOverBtn = container.querySelector<HTMLButtonElement>('[aria-label="Take over"]');
  expect(takeOverBtn).not.toBeNull();
  await act(async () => {
    takeOverBtn?.click();
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(setExplicitHumanTakeover).toHaveBeenCalledWith(expectedRuntimeTabId, true);
  expect(usePersonHeldBrowserTabs.getState().local[expectedRuntimeTabId]?.typing).toBe(true);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[expectedRuntimeTabId]).toBe("t");
  expect(toastSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      type: "error",
      description: "IPC channel unavailable",
    }),
  );

  // 2. Card flips from Take over to Resume; clicking Resume clears explicit takeover + local hold + resolves handoff.
  const resumeBtn = container.querySelector<HTMLButtonElement>('[aria-label="Resume"]');
  expect(resumeBtn).not.toBeNull();
  await act(async () => {
    resumeBtn?.click();
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(setExplicitHumanTakeover).toHaveBeenLastCalledWith(expectedRuntimeTabId, false);
  expect(usePersonHeldBrowserTabs.getState().local[expectedRuntimeTabId]).toBeUndefined();
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[expectedRuntimeTabId]).toBeUndefined();
  expect(command).toHaveBeenCalledWith({
    type: "resolve_request",
    threadId: "t",
    requestId: "ho-1",
    outcome: "accept",
  });
});

it("resumes a paused physical device card via devicePhysicalResume without calling desktop resumeComputerUse, and keeps working phones active during desktop stop", async () => {
  const prevFetch = globalThis.fetch;
  const prevHost = window.goat2Host;
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "bearer" };
  const resumeRequests: string[] = [];
  let failResume = false;
  const deviceStatePayload = {
    hosts: [],
    hostStatus: "ready",
    hostStatuses: {},
    devices: [
      {
        hostId: "local",
        id: "00008130-PAUSED",
        platform: "ios",
        name: "Paused iPhone",
        version: "iOS 27.0",
        booted: true,
        physical: true,
        paused: true,
      },
      {
        hostId: "local",
        id: "00008130-WORKING",
        platform: "ios",
        name: "Working iPhone",
        version: "iOS 27.0",
        booted: true,
        physical: true,
        paused: false,
      },
    ],
    sessions: [
      {
        threadId: "t-phone",
        hostId: "local",
        deviceId: "00008130-PAUSED",
        platform: "ios",
        openedAt: "2026-12-06T00:00:00Z",
      },
      {
        threadId: "t-phone",
        hostId: "local",
        deviceId: "00008130-WORKING",
        platform: "ios",
        openedAt: "2026-12-06T00:00:01Z",
      },
    ],
    onboardingCompleted: true,
    agentAccessEnabled: true,
    hubBasePath: "/api/device-hub",
    revision: 1,
  };
  globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/api/device/state")) {
      return Response.json(deviceStatePayload);
    }
    if (url.includes("/api/device/physical-ios/") && url.endsWith("/resume") && init?.method === "POST") {
      resumeRequests.push(url);
      if (failResume) {
        return new Response(JSON.stringify({ message: "Device bridge disconnected" }), {
          status: 500,
          headers: { "content-type": "application/json" },
        });
      }
      return Response.json({ ok: true });
    }
    return Response.json({ ok: true });
  }) as typeof fetch;

  const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "toast-id");
  const resumeComputerUse = vi.fn().mockResolvedValue({ ok: true });
  const state = emptyState();
  state.cards["t-phone"] = {
    ...thread_card__example,
    id: "t-phone",
    title: "Mobile checkout",
    activeRunId: "run-phone",
    status: "running",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: true } };
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    command: vi.fn().mockResolvedValue({ ok: true }),
    stopComputerUse: vi.fn().mockResolvedValue({ ok: true }),
    resumeComputerUse,
  };
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    globalThis.fetch = prevFetch;
    window.goat2Host = prevHost as typeof window.goat2Host & {};
  };

  await act(async () =>
    root.render(
      <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
        <PreviewSessionStack threadId="t-phone" onOpenThread={() => {}} />
      </HostProvider>,
    ),
  );

  const pausedCard = await vi.waitFor(() => {
    const found = container.querySelector<HTMLElement>('article[aria-label="Paused iPhone: Paused"]');
    expect(found).not.toBeNull();
    return found!;
  });
  // Working phone is NOT conflated into paused even while desktop CUA emergencyStopped === true.
  const workingCard = container.querySelector<HTMLElement>('article[aria-label="Working iPhone: Working"]');
  expect(workingCard).not.toBeNull();
  expect(workingCard?.querySelector('[aria-label="Open"]')).not.toBeNull();
  expect(workingCard?.querySelector('[aria-label="Resume"]')).toBeNull();

  // Clicking Resume on the paused physical phone calls devicePhysicalResume, NOT desktop resumeComputerUse.
  const resumeBtn = pausedCard.querySelector<HTMLButtonElement>('[aria-label="Resume"]');
  expect(resumeBtn).not.toBeNull();
  await act(async () => {
    resumeBtn?.click();
    await Promise.resolve();
    await Promise.resolve();
  });
  await vi.waitFor(() => {
    expect(resumeRequests).toHaveLength(1);
    expect(resumeRequests[0]).toContain("/api/device/physical-ios/00008130-PAUSED/resume");
  });
  expect(resumeComputerUse).not.toHaveBeenCalled();

  // Surfacing physical device resume failure via toastManager (never silently swallowed).
  failResume = true;
  await act(async () => {
    resumeBtn?.click();
    await Promise.resolve();
    await Promise.resolve();
  });
  await vi.waitFor(() => {
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        description: expect.stringContaining("Device bridge disconnected"),
      }),
    );
  });
  expect(resumeComputerUse).not.toHaveBeenCalled();
});

it("surfaces nested res.error.message when handoff_take_over fails on a browser card", async () => {
  reloadPersonHoldsForTests();
  const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "toast-err");
  const state = emptyState();
  const now = new Date().toISOString();
  state.cards["t-err"] = {
    ...thread_card__example,
    id: "t-err",
    title: "Handoff error test",
    activeRunId: "run-err",
    status: "running",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  state.threads["t-err"] = {
    ...emptyThread("t-err", null),
    lines: [
      line(1, now, {
        type: "request.opened",
        requestId: "ho-err-1",
        kind: "handoff",
        summary: "Sign in to continue",
        runId: "run-err",
        item: null,
      } as never),
    ],
  };
  const command = vi.fn().mockResolvedValue({
    type: "command_result",
    reqId: "r-1",
    ok: false,
    error: { code: "failed_precondition", reason: "handoff_closed", message: "Handoff was already closed on host" },
  });
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    command,
    stopComputerUse: vi.fn(),
    resumeComputerUse: vi.fn(),
  };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-err"));
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    useRightPanelStore.getState().removeThread(ref);
    useAgentBrowserSessions.getState().close("runtime-ho-err");
    reloadPersonHoldsForTests();
  };

  await act(async () =>
    root.render(
      <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
        <PreviewSessionStack threadId="t-err" onOpenThread={() => {}} />
      </HostProvider>,
    ),
  );
  await act(async () =>
    useAgentBrowserSessions.getState().open({
      environmentId: GOAT2_ENVIRONMENT_ID,
      threadId: "t-err",
      tabId: "tab-ho-err",
      runtimeTabId: "runtime-ho-err",
      url: "https://login.example.test/",
    }),
  );

  await act(async () => {
    container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')?.click();
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(toastSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      type: "error",
      description: "Handoff was already closed on host",
    }),
  );
});

it("stops and resumes physical iOS, physical Android, iOS Simulator, and Android Emulator cards via device host routes without ever calling stop_thread", async () => {
  const prevFetch = globalThis.fetch;
  const prevHost = window.goat2Host;
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49202/ws", token: "bearer" };
  let revision = 1;
  const devices = [
    { hostId: "local", id: "00008130-IOS", platform: "ios", name: "Physical iPhone", version: "iOS 27.0", booted: true, physical: true, paused: false },
    { hostId: "local", id: "SIM-IOS-1", platform: "ios", name: "iPhone 18 Sim", version: "iOS 27.0", booted: true, physical: false },
    { hostId: "local", id: "R5CT1-AND", platform: "android", name: "Pixel 10", version: "Android 16", booted: true, physical: true },
    { hostId: "local", id: "emulator-5554", platform: "android", name: "Pixel Sim", version: "Android 16", booted: true, physical: false },
  ] as Array<Record<string, unknown>>;
  const sessions = devices.map((d, idx) => ({
    threadId: "t-devices",
    hostId: d.hostId,
    deviceId: d.id,
    platform: d.platform,
    openedAt: `2026-12-07T00:00:0${idx}Z`,
  }));
  const makeState = () => ({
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
  const calls: Array<{ url: string; body: unknown }> = [];
  globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const body = typeof init?.body === "string" && init.body ? JSON.parse(init.body) : null;
    if (url.endsWith("/api/device/state")) {
      return Response.json(makeState());
    }
    if (init?.method === "POST") {
      calls.push({ url, body });
      if (url.includes("/api/device/physical-ios/00008130-IOS/pause")) {
        devices[0]!.paused = true;
        revision += 1;
        return Response.json({ ok: true });
      }
      if (url.includes("/api/device/physical-ios/00008130-IOS/resume")) {
        devices[0]!.paused = false;
        revision += 1;
        return Response.json({ ok: true });
      }
      if (url.endsWith("/api/device/pause")) {
        const target = devices.find((d) => d.id === body?.deviceId);
        if (target) target.paused = true;
        revision += 1;
        return Response.json(makeState());
      }
      if (url.endsWith("/api/device/resume")) {
        const target = devices.find((d) => d.id === body?.deviceId);
        if (target) target.paused = false;
        revision += 1;
        return Response.json(makeState());
      }
      if (url.endsWith("/api/device/android/resume")) {
        const target = devices.find((d) => d.id === body?.serial);
        if (target) target.paused = false;
        revision += 1;
        return Response.json({ ok: true, serial: body?.serial });
      }
    }
    return Response.json({ ok: true });
  }) as typeof fetch;

  const state = emptyState();
  state.cards["t-devices"] = {
    ...thread_card__example,
    id: "t-devices",
    title: "Multi-device QA",
    activeRunId: "run-dev",
    status: "running",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    command: vi.fn().mockResolvedValue({ ok: true }),
    stopComputerUse: vi.fn().mockResolvedValue({ ok: true }),
    resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }),
  };
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
    globalThis.fetch = prevFetch;
    window.goat2Host = prevHost as typeof window.goat2Host & {};
  };

  await act(async () =>
    root.render(
      <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
        <PreviewSessionStack threadId="t-devices" onOpenThread={() => {}} />
      </HostProvider>,
    ),
  );

  await vi.waitFor(() => {
    expect(container.querySelectorAll('article[data-card-kind="device"]')).toHaveLength(4);
  });

  // 1. Stop each of the 4 device cards with its Stop button; focused bare Escape on the Android emulator card
  // pauses nothing (#4688 removed per-card bare Escape stop).
  const clickStop = async (label: string) => {
    const article = container.querySelector<HTMLElement>(`article[aria-label="${label}: Working"]`);
    expect(article).not.toBeNull();
    await act(async () => {
      article!.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
  };
  await clickStop("Physical iPhone");
  await clickStop("iPhone 18 Sim");
  await clickStop("Pixel 10");

  const emuArticle = container.querySelector<HTMLElement>('article[aria-label="Pixel Sim: Working"]')!;
  const emuExpand = emuArticle.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
  emuExpand.focus();
  const pausesBeforeEscape = calls.length;
  await act(async () => {
    emuExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(calls).toHaveLength(pausesBeforeEscape);
  expect(container.querySelector('article[aria-label="Pixel Sim: Working"]')).not.toBeNull();
  await clickStop("Pixel Sim");

  await vi.waitFor(() => {
    expect(container.querySelectorAll('article[aria-label$=": Paused"]')).toHaveLength(4);
  });
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(calls.map((c) => c.url)).toEqual(
    expect.arrayContaining([
      expect.stringContaining("/api/device/physical-ios/00008130-IOS/pause"),
      expect.stringContaining("/api/device/pause"),
    ]),
  );
  expect(calls.filter((c) => c.url.endsWith("/api/device/pause")).map((c) => (c.body as { deviceId: string }).deviceId)).toEqual([
    "SIM-IOS-1",
    "R5CT1-AND",
    "emulator-5554",
  ]);

  // 2. Resume all 4 cards and verify each routes to its proper host resume endpoint.
  calls.length = 0;
  for (const label of ["Physical iPhone", "iPhone 18 Sim", "Pixel 10", "Pixel Sim"]) {
    const paused = container.querySelector<HTMLElement>(`article[aria-label="${label}: Paused"]`)!;
    await act(async () => {
      paused.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
  }
  await vi.waitFor(() => {
    expect(container.querySelectorAll('article[aria-label$=": Working"]')).toHaveLength(4);
  });
  expect(calls.some((c) => c.url.includes("/api/device/physical-ios/00008130-IOS/resume"))).toBe(true);
  expect(calls.some((c) => c.url.endsWith("/api/device/android/resume") && (c.body as { serial: string }).serial === "R5CT1-AND")).toBe(true);
  expect(calls.filter((c) => c.url.endsWith("/api/device/resume")).map((c) => (c.body as { deviceId: string }).deviceId)).toEqual([
    "SIM-IOS-1",
    "emulator-5554",
  ]);
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
});
