// @vitest-environment jsdom
// Idle agent tabs hibernate like any idle tab (PERF P4-E follow-up, docs/design/devlog/2026-12-10-perf-p0-04-iosurface-agent-tab-hibernation.md):
// the warm set no longer keeps an agent's tab awake for as long as it is open. A tab whose thread still runs, that the
// agent or person is driving, or that is visible stays awake; the desktop refuses a tab an agent still holds
// (AutomationAgentTabSleep.ts). The agent's next step wakes a sleeping tab, and closing one tells the desktop.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";

type AgentTabRequest = { action: "open"; threadKey: string; tabId: string; url: string } | { action: "close" | "wake"; threadKey: string; tabId: string };
type HostedProps = { runtimeTabId: string; hibernationRequested: boolean; warmthVersion: number; canHibernate: () => boolean; canRemainHibernated: () => boolean; onHibernateResult: (version: number, success: boolean) => void };

const bridge = vi.hoisted(() => ({
  agentTabs: new Set<(request: AgentTabRequest) => void>(),
  states: new Set<(tabId: string, state: unknown) => void>(),
  hosted: new Map<string, HostedProps>(),
  closeTab: vi.fn(async (_tabId: string) => undefined),
}));

vi.mock("../components/preview/previewBridge", () => ({
  previewBridge: {
    setForwardedShortcuts: async () => undefined,
    onStateChange: (fn: (tabId: string, state: unknown) => void) => { bridge.states.add(fn); return () => bridge.states.delete(fn); },
    onOpenLink: () => () => undefined,
    onAgentTab: (fn: (request: AgentTabRequest) => void) => { bridge.agentTabs.add(fn); return () => bridge.agentTabs.delete(fn); },
    closeTab: bridge.closeTab,
  },
}));

vi.mock("./HostedBrowserWebview", () => ({
  HostedBrowserWebview: (props: HostedProps) => { bridge.hosted.set(props.runtimeTabId, props); return null; },
}));

const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost.tsx");
const { useAgentBrowserSessions } = await import("../preview-sessions/agentBrowserSessions.ts");
const { useRightPanelStore } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { HostProvider } = await import("../host/HostProvider.tsx");
const { emptyState } = await import("../host/store.ts");
const { useShownBrowserTabs } = await import("./shownBrowserTabs.ts");
const { useBrowserSurfaceStore } = await import("./browserSurfaceStore.ts");
const { readGoat2ThreadBrowser } = await import("../previewStateStore.ts");
const { getBrowserDefaults } = await import("./browserDefaults.ts");

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-agent"));
const threadKey = `${threadRef.environmentId}:${threadRef.threadId}`;
const runtimeTabId = goat2RuntimeTabId(threadRef, "tab-1");
let state = emptyState();
const subscribers = new Set<() => void>();
const client = {
  setDocumentHidden: () => {},
  getSnapshot: () => ({ state, connection: "open" }),
  subscribe: (fn: () => void) => { subscribers.add(fn); return () => subscribers.delete(fn); },
  subscribeAgentCursor: () => () => {},
  subscribeAgentCursorReset: () => () => {},
  subscribeBrowserOwners: () => () => {},
  watchSettings: () => () => {},
  getHostStatus: () => null,
  subscribeHostStatus: () => () => {},
};
let root: Root;
let container: HTMLDivElement;

const setCard = async (status: string, activeRunId: string | null) => {
  state = { ...state, cards: { ...state.cards, "t-agent": { id: "t-agent", status, activeRunId } as never } };
  await act(async () => { for (const fn of subscribers) fn(); });
};
const agentTab = async (request: AgentTabRequest) => act(async () => { for (const fn of bridge.agentTabs) fn(request); });
/** The desktop reports the tab's guest: idle (no load, media, capture or controller) unless overridden. */
const desktopState = async (over: Record<string, unknown> = {}) => act(async () => {
  for (const fn of bridge.states) fn(runtimeTabId, {
    tabId: runtimeTabId, webContentsId: 11, navStatus: { kind: "Success", url: "https://example.com/docs", title: "Docs" },
    canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false,
    audible: false, controller: "none", capturing: false, unresponsive: false, updatedAt: new Date().toISOString(), ...over,
  });
});
const later = async (ms: number) => act(async () => { vi.advanceTimersByTime(ms); });
const hosted = () => bridge.hosted.get(runtimeTabId)!;
/** The desktop reports another agent tab's guest as idle. */
const desktopStateOf = async (id: string, url: string) => act(async () => {
  for (const fn of bridge.states) fn(id, {
    tabId: id, webContentsId: 12, navStatus: { kind: "Success", url, title: "Page" },
    canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false,
    audible: false, controller: "none", capturing: false, unresponsive: false, updatedAt: new Date().toISOString(),
  });
});
const surfaceIds = () => Object.values(useRightPanelStore.getState().byThreadKey).flatMap((panel) => panel.surfaces.map((surface) => surface.id));
const archive = async () => {
  state = { ...state, cards: { ...state.cards, "t-agent": { id: "t-agent", status: "idle", activeRunId: null, archivedAt: "2026-12-10T00:05:00Z" } as never } };
  await act(async () => { for (const fn of subscribers) fn(); });
};

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  vi.setSystemTime(new Date("2026-12-10T00:00:00Z"));
  state = emptyState();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null } as never}><Goat2BrowserHost /></HostProvider>));
  // An agent tab of an idle thread (a screen cell run from outside a turn), or one that outlived its run because it was
  // visible or busy when the run finished (closeFinishedAgentBrowserTabs closes the others then).
  await setCard("idle", null);
  await agentTab({ action: "open", threadKey, tabId: "tab-1", url: "https://example.com/" });
  await desktopState();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  bridge.hosted.clear();
  bridge.closeTab.mockClear();
  useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
  useShownBrowserTabs.setState({ shown: new Set(), requests: new Map(), hibernated: new Set() });
  useBrowserSurfaceStore.setState({ byTabId: {}, activityByTabId: {} });
});

const show = async (visible: boolean) => act(async () => useBrowserSurfaceStore.setState({ byTabId: visible ? { [runtimeTabId]: { visible: true, rect: null } as never } : {} }));

it("hibernates an idle agent tab past the idle time, like any idle tab", async () => {
  await later(89_000);
  expect(hosted().hibernationRequested).toBe(false);
  await later(2_000);
  expect(hosted().hibernationRequested).toBe(true);
  expect(hosted().canHibernate()).toBe(true);
});

it("keeps an agent tab awake while its thread runs, and lets it sleep once the run is over and the tab is hidden", async () => {
  await setCard("running", "run-1");
  await later(200_000);
  expect(hosted().hibernationRequested).toBe(false);
  expect(hosted().canHibernate()).toBe(false);
  // Visible when the run finishes, so it is not closed with the run; hidden afterwards, it sleeps after the idle time.
  await show(true);
  await setCard("idle", null);
  expect(useShownBrowserTabs.getState().shown.has(runtimeTabId)).toBe(true);
  await show(false);
  await desktopState();
  await later(91_000);
  expect(hosted().hibernationRequested).toBe(true);
  expect(hosted().canHibernate()).toBe(true);
});

it("never hibernates an agent tab the agent or person is driving, or one that is visible, loading, playing audio or in PiP", async () => {
  const busy: Array<Record<string, unknown>> = [{ controller: "agent" }, { controller: "human" }, { audible: true }, { pictureInPicture: true }, { navStatus: { kind: "Loading", url: "https://example.com/next", title: "" } }, { capturing: true }];
  for (const over of busy) {
    await desktopState(over);
    await later(200_000);
    expect(hosted().hibernationRequested, JSON.stringify(over)).toBe(false);
    expect(hosted().canHibernate(), JSON.stringify(over)).toBe(false);
  }
  await desktopState();
  await show(true);
  await later(200_000);
  expect(hosted().hibernationRequested).toBe(false);
  expect(hosted().canHibernate()).toBe(false);
});

it("wakes a sleeping agent tab on the agent's next step, and closes it for the desktop when this window no longer has it", async () => {
  await later(91_000);
  const sleeping = hosted();
  expect(sleeping.hibernationRequested).toBe(true);
  await act(async () => sleeping.onHibernateResult(sleeping.warmthVersion, true));
  expect(useShownBrowserTabs.getState().hibernated.has(runtimeTabId)).toBe(true);
  bridge.hosted.clear();
  await agentTab({ action: "wake", threadKey, tabId: "tab-1" });
  expect(useShownBrowserTabs.getState().hibernated.has(runtimeTabId)).toBe(false);
  expect(hosted().warmthVersion).toBeGreaterThan(sleeping.warmthVersion);
  expect(hosted().hibernationRequested).toBe(false);
  expect(bridge.closeTab).not.toHaveBeenCalled();
  await agentTab({ action: "wake", threadKey, tabId: "tab-gone" });
  expect(bridge.closeTab).toHaveBeenCalledWith(goat2RuntimeTabId(threadRef, "tab-gone"));
});

it("pins an agent tab opened without a profile to the default profile of its open, so a wake reloads the same session", () => {
  const panelRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, threadRef.threadId);
  expect(readGoat2ThreadBrowser(panelRef).tabs["tab-1"]?.profileId).toBe(getBrowserDefaults().profileId);
});

it("closing a sleeping agent tab tells the desktop, which has no guest to close", async () => {
  await later(91_000);
  await act(async () => hosted().onHibernateResult(hosted().warmthVersion, true));
  const surface = Object.values(useRightPanelStore.getState().byThreadKey).flatMap((panel) => panel.surfaces).find((entry) => entry.kind === "preview" && entry.resourceId === "tab-1")!;
  await act(async () => useRightPanelStore.getState().closeSurface(threadRef, surface.id));
  expect(bridge.closeTab).toHaveBeenCalledWith(runtimeTabId);
});

// #5708: an agent that opens a page "for you to test" and stops must not have the page closed under the person.
it("hands the run's last agent tab to the person when the run finishes, so it stays in the right panel", async () => {
  await setCard("running", "run-1");
  await desktopState();
  await setCard("idle", null);
  expect(surfaceIds()).toContain("browser:tab-1");
  // The person's tab now: a later run that ends leaves it alone.
  await setCard("running", "run-2");
  await desktopState();
  await setCard("idle", null);
  expect(surfaceIds()).toContain("browser:tab-1");
});

it("closes the run's older background agent tabs and keeps only the last one it opened", async () => {
  await setCard("running", "run-1");
  await agentTab({ action: "open", threadKey, tabId: "tab-2", url: "https://example.com/page2" });
  await desktopStateOf(goat2RuntimeTabId(threadRef, "tab-2"), "https://example.com/page2");
  await desktopState();
  await setCard("idle", null);
  expect(surfaceIds()).toContain("browser:tab-2");
  expect(surfaceIds()).not.toContain("browser:tab-1");
});

it("hands over the last agent tab of a failed run too", async () => {
  await setCard("running", "run-1");
  await desktopState();
  await setCard("failed", null);
  expect(surfaceIds()).toContain("browser:tab-1");
});

it("still closes a background agent tab when its thread is archived", async () => {
  await archive();
  expect(surfaceIds()).not.toContain("browser:tab-1");
});

it("a handed-over tab is no longer an agent browser of the thread, and is not recorded as closed", async () => {
  await setCard("running", "run-1");
  await desktopState();
  expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toBeDefined();
  await setCard("idle", null);
  expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toBeUndefined();
  expect(Object.keys(useAgentBrowserSessions.getState().closedTabs)).toEqual([]);
});

it("keeps an older agent tab that is busy when the run finishes, as before", async () => {
  await setCard("running", "run-1");
  await agentTab({ action: "open", threadKey, tabId: "tab-2", url: "https://example.com/page2" });
  await desktopStateOf(goat2RuntimeTabId(threadRef, "tab-2"), "https://example.com/page2");
  await desktopState({ audible: true });
  await setCard("idle", null);
  expect(surfaceIds()).toContain("browser:tab-1");
  expect(surfaceIds()).toContain("browser:tab-2");
});
