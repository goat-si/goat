// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { ThreadId } from "@goat2/contracts";
import type { BrowserOwnerEvent } from "../host/client.ts";

type AgentTabListener = (
  request:
    | { action: "open"; threadKey: string; tabId: string; url: string }
    | { action: "close"; threadKey: string; tabId: string },
) => void;
type StateListener = (tabId: string, state: unknown) => void;

const listeners = vi.hoisted(() => ({
  agentTabs: new Set<AgentTabListener>(),
  states: new Set<StateListener>(),
  closeTab: vi.fn(async (_tabId: string) => undefined),
}));

vi.mock("../components/preview/previewBridge", () => ({
  previewBridge: {
    setForwardedShortcuts: async () => undefined,
    onStateChange: (fn: StateListener) => {
      listeners.states.add(fn);
      return () => listeners.states.delete(fn);
    },
    onOpenLink: () => () => undefined,
    onAgentTab: (fn: AgentTabListener) => {
      listeners.agentTabs.add(fn);
      return () => listeners.agentTabs.delete(fn);
    },
    closeTab: listeners.closeTab,
  },
}));

vi.mock("./HostedBrowserWebview", () => ({
  HostedBrowserWebview: () => null,
}));

const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost.tsx");
const { useAgentBrowserSessions, isAgentBrowserTabClosed } = await import("../preview-sessions/agentBrowserSessions.ts");
const { usePreviewSessionStack } = await import("../preview-sessions/previewSessionStackStore.ts");
const { useRightPanelStore } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { getClientSettings, updateClientSettings } = await import("../hooks/useSettings.ts");
const {
  noteExplicitBrowserTakeover,
  reloadPersonHoldsForTests,
  usePersonHeldBrowserTabs,
} = await import("./personHold.ts");
const { HostProvider } = await import("../host/HostProvider.tsx");
const { emptyState, emptyThread } = await import("../host/store.ts");
const { useShownBrowserTabs } = await import("./shownBrowserTabs.ts");
const { forgetBrowserTabPoster, readBrowserTabPoster, rememberBrowserTabPoster } = await import("./browserTabPosters.ts");

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {}, pinned: {}, narrow: false });
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
  reloadPersonHoldsForTests();
});

it("updates useAgentBrowserSessions URL immediately on bridge.onStateChange navigation and closes immediately on close_tab (BD-211)", async () => {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-nav"));
  const threadKey = `${threadRef.environmentId}:${threadRef.threadId}`;
  const runtimeTabId = goat2RuntimeTabId(threadRef, "tab-1");
  try {
    await act(async () => {
      root.render(<Goat2BrowserHost />);
    });

    await act(async () => {
      for (const listener of listeners.agentTabs) {
        listener({ action: "open", threadKey, tabId: "tab-1", url: "https://example.com/" });
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]?.url).toBe("https://example.com/");

    await act(async () => {
      for (const listener of listeners.states) {
        listener(runtimeTabId, {
          tabId: runtimeTabId,
          webContentsId: 11,
          navStatus: { kind: "Success", url: "https://www.naver.com/", title: "NAVER" },
          canGoBack: true,
          canGoForward: false,
          zoomFactor: 1,
          pictureInPicture: false,
          colorScheme: "system",
          audioMuted: false,
          audible: false,
          controller: "agent",
          capturing: false,
          updatedAt: new Date().toISOString(),
        });
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toMatchObject({
      url: "https://www.naver.com/",
      title: "NAVER",
    });

    await act(async () => {
      for (const listener of listeners.agentTabs) {
        listener({ action: "close", threadKey, tabId: "tab-1" });
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toBeUndefined();
    expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "t-nav", "tab-1")).toBe(true);
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("evicts a browser tab on a host closed-owner event without affecting other tabs", async () => {
  let ownerListener: ((event: BrowserOwnerEvent) => void) | undefined;
  const state = emptyState();
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => ({ state, connection: "open" }),
    subscribe: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    subscribeBrowserOwners: (fn: (event: BrowserOwnerEvent) => void) => { ownerListener = fn; return () => {}; },
    watchSettings: () => () => {},
  };
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-close"));
  const runtimeTabId = goat2RuntimeTabId(threadRef, "tab-1");
  const otherId = goat2RuntimeTabId(threadRef, "tab-2");
  for (const [tabId, id] of [["tab-1", runtimeTabId], ["tab-2", otherId]] as const) {
    useAgentBrowserSessions.getState().open({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "t-close", tabId, runtimeTabId: id, url: "https://example.test/" });
  }
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null } as never}><Goat2BrowserHost /></HostProvider>));
    expect(ownerListener).toBeDefined();
    await act(async () => ownerListener?.({ type: "browser_tab_owner", subId: "s", threadId: "t-close", tabId: runtimeTabId, generation: 1, sequence: 1, owner: "unknown", closed: true }));
    expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toBeUndefined();
    expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "t-close", "tab-1")).toBe(true);
    expect(useAgentBrowserSessions.getState().sessions[otherId]).toBeDefined();
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

// P4-E: closing a hibernated Browser tab leaves nothing of it in this window: no poster (a JPEG data URL of up to
// 360 KiB), no warm-set show request, no hibernated or shown entry. The other tab keeps its poster.
it("closing a hibernated browser tab forgets its poster and warm-set entries, and only its own", async () => {
  const state = emptyState();
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => ({ state, connection: "open" }),
    subscribe: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    subscribeBrowserOwners: () => () => {},
    watchSettings: () => () => {},
  };
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-poster"));
  const closedId = goat2RuntimeTabId(threadRef, "tab-1");
  const keptId = goat2RuntimeTabId(threadRef, "tab-2");
  const poster = { dataUrl: "data:image/jpeg;base64,AAAA", width: 64, height: 40 };
  useRightPanelStore.getState().openBrowser(threadRef, "tab-1");
  useRightPanelStore.getState().openBrowser(threadRef, "tab-2");
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null } as never}><Goat2BrowserHost /></HostProvider>));
    const request = { version: 1, at: Date.now() };
    useShownBrowserTabs.setState({
      shown: new Set([closedId, keptId]),
      requests: new Map([[closedId, request], [keptId, request]]),
      hibernated: new Set([closedId, keptId]),
    });
    rememberBrowserTabPoster(closedId, poster);
    rememberBrowserTabPoster(keptId, poster);

    const surface = useRightPanelStore.getState().byThreadKey[Object.keys(useRightPanelStore.getState().byThreadKey)[0]!]!.surfaces
      .find((entry) => entry.kind === "preview" && entry.resourceId === "tab-1")!;
    await act(async () => useRightPanelStore.getState().closeSurface(threadRef, surface.id));

    const shown = useShownBrowserTabs.getState();
    expect(readBrowserTabPoster(closedId)).toBeNull();
    expect([shown.shown.has(closedId), shown.requests.has(closedId), shown.hibernated.has(closedId)]).toEqual([false, false, false]);
    expect(readBrowserTabPoster(keptId)).toBe(poster);
    expect([shown.shown.has(keptId), shown.requests.has(keptId), shown.hibernated.has(keptId)]).toEqual([true, true, true]);
    // A hibernated tab has no guest whose unmount would close it on the desktop: the close goes there directly.
    expect(listeners.closeTab.mock.calls).toEqual([[closedId]]);
  } finally {
    await act(async () => root.unmount());
    container.remove();
    useShownBrowserTabs.setState({ shown: new Set(), requests: new Map(), hibernated: new Set() });
    forgetBrowserTabPoster(closedId);
    forgetBrowserTabPoster(keptId);
  }
});

it("clears explicitTakeovers and desktop human-takeover latch when a thread is evicted from host state (B-P1-7)", async () => {
  const prevDesktop = window.goat2Desktop;
  const setExplicitHumanTakeover = vi.fn().mockResolvedValue(undefined);
  window.goat2Desktop = {
    ...(prevDesktop ?? { platform: "darwin", revealWindow: async () => {}, setNotificationBadge: async () => {} }),
    preview: { setExplicitHumanTakeover } as never,
  };

  let state = emptyState();
  state.threads["t-evict"] = emptyThread("t-evict", null);
  const subs = new Set<() => void>();
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => ({ state, connection: "open" }),
    subscribe: (fn: () => void) => {
      subs.add(fn);
      return () => subs.delete(fn);
    },
    subscribeAgentCursor: () => () => undefined,
    subscribeAgentCursorReset: () => () => undefined,
    subscribeBrowserOwners: () => () => undefined,
    watchSettings: () => () => undefined,
  };

  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-evict"));
  const runtimeTabId = goat2RuntimeTabId(threadRef, "tab-evict");
  noteExplicitBrowserTakeover("t-evict", runtimeTabId, true);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[runtimeTabId]).toBe("t-evict");

  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(
        <HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null } as never}>
          <Goat2BrowserHost />
        </HostProvider>,
      );
    });

    // Evict t-evict from host state.threads -> explicitTakeovers & main-process latch both clear.
    state = emptyState();
    await act(async () => {
      for (const fn of subs) fn();
      await Promise.resolve();
    });

    expect(usePersonHeldBrowserTabs.getState().explicitTakeovers[runtimeTabId]).toBeUndefined();
    expect(setExplicitHumanTakeover).toHaveBeenCalledWith(runtimeTabId, false);
  } finally {
    await act(async () => root.unmount());
    container.remove();
    (window as { goat2Desktop: typeof prevDesktop }).goat2Desktop = prevDesktop;
  }
});

it("honors browserAutoShowFloatingPreview=false on agent tab open unless the user explicitly enabled shown (FA-P1-2)", async () => {
  const prevSetting = getClientSettings().browserAutoShowFloatingPreview;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const tHidden = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-no-auto"));
  const tExplicit = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-explicit-show"));
  try {
    updateClientSettings({ browserAutoShowFloatingPreview: false });
    usePreviewSessionStack.getState().setShown("t-explicit-show", true);

    await act(async () => {
      root.render(<Goat2BrowserHost />);
    });

    await act(async () => {
      for (const listener of listeners.agentTabs) {
        listener({
          action: "open",
          threadKey: `${tHidden.environmentId}:${tHidden.threadId}`,
          tabId: "tab-1",
          url: "https://example.test/",
        });
        listener({
          action: "open",
          threadKey: `${tExplicit.environmentId}:${tExplicit.threadId}`,
          tabId: "tab-2",
          url: "https://example.test/explicit",
        });
      }
    });

    expect(usePreviewSessionStack.getState().shown["t-no-auto"]).toBe(false);
    expect(usePreviewSessionStack.getState().shown["t-explicit-show"]).toBe(true);
  } finally {
    updateClientSettings({ browserAutoShowFloatingPreview: prevSetting });
    await act(async () => root.unmount());
    container.remove();
  }
});
